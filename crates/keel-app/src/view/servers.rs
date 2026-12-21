//! The servers as the app sees them: finding the one of a project, watching
//! their ports and not leaving them behind on quit.

use std::path::Path;
use std::thread;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::*;
use keel_dotnet::{Dotnet, Group, listening_ports};
use rust_i18n::t;

use super::Keel;
use super::modal::{action, frame};
use super::server::{Server, State, halt};
use super::shell::Tab;
use super::style::Tone;

/// Ports are looked for this often while one starts, and every fifth time else.
const POLL: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerAction {
    Start,
    Stop,
    Restart,
}

/// The colour of a tab's dot, from the state and the warnings of each of its
/// servers. Stopped ones do not count; None if there is no other.
fn health(servers: impl IntoIterator<Item = (State, usize)>) -> Option<Tone> {
    servers
        .into_iter()
        .filter(|&(state, _)| state != State::Stopped)
        .map(|(state, warnings)| match state {
            State::Failed(_) => (2, Tone::Bad),
            State::Running if warnings == 0 => (0, Tone::Good),
            _ => (1, Tone::Warn),
        })
        .max_by_key(|&(rank, _)| rank)
        .map(|(_, tone)| tone)
}

impl Keel {
    /// The server of a project; `None` until the environment is read.
    pub(super) fn server(&mut self, path: &Path, cx: &mut Context<Self>) -> Option<Entity<Server>> {
        if let Some((server, _)) = self.servers.get(path) {
            return Some(server.clone());
        }
        let dotnet = self.dotnet()?;
        if !self.watching_ports {
            self.watching_ports = true;
            self.watch_ports(cx);
        }
        let project = path.to_owned();
        let lines = self.config.max_lines();
        let server = cx.new(|_| {
            let mut server = Server::new(project, dotnet);
            server.max_lines = lines;
            server
        });
        // The sidebar shows the state, and quitting waits for it.
        let watch = cx.observe(&server, |this: &mut Self, _, cx| {
            if this.quitting && this.running_servers(cx) == 0 {
                cx.quit();
            }
            this.build_next(cx);
            cx.notify();
        });
        self.servers
            .insert(path.to_owned(), (server.clone(), watch));
        Some(server)
    }

    fn dotnet(&self) -> Option<Dotnet> {
        let env = self.setup.as_ref()?.env.clone();
        let program = self
            .config
            .dotnet
            .clone()
            .unwrap_or_else(|| "dotnet".into());
        Some(Dotnet::new(program, env).with_grace(self.config.grace()))
    }

    /// Hands the settings on to the servers; a running one takes the program and
    /// the time to stop from its next start on.
    pub(super) fn configure_servers(&mut self, cx: &mut Context<Self>) {
        if let Some(dotnet) = self.dotnet() {
            let lines = self.config.max_lines();
            for (server, _) in self.servers.values() {
                server.update(cx, |server, _| {
                    server.set_dotnet(dotnet.clone());
                    server.max_lines = lines;
                });
            }
        }
    }

    pub(super) fn server_action(
        &mut self,
        path: &Path,
        action: ServerAction,
        cx: &mut Context<Self>,
    ) {
        if let Some(server) = self.server(path, cx) {
            server.update(cx, |server, cx| match action {
                ServerAction::Start => server.start(cx),
                ServerAction::Stop => server.stop(cx),
                ServerAction::Restart => server.restart(cx),
            });
        }
    }

    pub(super) fn server_state(&self, path: &Path, cx: &App) -> State {
        self.servers
            .get(path)
            .map_or(State::Stopped, |(server, _)| server.read(cx).state())
    }

    /// The dot of a server's or a group's tab.
    pub(super) fn tab_health(&self, tab: &Tab, cx: &App) -> Option<Tone> {
        let paths = match tab {
            Tab::Plugin { plugin, page } => return self.plugin_tone(plugin, page),
            Tab::Server(path) => std::slice::from_ref(path),
            Tab::Group(name) => &self.group(name)?.servers,
            _ => return None,
        };
        health(paths.iter().map(|path| {
            let server = self.servers.get(path).map(|(server, _)| server.read(cx));
            server.map_or((State::Stopped, 0), |server| {
                (server.state(), server.issues().1)
            })
        }))
    }

    pub(super) fn running_servers(&self, cx: &App) -> usize {
        self.servers
            .values()
            .filter(|(server, _)| server.read(cx).state().active())
            .count()
    }

    /// Lets the server that has waited longest build, once no other does, so
    /// that shared libraries are not written by two builds at once.
    // shortcut: a build being stopped no longer counts, so the next one starts
    // while it still shuts down; track it if their writes ever collide.
    pub(super) fn build_next(&self, cx: &mut Context<Self>) {
        let servers = || self.servers.values().map(|(server, _)| server);
        if self.quitting || servers().any(|server| server.read(cx).state() == State::Building) {
            return;
        }
        let next = servers()
            .filter_map(|server| Some((server.read(cx).turn()?, server.clone())))
            .min_by_key(|(turn, _)| *turn);
        if let Some((_, server)) = next {
            server.update(cx, |server, cx| server.begin(cx));
        }
    }

