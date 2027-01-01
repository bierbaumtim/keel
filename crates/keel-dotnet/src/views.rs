//! The pages, their parts and the dialog.

use super::*;

impl Dotnets {
    pub(super) fn state_text(&self, state: State) -> String {
        match state {
            State::Stopped => self.tr("stopped", "gestoppt"),
            State::Waiting => self.tr("waiting", "wartet"),
            State::Building => self.tr("building", "baut"),
            State::Starting => self.tr("starting", "startet"),
            State::Running => self.tr("running", "läuft"),
            State::Stopping => self.tr("stopping", "stoppt"),
            State::Failed(Some(code)) => self.tr(
                &format!("failed ({code})"),
                &format!("fehlgeschlagen ({code})"),
            ),
            State::Failed(None) => self.tr("failed", "fehlgeschlagen"),
        }
    }

    /// The colour of a state, for the dot in the sidebar and the text.
    pub(super) fn tone(servers: impl IntoIterator<Item = (State, usize)>) -> Option<Tone> {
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

    pub(super) fn server_tone(&self, path: &Path) -> Option<Tone> {
        let server = self.servers.get(path)?;
        Self::tone([(server.state, server.warnings)])
    }

    pub(super) fn group_tone(&self, group: &Grouping) -> Option<Tone> {
        Self::tone(
            group
                .servers
                .iter()
                .filter_map(|path| self.servers.get(path))
                .map(|server| (server.state, server.warnings)),
        )
    }

    /// The nearest folder above the project with a `.git`.
    pub(super) fn repo_of(project: &Path) -> Option<PathBuf> {
        project
            .ancestors()
            .skip(1)
            .find(|folder| folder.join(".git").exists())
            .map(Path::to_path_buf)
    }

    /// The output of a server: only what matches the filter, colored.
    pub(super) fn console(&self, id: &str, path: &Path, shown: usize) -> Element<Msg> {
        let Some(server) = self.servers.get(path) else {
            return text("");
        };
        let needle = self
            .filters
            .get(path)
            .map_or(String::new(), |f| f.to_lowercase());
        let matching: Vec<_> = server
            .lines
            .iter()
            .filter(|line| needle.is_empty() || line.text.to_lowercase().contains(&needle))
            .collect();
        let skip = matching.len().saturating_sub(shown);
        let lines = matching.into_iter().skip(skip).map(|line| {
            let spans = line
                .spans
                .iter()
                .filter_map(|(range, style)| {
                    Some((range.start, range.end, style.color?, style.bold))
                })
                .collect();
            (line.text.clone(), spans)
        });
        colored_log(id, lines).flex_1().min_h(px(80.))
    }

    pub(super) fn state_line(&self, server: &Server) -> String {
        self.tr(
            &format!(
                "{} · {} errors, {} warnings",
                self.state_text(server.state),
                server.errors,
                server.warnings
            ),
            &format!(
                "{} · {} Fehler, {} Warnungen",
                self.state_text(server.state),
                server.errors,
                server.warnings
            ),
        )
    }

    pub(super) fn tone_color(tone: Option<Tone>) -> Color {
        match tone {
            Some(Tone::Good) => rgb(0x2e9d57),
            Some(Tone::Warn) => rgb(0xd9a21b),
            Some(Tone::Bad) => rgb(0xd03030),
            _ => rgb(0x888888),
        }
    }

    /// One server in full: state, ports, buttons, filter and output.
    pub(super) fn server_page(&self, path: &Path) -> Element<Msg> {
        let (Some(server), Some(entry)) = (self.servers.get(path), self.entry(path)) else {
            return text(self.tr(
                "This server is not in the list.",
                "Dieser Server ist nicht in der Liste.",
            ));
        };
        let state = server.state;
        let project = path.to_path_buf();
        let ports = server.ports.iter().map(|&port| {
            button(format!("port {port} {}", path.display()))
                .small()
                .link()
                .label(format!(":{port}"))
                .on_click(Msg::OpenUrl(server.url(port)))
        });
        let repo = Self::repo_of(path).map(|repo| {
            let name = repo
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            button(format!("repo {}", path.display()))
                .small()
                .ghost()
                .label(self.tr(
                    &format!("Open repository {name}"),
                    &format!("Repository {name} öffnen"),
                ))
                .on_click(Msg::OpenRepo(repo))
        });
        let active = state.active();
        let filter = {
            let p = project.clone();
            input(format!("filter {}", path.display()))
                .prefix("search")
                .placeholder(self.tr("Filter output", "Ausgabe filtern"))
                .value(self.filters.get(path).cloned().unwrap_or_default())
                .on_change(move |t| Msg::Filter(p.clone(), t))
        };
        let icon_act = |id: &str, icon: &str, label: String, what: Do| {
            let p = project.clone();
            icon_button(format!("{id} {}", path.display()), icon, label).on_click(Msg::Do(p, what))
        };
        let stopping = !active || state == State::Stopping;
        v_flex()
            .size_full()
            .gap(px(8.))
            .child(
                panel()
                    .gap(px(8.))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .items_center()
                            .child(
                                text(entry.name())
                                    .text_color(Self::tone_color(self.server_tone(path))),
                            )
                            .child(text(self.state_line(server)))
                            .children(ports)
                            .child(div().flex_1())
                            .children(repo)
                            .child({
                                let p = project.clone();
                                div().w(px(180.)).child(
                                    input(format!("label {}", path.display()))
                                        .placeholder(self.tr("Own name", "Eigener Name"))
                                        .value(entry.label.clone().unwrap_or_default())
                                        .on_change(move |t| Msg::Label(p.clone(), t)),
                                )
                            }),
                    )
                    .child(
                        action_bar(format!("bar {}", path.display()))
                            .child(
                                icon_act(
                                    "start",
                                    "play",
                                    self.tr("Start", "Starten"),
                                    Do::Act(Act::Start),
                                )
                                .primary()
                                .disabled(active),
                            )
                            .child(
                                icon_act(
                                    "stop",
                                    "square",
                                    self.tr("Stop", "Stoppen"),
                                    Do::Act(Act::Stop),
                                )
                                .disabled(stopping),
                            )
                            .child(
                                icon_act(
                                    "restart",
                                    "rotate-cw",
                                    self.tr("Restart", "Neu starten"),
                                    Do::Act(Act::Restart),
                                )
                                .disabled(stopping),
                            )
                            .child(
                                icon_act(
                                    "copy",
                                    "copy",
                                    self.tr("Copy output", "Ausgabe kopieren"),
                                    Do::Copy,
                                )
                                .disabled(server.lines.is_empty()),
                            )
                            .child(
                                icon_act("clear", "eraser", self.tr("Clear", "Leeren"), Do::Clear)
                                    .disabled(server.lines.is_empty()),
                            )
                            .child(filter),
                    ),
            )
            .child(
                panel()
                    .flex_1()
                    .min_h_0()
                    .child(self.console("console", path, SHOWN)),
            )
    }

