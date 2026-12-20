//! The command center and the keyboard shortcuts of the window.

use gpui_kit::component::command::{Command, CommandItem, CommandState};
use gpui_kit::component::dialog::{Dialog, DialogEntrance};
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::*;
use keel_git::Action;
use rust_i18n::t;

use super::Keel;
use super::modal::Modal;
use super::repo::{RepoView, moved};
use super::servers::ServerAction;
use crate::config::Tab;
use crate::model::Line;

#[derive(Clone)]
pub(super) enum Cmd {
    Open(Tab),
    /// Lists the repositories to open one.
    PickRepo,
    Page(usize),
    Fetch,
    Pull,
    Push,
    Refresh,
    Switch(String),
    CloseTab,
    FetchAll,
    PullAll,
    Clone,
    CleanUp,
    AddFolders,
    Rescan,
    ToggleRepositories,
    AddProjects,
    RescanProjects,
    Server(std::path::PathBuf, ServerAction),
    NewGroup,
    Group(String, ServerAction),
    /// The overview, with the servers or the repositories.
    Side(bool),
    /// A command of a plugin.
    Plugin(String, String),
}

pub(super) struct Entry {
    label: String,
    shortcut: Option<String>,
    command: Cmd,
}

pub(super) struct Palette {
    pub(super) state: Entity<CommandState>,
    entries: Vec<Entry>,
    placeholder: String,
}

/// How a shortcut with the platform's main key is written.
pub(super) fn shortcut(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("⌘{key}")
    } else {
        format!("Ctrl+{}", key.replace('⇧', "Shift+"))
    }
}

impl Keel {
    /// The repository tab on display.
    pub(super) fn shown_repo(&self) -> Option<Entity<RepoView>> {
        match self.tabs.get(self.active) {
            Some(Tab::Repo(path)) => self.repo_tabs.get(path).map(|(view, _)| view.clone()),
            _ => None,
        }
    }

    fn entries(&self, cx: &App) -> Vec<Entry> {
        let mut entries = Vec::new();
        let mut add = |label: String, key: Option<String>, command: Cmd| {
            entries.push(Entry {
                label,
                shortcut: key,
                command,
            });
        };
        if let Some(view) = self.shown_repo() {
            let view = view.read(cx);
            let upper = |key: &str| Some(shortcut(&format!("⇧{key}")));
            add(t!("fetch").into(), upper("F"), Cmd::Fetch);
            add(t!("pull").into(), upper("L"), Cmd::Pull);
            add(t!("push").into(), upper("P"), Cmd::Push);
            add(t!("refresh").into(), Some(shortcut("R")), Cmd::Refresh);
            for (index, title) in view.page_titles().into_iter().enumerate() {
                // There are keys for nine.
                let key = (index < 9).then(|| shortcut(&(index + 1).to_string()));
                add(title, key, Cmd::Page(index));
            }
            for branch in view.other_branches() {
                let label = t!("switch_to", branch = branch).into();
                add(label, None, Cmd::Switch(branch));
            }
        }
        if !self.rows.is_empty() {
            add(t!("open_repo").into(), None, Cmd::PickRepo);
        }
        add(
            t!("overview").into(),
            Some(shortcut("0")),
            Cmd::Open(Tab::Overview),
        );
        add(
            t!("settings").into(),
            Some(shortcut(",")),
            Cmd::Open(Tab::Settings),
        );
        add(t!("search_all_title").into(), None, Cmd::Open(Tab::Search));
        add(t!("activity").into(), None, Cmd::Open(Tab::Activity));
        for (title, tab) in self.plugin_pages() {
            add(title, None, Cmd::Open(tab));
        }
        for (title, plugin, command) in self.plugin_commands() {
            add(title, None, Cmd::Plugin(plugin, command));
        }
        if !self.tabs.is_empty() {
            add(t!("close_tab").into(), Some(shortcut("W")), Cmd::CloseTab);
        }
        if self.git().is_some() {
            add(t!("fetch_all").into(), None, Cmd::FetchAll);
            add(t!("pull_all").into(), None, Cmd::PullAll);
            add(t!("clone_action").into(), None, Cmd::Clone);
            add(t!("cleanup_branches").into(), None, Cmd::CleanUp);
        }
        add(t!("add_folders").into(), None, Cmd::AddFolders);
        add(t!("rescan").into(), None, Cmd::Rescan);
        add(
            t!("toggle_repositories").into(),
            Some(shortcut("B")),
            Cmd::ToggleRepositories,
        );
        add(t!("add_projects").into(), None, Cmd::AddProjects);
        if !self.config.server_roots.is_empty() {
            add(t!("rescan_projects").into(), None, Cmd::RescanProjects);
        }
        for server in &self.config.servers {
            let name = server.name();
            let command = |action| Cmd::Server(server.path.clone(), action);
            if self.server_state(&server.path, cx).active() {
                let label = t!("stop_server", name = name).into();
                add(label, None, command(ServerAction::Stop));
                let label = t!("restart_server", name = name).into();
                add(label, None, command(ServerAction::Restart));
            } else {
                let label = t!("start_server", name = name).into();
                add(label, None, command(ServerAction::Start));
            }
            let label = t!("open_server", name = name).into();
            add(label, None, Cmd::Open(Tab::Server(server.path.clone())));
        }
        add(t!("overview_git").into(), None, Cmd::Side(false));
        add(t!("overview_servers").into(), None, Cmd::Side(true));
        add(t!("new_group").into(), None, Cmd::NewGroup);
        for group in &self.config.groups {
            let name = &group.name;
            let command = |action| Cmd::Group(name.clone(), action);
            let label = t!("open_server", name = name).into();
            add(label, None, Cmd::Open(Tab::Group(name.clone())));
            let label = t!("start_server", name = name).into();
            add(label, None, command(ServerAction::Start));
            let label = t!("stop_server", name = name).into();
            add(label, None, command(ServerAction::Stop));
        }
        entries
    }