    /// One question to the system for all servers.
    fn watch_ports(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut round = 0u32;
            loop {
                cx.background_executor().timer(POLL).await;
                round = round.wrapping_add(1);
                let asked: Vec<(Entity<Server>, Group)> = this.update(cx, |this, cx| {
                    let servers: Vec<_> = this
                        .servers
                        .values()
                        .map(|(server, _)| server.clone())
                        .collect();
                    // The uptimes on the overview move on.
                    if this.config.overview_servers
                        && this.tabs.get(this.active) == Some(&Tab::Overview)
                        && this.running_servers(cx) > 0
                    {
                        cx.notify();
                    }
                    let starting = servers
                        .iter()
                        .any(|server| server.read(cx).state() == State::Starting);
                    if !starting && !round.is_multiple_of(5) {
                        return Vec::new();
                    }
                    servers
                        .into_iter()
                        .filter_map(|server| {
                            let group = server.read(cx).group()?;
                            Some((server, group))
                        })
                        .collect()
                })?;
                if asked.is_empty() {
                    continue;
                }
                let groups: Vec<Group> = asked.iter().map(|(_, group)| group.clone()).collect();
                let found = cx
                    .background_spawn(async move { listening_ports(&groups) })
                    .await;
                let Ok(mut found) = found else { continue };
                for (server, group) in asked {
                    let ports = found.remove(&group.id()).unwrap_or_default();
                    server.update(cx, |server, cx| {
                        // Not the answer for a process started since.
                        if server.group().is_some_and(|now| now.id() == group.id()) {
                            server.set_ports(ports, cx);
                        }
                    });
                }
            }
            #[allow(unreachable_code)]
            gpui_kit::private::anyhow::Ok(())
        })
        .detach();
    }

    /// Stops what still runs, all at once, and blocks until it is gone.
    pub(super) fn stop_servers_now(&mut self, cx: &mut Context<Self>) {
        let tasks: Vec<_> = self
            .servers
            .values()
            .map(|(server, _)| server.update(cx, |server, _| server.take_down()))
            .collect();
        thread::scope(|scope| {
            for task in &tasks {
                scope.spawn(move || halt(task));
            }
        });
    }

    fn quit_with_servers(&mut self, cx: &mut Context<Self>) {
        self.quitting = true;
        let servers: Vec<_> = self
            .servers
            .values()
            .map(|(server, _)| server.clone())
            .collect();
        for server in servers {
            server.update(cx, |server, cx| server.stop(cx));
        }
        if self.running_servers(cx) == 0 {
            cx.quit();
        }
        cx.notify();
    }

    pub(super) fn quit_dialog(&self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let quitting = self.quitting;
        let text = if quitting {
            t!("stopping_servers").to_string()
        } else {
            t!("quit_servers", n = self.running_servers(cx) + self.busy_plugins()).to_string()
        };
        let stay = |this: &mut Self, cx: &mut Context<Self>| {
            if !this.quitting {
                this.quit_asked = false;
                cx.notify();
            }
        };
        let actions = vec![
            action(
                Button::new("quit-cancel").label(t!("cancel").to_string()),
                quitting,
                move |this, _, cx| stay(this, cx),
                cx,
            ),
            action(
                Button::new("quit-stop")
                    .primary()
                    .label(t!("stop_and_quit").to_string()),
                quitting,
                |this: &mut Self, _, cx| this.quit_with_servers(cx),
                cx,
            ),
        ];
        frame(dialog, t!("quit_title").into(), text, actions, stay, cx)
            .w(px(440.))
            .close_button(!quitting)
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui's `test` would shadow the standard one.
    use super::{State, Tone, health};

    #[test]
    fn marks_a_tab_by_its_worst_server() {
        use State::{Building, Failed, Running, Stopped, Stopping};
        assert_eq!(health([]), None);
        assert_eq!(health([(Stopped, 0), (Stopped, 1)]), None);
        assert_eq!(health([(Running, 0), (Stopped, 1)]), Some(Tone::Good));
        assert_eq!(health([(Stopping, 0), (Stopped, 0)]), Some(Tone::Warn));
        assert_eq!(health([(Running, 0), (Building, 0)]), Some(Tone::Warn));
        assert_eq!(health([(Running, 0), (Running, 2)]), Some(Tone::Warn));
        assert_eq!(health([(Building, 0), (Failed(None), 0)]), Some(Tone::Bad));
        assert_eq!(health([(Running, 0), (Running, 0)]), Some(Tone::Good));
    }
}