    /// The servers of a group side by side, as tiles of at most three columns.
    pub(super) fn group_page(&self, name: &str) -> Element<Msg> {
        let Some(group) = self.data.groups.iter().find(|g| g.name == name) else {
            return text(self.tr("This group does not exist.", "Diese Gruppe gibt es nicht."));
        };
        let columns = match group.servers.len() {
            0..=1 => 1,
            2..=4 => 2,
            _ => 3,
        };
        let tiles: Vec<Element<Msg>> = group
            .servers
            .iter()
            .filter_map(|path| {
                let server = self.servers.get(path)?;
                let entry = self.entry(path)?;
                Some(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(4.))
                        .border(px(1.))
                        .p(px(6.))
                        .child(
                            text(entry.name()).text_color(Self::tone_color(self.server_tone(path))),
                        )
                        .child(text(self.state_line(server)))
                        .child(self.console(&format!("tile {}", path.display()), path, 200)),
                )
            })
            .collect();
        let mut rows = v_flex().flex_1().min_h_0().gap(px(8.));
        let mut tiles = tiles.into_iter().peekable();
        while tiles.peek().is_some() {
            let mut row = h_flex().flex_1().min_h_0().gap(px(8.));
            for tile in tiles.by_ref().take(columns) {
                row = row.child(tile);
            }
            rows = rows.child(row);
        }
        v_flex()
            .size_full()
            .gap(px(8.))
            .child(
                panel().child(
                    action_bar(format!("bar {name}"))
                        .child(
                            icon_button(
                                format!("g-start {name}"),
                                "play",
                                self.tr("Start", "Starten"),
                            )
                            .primary()
                            .on_click(Msg::Group(name.to_owned(), Act::Start)),
                        )
                        .child(
                            icon_button(
                                format!("g-stop {name}"),
                                "square",
                                self.tr("Stop", "Stoppen"),
                            )
                            .on_click(Msg::Group(name.to_owned(), Act::Stop)),
                        )
                        .child(
                            icon_button(
                                format!("g-restart {name}"),
                                "rotate-cw",
                                self.tr("Restart", "Neu starten"),
                            )
                            .on_click(Msg::Group(name.to_owned(), Act::Restart)),
                        )
                        .child(
                            icon_button(
                                format!("g-delete {name}"),
                                "trash",
                                self.tr("Delete group", "Gruppe löschen"),
                            )
                            .on_click(Msg::DeleteGroup(group.name.clone())),
                        ),
                ),
            )
            .child(panel().flex_1().min_h_0().child(rows))
    }

    /// `flat`: Keel shows it inside a panel already (as a side of the overview).
    pub(super) fn servers_page(&self, flat: bool) -> Element<Msg> {
        let rows = self.data.servers.iter().map(|entry| {
            let server = self.servers.get(&entry.path);
            let state = server.map_or(State::Stopped, |s| s.state);
            let ports: Vec<String> = server
                .map(|s| s.ports.iter().map(|p| format!(":{p}")).collect())
                .unwrap_or_default();
            let issues = server.map_or(String::new(), |s| {
                if s.errors + s.warnings == 0 {
                    String::new()
                } else {
                    format!("{} / {}", s.errors, s.warnings)
                }
            });
            let groups: Vec<&str> = self
                .data
                .groups
                .iter()
                .filter(|g| g.servers.contains(&entry.path))
                .map(|g| g.name.as_str())
                .collect();
            (
                entry.path.to_string_lossy().into_owned(),
                vec![
                    entry.name(),
                    self.state_text(state),
                    ports.join(" "),
                    issues,
                    groups.join(", "),
                ],
            )
        });
        let groups = self.data.groups.iter().map(|group| {
            button(format!("open-group-{}", group.name))
                .label(group.name.clone())
                .on_click(Msg::Open(PageId::Group(&group.name).name()))
        });
        let menu = [
            MenuEntry::new("open", self.tr("Open", "Öffnen")),
            MenuEntry::new("start", self.tr("Start", "Starten")),
            MenuEntry::new("stop", self.tr("Stop", "Stoppen")),
            MenuEntry::new("restart", self.tr("Restart", "Neu starten")),
            MenuEntry::new(
                "remove",
                self.tr("Remove from list", "Aus der Liste nehmen"),
            ),
        ];
        let none = self.selected.is_empty();
        v_flex()
            .size_full()
            .gap(px(8.))
            .child(
                panel().flat(flat).child(
                    action_bar("servers-bar")
                        .child(
                            icon_button("start", "play", self.tr("Start", "Starten"))
                                .primary()
                                .disabled(none)
                                .on_click(Msg::Selected(Act::Start)),
                        )
                        .child(
                            icon_button("stop", "square", self.tr("Stop", "Stoppen"))
                                .disabled(none)
                                .on_click(Msg::Selected(Act::Stop)),
                        )
                        .child(
                            icon_button("restart", "rotate-cw", self.tr("Restart", "Neu starten"))
                                .disabled(none)
                                .on_click(Msg::Selected(Act::Restart)),
                        )
                        .child(
                            icon_button(
                                "pick-root",
                                "folder-open",
                                self.tr("Choose folder…", "Ordner wählen…"),
                            )
                            .on_click(Msg::PickRoot),
                        )
                        .child(
                            icon_button(
                                "add-root",
                                "folder-plus",
                                self.tr("Add and search", "Hinzufügen und suchen"),
                            )
                            .on_click(Msg::AddRoot),
                        )
                        .child(
                            icon_button(
                                "new-group",
                                "folder-tree",
                                self.tr("New group…", "Neue Gruppe…"),
                            )
                            .on_click(Msg::NewGroup),
                        )
                        .child(
                            input("root")
                                .prefix("folder-search")
                                .placeholder(self.tr(
                                    "Folder to search for projects",
                                    "Ordner, in dem Projekte gesucht werden",
                                ))
                                .value(self.root_input.clone())
                                .on_change(Msg::RootInput),
                        ),
                ),
            )
            .child(
                panel().flat(flat).id("drop").gap(px(8.)).flex_1().min_h_0().on_drop_files(Msg::Dropped).child(
                div().flex_1().min_h_0().child(
                    table("servers")
                        .columns([
                            self.tr("Server", "Server"),
                            self.tr("State", "Zustand"),
                            self.tr("Ports", "Ports"),
                            self.tr("Errors / warnings", "Fehler / Warnungen"),
                            self.tr("Groups", "Gruppen"),
                        ])
                        .rows(rows)
                        .selectable()
                        .selected(self.selected.clone())
                        .on_select(Msg::Select)
                        .menu(menu, Msg::Menu)
                        .on_open(|path| Msg::Open(PageId::Server(&path).name())),
                ))
                .child(h_flex().gap(px(8.)).flex_wrap().children(groups))
                .child(text(self.tr(
                    "Double-click a server to open it. Drop a folder here to look for projects in it.",
                    "Ein Doppelklick öffnet einen Server. Ziehe einen Ordner hierher, um darin nach Projekten zu suchen.",
                ))),
            )
    }

    pub(super) fn group_dialog(&self) -> Option<Dialog<Msg>> {
        let NewGroup {
            name,
            picked,
            error,
        } = self.new_group.as_ref()?;
        let options: Vec<String> = self.data.servers.iter().map(Entry::long_name).collect();
        let body = v_flex()
            .gap(px(8.))
            .child(
                input("group-name")
                    .placeholder(self.tr("Name", "Name"))
                    .value(name.clone())
                    .on_change(Msg::GroupName),
            )
            .child(
                combobox("group-servers")
                    .options(options)
                    .selected(picked.clone())
                    .on_change(Msg::GroupPick),
            )
            .child(text(error.clone()).text_color(rgb(0xd03030)));
        let title = self.tr("New group", "Neue Gruppe");
        let dialog = Dialog::new("group", title, Msg::Close, body)
            .ok(self.tr("Create", "Anlegen"), Msg::GroupSave);
        Some(dialog)
    }
}
