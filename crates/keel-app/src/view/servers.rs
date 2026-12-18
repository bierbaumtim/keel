//! The servers as the app sees them: finding the one of a project, watching
//! their ports and not leaving them behind on quit.

use std::path::Path;
use std::thread;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;
use keel_dotnet::{Dotnet, Group, listening_ports};
use rust_i18n::t;

use super::Keel;
use super::server::{Server, State};
use super::shell::Tab;
use super::style::{OffIf as _, overlay};

/// Ports are looked for this often while one starts, and every fifth time else.
const POLL: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerAction {
    Start,
    Stop,
    Restart,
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
        let server = cx.new(|_| Server::new(project, dotnet));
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
        Some(Dotnet::new(program, env))
    }

    /// The field in the settings, created when they are first shown.
    pub(super) fn dotnet_field(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some((input, _)) = &self.dotnet_field {
            return input.clone();
        }
        let value = self.config.dotnet.clone().unwrap_or_default();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("dotnet")
                .default_value(value)
        });
        let changed = cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let value = input.read(cx).value().trim().to_owned();
                this.use_dotnet((!value.is_empty()).then_some(value), cx);
            }
        });
        self.dotnet_field = Some((input.clone(), changed));
        input
    }

    /// Takes effect with the next start of each server.
    pub(super) fn use_dotnet(&mut self, program: Option<String>, cx: &mut Context<Self>) {
        self.config.dotnet = program;
        self.save();
        if let Some(dotnet) = self.dotnet() {
            for (server, _) in self.servers.values() {
                server.update(cx, |server, _| server.set_dotnet(dotnet.clone()));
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
            .filter_map(|(server, _)| server.update(cx, |server, _| server.take_task()))
            .collect();
        thread::scope(|scope| {
            for task in tasks {
                scope.spawn(move || task.stop());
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

    pub(super) fn quit_dialog(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if !self.quit_asked {
            return None;
        }
        let panel = v_flex()
            .w(px(440.))
            .p_4()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .shadow_lg()
            .child(if self.quitting {
                t!("stopping_servers").to_string()
            } else {
                t!("quit_servers", n = self.running_servers(cx)).to_string()
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("quit-stop")
                            .primary()
                            .label(t!("stop_and_quit").to_string())
                            .off_if(self.quitting)
                            .on_click(cx.listener(|this, _, _, cx| this.quit_with_servers(cx))),
                    )
                    .child(
                        Button::new("quit-cancel")
                            .label(t!("cancel").to_string())
                            .off_if(self.quitting)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.quit_asked = false;
                                cx.notify();
                            })),
                    ),
            );
        Some(overlay(panel, cx))
    }
}