    pub(super) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self.entries(cx);
        let placeholder = t!("command_placeholder").into();
        self.show_palette(entries, placeholder, window, cx);
    }

    pub(super) fn show_palette(
        &mut self,
        entries: Vec<Entry>,
        placeholder: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = cx.new(|cx| CommandState::new(window, cx));
        // A dialog that is open already does not focus a new list itself.
        if self
            .modals
            .iter()
            .any(|(modal, _)| *modal == Modal::Palette)
        {
            state.update(cx, |state, cx| state.focus(window, cx));
        }
        self.palette = Some(Palette {
            state,
            entries,
            placeholder,
        });
        cx.notify();
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.take().is_some() {
            self.focus.focus(window, cx);
            cx.notify();
        }
    }

    pub(super) fn execute(&mut self, command: Cmd, window: &mut Window, cx: &mut Context<Self>) {
        let repo = self.shown_repo();
        let in_repo = |cx: &mut Context<Self>,
                       work: &dyn Fn(&mut RepoView, &mut Context<RepoView>)| {
            if let Some(view) = &repo {
                view.update(cx, |view, cx| work(view, cx));
            }
        };
        match command {
            Cmd::Open(tab) => self.open_tab(tab, window, cx),
            Cmd::PickRepo => {
                let entries = self.rows.iter().map(|row| Entry {
                    label: row.entry.name(),
                    shortcut: None,
                    command: Cmd::Open(Tab::Repo(row.entry.path.clone())),
                });
                let placeholder = t!("repo_placeholder").into();
                self.show_palette(entries.collect(), placeholder, window, cx);
            }
            Cmd::Page(index) => in_repo(cx, &|view, cx| view.go_to_page(index, cx)),
            Cmd::Fetch => {
                let prune = self.config.prune;
                in_repo(cx, &|view, cx| view.command(Action::Fetch { prune }, cx))
            }
            Cmd::Pull => {
                let mode = self.config.pull_mode();
                let pull = Action::PullHere { mode, stash: false };
                in_repo(cx, &|view, cx| view.command(pull.clone(), cx))
            }
            Cmd::Push => in_repo(cx, &|view, cx| view.command_push(cx)),
            Cmd::Refresh => {
                in_repo(cx, &|view, cx| view.refresh(cx));
                self.refresh_all(cx);
            }
            Cmd::Switch(branch) => in_repo(cx, &|view, cx| {
                view.command(Action::Switch(branch.clone()), cx)
            }),
            Cmd::CloseTab => {
                if self.active < self.tabs.len() {
                    self.close_tab(self.active, window, cx);
                }
            }
            Cmd::FetchAll => {
                let prune = self.config.prune;
                self.run(Action::Fetch { prune }, self.every_repo(), true, cx);
            }
            Cmd::PullAll => {
                let mode = self.config.pull_mode();
                self.run_checked(Action::Pull(mode), self.every_repo(), cx);
            }
            Cmd::Clone => self.open_clone(window, cx),
            Cmd::CleanUp => self.open_cleanup(cx),
            Cmd::AddFolders => {
                if !self.scanning && self.pending.is_none() {
                    self.open_tab(Tab::Overview, window, cx);
                    self.show_side(false, cx);
                    self.pick_folders(cx);
                }
            }
            Cmd::Rescan => {
                if !self.scanning && self.pending.is_none() {
                    self.open_tab(Tab::Overview, window, cx);
                    self.show_side(false, cx);
                    self.rescan(cx);
                }
            }
            Cmd::ToggleRepositories => self.toggle_repositories(cx),
            // What was found is shown on the servers side of the overview.
            Cmd::Server(path, action) => self.server_action(&path, action, cx),
            Cmd::NewGroup => {
                self.new_group(window, cx);
            }
            Cmd::Side(servers) => {
                self.open_tab(Tab::Overview, window, cx);
                self.show_side(servers, cx);
            }
            Cmd::Group(name, action) => self.group_action(&name, action, cx),
            Cmd::Plugin(plugin, command) => self.plugin_command(&plugin, command, cx),
            Cmd::AddProjects => {
                if !self.scanning && self.pending.is_none() {
                    self.open_tab(Tab::Overview, window, cx);
                    self.pick_project_folders(cx);
                }
            }
            Cmd::RescanProjects => {
                if !self.scanning && self.pending.is_none() {
                    self.open_tab(Tab::Overview, window, cx);
                    self.scan_projects(self.config.server_roots.clone(), cx);
                }
            }
        }
    }

    fn every_repo(&self) -> Vec<usize> {
        (0..self.rows.len()).collect()
    }

    pub(super) fn toggle_repositories(&mut self, cx: &mut Context<Self>) {
        self.config.repos_collapsed = !self.config.repos_collapsed;
        self.save();
        cx.notify();
    }

    /// Shortcuts of the window. Keys a text field uses never arrive here.
    pub(super) fn key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // These dialogs have their own keys and nothing may run behind them.
        if self.quit_asked {
            if event.keystroke.key == "escape" && !self.quitting {
                self.quit_asked = false;
                cx.notify();
            }
            return;
        }
        if self.confirm.is_some() {
            if event.keystroke.key == "escape" {
                self.confirm = None;
                cx.notify();
            }
            return;
        }
        if self.clone.is_some() || self.plugin_install.is_some() || self.asking() {
            return;
        }
        let stroke = &event.keystroke;
        let modifiers = stroke.modifiers;
        let key = stroke.key.as_str();
        let main = modifiers.secondary(cx);
        if self.palette.is_some() {
            if key == "escape" || main && key == "k" {
                self.close_palette(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        // Behind a dialog of the tab, only closing it works.
        let repo = self.shown_repo();
        if key != "escape" && repo.as_ref().is_some_and(|v| v.read(cx).dialog_open()) {
            return;
        }
        let command = if main && modifiers.shift {
            match key {
                "f" => Some(Cmd::Fetch),
                "l" => Some(Cmd::Pull),
                "p" => Some(Cmd::Push),
                _ => None,
            }
        } else if main {
            match key {
                "k" => {
                    cx.stop_propagation();
                    return self.open_palette(window, cx);
                }
                "," => Some(Cmd::Open(Tab::Settings)),
                "0" => Some(Cmd::Open(Tab::Overview)),
                "w" => Some(Cmd::CloseTab),
                "r" => Some(Cmd::Refresh),
                "b" => Some(Cmd::ToggleRepositories),
                _ => key
                    .parse::<usize>()
                    .ok()
                    .and_then(|number| number.checked_sub(1))
                    .map(Cmd::Page),
            }
        } else {
            None
        };
        if let Some(command) = command {
            cx.stop_propagation();
            return self.execute(command, window, cx);
        }
        if let Some((plugin, command)) = self.plugin_shortcut(stroke) {
            cx.stop_propagation();
            return self.plugin_command(&plugin, command, cx);
        }
        if modifiers.control && key == "tab" && !self.tabs.is_empty() {
            let step = if modifiers.shift {
                self.tabs.len() - 1
            } else {
                1
            };
            self.active = (self.active + step) % self.tabs.len();
            cx.stop_propagation();
            return self.activated(window, cx);
        }
        // A text field keeps its keys; anywhere else they move through the list.
        let typing = window
            .context_stack()
            .iter()
            .any(|context| context.contains("Input"));
        if key == "escape" && self.maximized.take().is_some() {
            cx.notify();
        }
        match repo {
            Some(view) if key == "escape" => {
                view.update(cx, |view, cx| view.escape(cx));
                self.focus.focus(window, cx);
            }
            _ if modifiers.modified() || typing => {}
            Some(view) => {
                match key {
                    "up" => view.update(cx, |view, cx| view.step(-1, cx)),
                    "down" => view.update(cx, |view, cx| view.step(1, cx)),
                    "space" => view.update(cx, |view, cx| view.toggle_stage(cx)),
                    _ => return,
                }
                cx.stop_propagation();
            }
            None if self.tabs.get(self.active) == Some(&Tab::Overview) => {
                if !self.config.overview_servers {
                    self.overview_key(key, window, cx);
                } else if self.pending.is_none() {
                    self.server_overview_key(key, window, cx);
                }
            }
            None => {}
        }
    }

    /// Arrows walk the repositories, enter opens one, space ticks it.
    fn overview_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let shown = self.targets_visible();
        let current = self.focused.as_ref().and_then(|path| {
            shown
                .iter()
                .position(|&index| &self.rows[index].entry.path == path)
        });
        match (key, current) {
            ("up" | "down", _) => {
                let delta = if key == "up" { -1 } else { 1 };
                let Some(next) = moved(current, delta, shown.len()) else {
                    return;
                };
                let index = shown[next];
                self.focus_repo(self.rows[index].entry.path.clone(), cx);
                if let Some(line) = self.lines.iter().position(|l| *l == Line::Repo(index)) {
                    self.overview_scroll
                        .scroll_to_item(line, ScrollStrategy::Nearest);
                }
                cx.notify();
            }
            ("enter", Some(at)) => {
                let path = self.rows[shown[at]].entry.path.clone();
                self.open_tab(Tab::Repo(path), window, cx);
            }
            ("space", Some(at)) => {
                let row = &mut self.rows[shown[at]];
                row.checked = !row.checked;
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(super) fn palette_dialog(&self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let Some(palette) = &self.palette else {
            return dialog;
        };
        let muted = cx.theme().muted_foreground;
        let items = palette.entries.iter().map(|entry| {
            let (label, key) = (entry.label.clone(), entry.shortcut.clone());
            CommandItem::new()
                .label(entry.label.clone())
                .child(move |_, _| {
                    h_flex()
                        .cursor_pointer()
                        .w_full()
                        .justify_between()
                        .gap_4()
                        .child(label.clone())
                        .child(div().text_color(muted).children(key.clone()))
                })
        });
        let view = cx.entity().downgrade();
        let cancel = view.clone();
        let command = Command::new(&palette.state)
            .items(items)
            .placeholder(palette.placeholder.clone())
            .max_h(rems(24.))
            .on_confirm(move |index, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    let Some(palette) = this.palette.take() else {
                        return;
                    };
                    this.focus.focus(window, cx);
                    if let Some(entry) = palette.entries.into_iter().nth(index.row) {
                        this.execute(entry.command, window, cx);
                    }
                    cx.notify();
                });
            })
            .on_cancel(move |window, cx| {
                let _ = cancel.update(cx, |this, cx| this.close_palette(window, cx));
            });
        let frame = div()
            // Escape is the list's, and the window's keys do not get here.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "k" && event.keystroke.modifiers.secondary(cx) {
                    this.close_palette(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(command);
        let outside = cx.weak_entity();
        dialog
            .w(px(560.))
            .p_0()
            .entrance(DialogEntrance::None)
            .close_button(false)
            .child(frame)
            .on_ok(|_, _, _| false)
            .on_cancel(move |_, window, cx| {
                let _ = outside.update(cx, |this, cx| this.close_palette(window, cx));
                false
            })
    }
}
