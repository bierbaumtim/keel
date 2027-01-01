//! The .NET servers of Keel, as a plugin: scan folders for projects, build and
//! run them, show their output and ports. Add the program under Settings,
//! Plugins.

mod ansi;
mod server;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use keel_dotnet::{Dotnet, listening_ports, projects};
use keel_plugin_sdk::*;
use serde::{Deserialize, Serialize};

use server::{Server, State};

/// How often servers are looked at while any is not stopped.
const TICK: Duration = Duration::from_millis(200);

/// Lines of one console that are sent to Keel.
// shortcut: the newest 500; the plugin keeps `console_lines`, and the filter
// reaches all of them. Page if the rest has to be scrolled to.
const SHOWN: usize = 500;

const CONSOLE_LINES: usize = 10_000;

/// The id and title of the part of the sidebar with the servers.
const SECTION: &str = ".NET";

/// What is stored. The names are those of Keel's old settings, which it hands over once.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Data {
    #[serde(alias = "server_roots")]
    roots: Vec<PathBuf>,
    servers: Vec<Entry>,
    groups: Vec<Grouping>,
    dotnet: Option<String>,
    scan_depth: Option<usize>,
    scan_skip: Vec<String>,
    console_lines: Option<usize>,
    stop_grace: Option<u64>,
    /// Sections of the sidebar that are folded.
    folded_sections: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Entry {
    /// The `.csproj` file.
    path: PathBuf,
    root: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
}

impl Entry {
    fn name(&self) -> String {
        self.label.clone().unwrap_or_else(|| {
            let stem = self.path.file_stem().unwrap_or_default();
            stem.to_string_lossy().into_owned()
        })
    }

    /// Tells projects of the same name apart.
    fn long_name(&self) -> String {
        let folder = self.path.parent().and_then(Path::file_name);
        match folder {
            Some(folder) => format!("{} ({})", self.name(), folder.to_string_lossy()),
            None => self.name(),
        }
    }
}

/// Servers shown and started together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Grouping {
    name: String,
    servers: Vec<PathBuf>,
}

impl Data {
    fn max_lines(&self) -> usize {
        self.console_lines
            .unwrap_or(CONSOLE_LINES)
            .clamp(100, 1_000_000)
    }

    fn grace(&self) -> Duration {
        self.stop_grace
            .map_or(keel_dotnet::GRACE, |s| Duration::from_secs(s.min(60)))
    }

    fn depth(&self) -> usize {
        self.scan_depth
            .unwrap_or(keel_dotnet::MAX_DEPTH)
            .clamp(1, 32)
    }
}

#[derive(Clone)]
enum Msg {
    Tick,
    Version {
        project: PathBuf,
        generation: u64,
        version: Result<u32, String>,
    },
    Stopped {
        project: PathBuf,
        result: Result<(), String>,
    },
    Ports(Vec<(u32, BTreeSet<u16>)>),
    Scanned(Vec<(PathBuf, Vec<PathBuf>)>),
    Select(Vec<String>),
    /// The filter of a server's page.
    Filter(PathBuf, String),
    Label(PathBuf, String),
    /// A server's page: start, stop, restart, copy and clear its output.
    Do(PathBuf, Do),
    OpenUrl(String),
    OpenRepo(PathBuf),
    PickRoot,
    Dropped(Vec<String>),
    RootInput(String),
    AddRoot,
    Start,
    Stop,
    Restart,
    /// An entry of a row's menu, and the row.
    Menu(String, String),
    /// The page of a server or group, which the sidebar may not have room for.
    Open(String),
    /// Start, stop or restart the servers of a group.
    Group(String, Act),
    DeleteGroup(String),
    NewGroup,
    GroupName(String),
    GroupPick(Vec<String>),
    GroupSave,
    Close,
}

#[derive(Clone, Copy, PartialEq)]
enum Do {
    Act(Act),
    Copy,
    Clear,
}

#[derive(Clone, Copy, PartialEq)]
enum Act {
    Start,
    Stop,
    Restart,
}

enum Ask {
    Group {
        name: String,
        picked: Vec<String>,
        error: String,
    },
}

struct Dotnets {
    data: Data,
    servers: BTreeMap<PathBuf, Server>,
    selected: Vec<String>,
    filters: BTreeMap<PathBuf, String>,
    root_input: String,
    ask: Option<Ask>,
    /// Asked of Keel last, so that it is only told when it changes.
    busy: u32,
    busy_paths: Vec<String>,
    /// Whether anything needs the ticks.
    active: Arc<AtomicBool>,
    ticks: u64,
    polling: bool,
    scanning: bool,
    german: bool,
}

impl Dotnets {
    fn new() -> Self {
        Self {
            data: Data::default(),
            servers: BTreeMap::new(),
            selected: Vec::new(),
            filters: BTreeMap::new(),
            root_input: String::new(),
            ask: None,
            busy: 0,
            busy_paths: Vec::new(),
            active: Arc::default(),
            ticks: 0,
            polling: false,
            scanning: false,
            german: false,
        }
    }

    fn tr(&self, en: &str, de: &str) -> String {
        if self.german { de } else { en }.to_owned()
    }

    fn dotnet(&self) -> Dotnet {
        let program = self.data.dotnet.clone().unwrap_or_else(|| "dotnet".into());
        Dotnet::new(program, std::env::vars_os().collect()).with_grace(self.data.grace())
    }

    fn save(&self, cx: &mut Context<Msg>) {
        if let Ok(data) = serde_json::to_value(&self.data) {
            cx.save(data);
        }
    }

    fn sync_servers(&mut self) {
        let lines = self.data.max_lines();
        for entry in &self.data.servers {
            self.servers
                .entry(entry.path.clone())
                .or_insert_with(|| Server::new(entry.path.clone(), lines))
                .max_lines = lines;
        }
        let known: Vec<_> = self.data.servers.iter().map(|e| e.path.clone()).collect();
        // A server taken out of the list keeps running until it is stopped.
        self.servers
            .retain(|path, server| known.contains(path) || server.state.active());
    }

    fn entry(&self, path: &Path) -> Option<&Entry> {
        self.data.servers.iter().find(|entry| entry.path == path)
    }

    /// The servers an action is for: the row it was chosen on, else the ticked ones.
    fn targets(&self, row: Option<String>) -> Vec<PathBuf> {
        match row {
            Some(row) => vec![PathBuf::from(row)],
            None => self.selected.iter().map(PathBuf::from).collect(),
        }
    }

    fn halt(&self, project: PathBuf, task: keel_dotnet::Task, cx: &mut Context<Msg>) {
        let proxy = cx.proxy();
        thread::spawn(move || {
            let result = task.stop().map_err(|error| error.to_string());
            proxy.send(Msg::Stopped { project, result });
        });
    }

    fn act(&mut self, paths: Vec<PathBuf>, act: Act, cx: &mut Context<Msg>) {
        for path in paths {
            let Some(server) = self.servers.get_mut(&path) else {
                continue;
            };
            let task = match act {
                Act::Start => {
                    server.start();
                    None
                }
                Act::Stop => server.stop(),
                Act::Restart => server.restart(),
            };
            if let Some(task) = task {
                self.halt(path, task, cx);
            }
        }
    }

    /// Lets the server that has waited longest build, once no other does, so
    /// that shared libraries are not written by two builds at once.
    fn build_next(&mut self, cx: &mut Context<Msg>) {
        if self.servers.values().any(|s| s.state == State::Building) {
            return;
        }
        let next = self
            .servers
            .iter()
            .filter_map(|(path, server)| Some((server.turn()?, path.clone())))
            .min();
        let Some((_, project)) = next else { return };
        let dotnet = self.dotnet();
        let Some(server) = self.servers.get_mut(&project) else {
            return;
        };
        if !server.begin() {
            return;
        }
        let (generation, proxy) = (server.generation, cx.proxy());
        thread::spawn(move || {
            let version = dotnet.version(&project).map_err(|error| error.to_string());
            proxy.send(Msg::Version {
                project,
                generation,
                version,
            });
        });
    }

    fn poll_ports(&mut self, cx: &mut Context<Msg>) {
        let starting = self.servers.values().any(|s| s.state == State::Starting);
        let every = if starting { 5 } else { 25 };
        if self.polling || !self.ticks.is_multiple_of(every) {
            return;
        }
        let groups: Vec<_> = self.servers.values().filter_map(Server::group).collect();
        if groups.is_empty() {
            return;
        }
        self.polling = true;
        let proxy = cx.proxy();
        thread::spawn(move || {
            let found = listening_ports(&groups).unwrap_or_default();
            proxy.send(Msg::Ports(
                groups
                    .iter()
                    .map(|g| (g.id(), found.get(&g.id()).cloned().unwrap_or_default()))
                    .collect(),
            ));
        });
    }

    /// After every message: the line of builds, what Keel is told, the ticks.
    fn settle(&mut self, cx: &mut Context<Msg>) {
        self.build_next(cx);
        let running = self.servers.values().filter(|s| s.state.active()).count() as u32;
        let paths: Vec<String> = self
            .servers
            .iter()
            .filter(|(_, server)| server.state.active())
            .map(|(path, _)| path.to_string_lossy().into_owned())
            .collect();
        if (running, &paths) != (self.busy, &self.busy_paths) {
            self.busy = running;
            self.busy_paths = paths.clone();
            let message = (running > 0).then(|| {
                self.tr(
                    &format!("{running} servers are running"),
                    &format!("{running} Server laufen"),
                )
            });
            cx.busy(running, paths, message);
        }
        self.active.store(running > 0, Ordering::Relaxed);
    }

    /// Remembers a folder to look for projects in, and looks.
    fn add_root(&mut self, root: PathBuf, cx: &mut Context<Msg>) {
        if !self.data.roots.contains(&root) {
            self.data.roots.push(root);
            self.save(cx);
        }
        self.scan(cx);
    }

    fn scan(&mut self, cx: &mut Context<Msg>) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        let (roots, depth, skip) = (
            self.data.roots.clone(),
            self.data.depth(),
            self.data.scan_skip.clone(),
        );
        let proxy = cx.proxy();
        thread::spawn(move || {
            let found = roots
                .into_iter()
                .map(|root| {
                    let found = projects(&root, depth, &skip);
                    (root, found)
                })
                .collect();
            proxy.send(Msg::Scanned(found));
        });
    }

    fn state_text(&self, state: State) -> String {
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
    fn tone(servers: impl IntoIterator<Item = (State, usize)>) -> Option<Tone> {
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

    fn server_tone(&self, path: &Path) -> Option<Tone> {
        let server = self.servers.get(path)?;
        Self::tone([(server.state, server.warnings)])
    }

    fn group_tone(&self, group: &Grouping) -> Option<Tone> {
        Self::tone(
            group
                .servers
                .iter()
                .filter_map(|path| self.servers.get(path))
                .map(|server| (server.state, server.warnings)),
        )
    }

    /// The nearest folder above the project with a `.git`.
    fn repo_of(project: &Path) -> Option<PathBuf> {
        project
            .ancestors()
            .skip(1)
            .find(|folder| folder.join(".git").exists())
            .map(Path::to_path_buf)
    }

    /// The output of a server: only what matches the filter, colored.
    fn console(&self, id: &str, path: &Path, shown: usize) -> Element<Msg> {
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

    fn state_line(&self, server: &Server) -> String {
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

    fn tone_color(tone: Option<Tone>) -> Color {
        match tone {
            Some(Tone::Good) => rgb(0x2e9d57),
            Some(Tone::Warn) => rgb(0xd9a21b),
            Some(Tone::Bad) => rgb(0xd03030),
            _ => rgb(0x888888),
        }
    }

    /// One server in full: state, ports, buttons, filter and output.
    fn server_page(&self, path: &Path) -> Element<Msg> {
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
    fn group_page(&self, name: &str) -> Element<Msg> {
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
}

impl Plugin for Dotnets {
    type Msg = Msg;

    fn language(&mut self, language: &str) {
        self.german = language.starts_with("de");
    }

    fn name(&self) -> String {
        ".NET".into()
    }

    fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").into()
    }

    fn sections(&self) -> Vec<Section> {
        vec![
            Section::new(SECTION, SECTION)
                .icon("square-terminal")
                .collapsible(),
        ]
    }

    fn pages(&self) -> Vec<Page> {
        vec![Page::new("servers", self.tr("Servers", "Server"))]
    }

    /// The servers as a side of Keel's overview.
    fn overview(&self) -> Vec<Page> {
        vec![Page::new("overview", self.tr("Servers", "Server"))]
    }

    fn settings(&self) -> Vec<Field> {
        vec![
            Field::text("dotnet", self.tr("dotnet program", "dotnet-Programm"))
                .placeholder("dotnet")
                .description(self.tr(
                    "Empty: found through the PATH.",
                    "Leer: wird über den PATH gefunden.",
                )),
            Field::number(
                "lines",
                self.tr("Lines of output kept", "Zeilen Ausgabe, die bleiben"),
            )
            .range(100., 1_000_000.),
            Field::number(
                "grace",
                self.tr(
                    "Seconds to stop a server",
                    "Sekunden zum Stoppen eines Servers",
                ),
            )
            .range(0., 60.),
        ]
    }

    fn commands(&self) -> Vec<Command> {
        let title = self.tr(
            "Search the folders for new projects",
            "Ordner nach neuen Projekten durchsuchen",
        );
        vec![Command::new("scan", title)]
    }

    /// The servers and groups, and for the command center what each can do.
    fn content(&self) -> Content {
        let mut entries = Vec::new();
        let mut commands = Vec::new();
        for server_entry in &self.data.servers {
            let server = self.servers.get(&server_entry.path);
            let path = server_entry.path.to_string_lossy();
            let active = server.is_some_and(|s| s.state.active());
            let name = server_entry.name();
            let mut entry = keel_plugin_sdk::Entry::new(format!("s:{path}"), name.clone());
            entry.tone = self.server_tone(&server_entry.path);
            if let Some(port) = server.and_then(|s| s.ports.first()) {
                entry = entry.detail(format!(":{port}"));
            }
            let (icon, label, command) = if active {
                let title = self.tr(&format!("Stop {name}"), &format!("{name} stoppen"));
                commands.push(Command::new(format!("stop:{path}"), title));
                let title = self.tr(&format!("Restart {name}"), &format!("{name} neu starten"));
                commands.push(Command::new(format!("restart:{path}"), title));
                ("square", self.tr("Stop", "Stoppen"), format!("stop:{path}"))
            } else {
                let title = self.tr(&format!("Start {name}"), &format!("{name} starten"));
                commands.push(Command::new(format!("start:{path}"), title));
                ("play", self.tr("Start", "Starten"), format!("start:{path}"))
            };
            entries.push(entry.action(icon, label, command));
        }
        for group in &self.data.groups {
            let mut entry = keel_plugin_sdk::Entry::new(format!("g:{}", group.name), &group.name);
            entry.tone = self.group_tone(group);
            entries.push(entry);
        }

        let running = self.servers.values().filter(|s| s.state.active()).count();
        let running = Mark {
            tone: None,
            detail: Some(self.tr(&format!("{running} running"), &format!("{running} laufen"))),
        };
        let section = SectionContent {
            collapsed: self.data.folded_sections.iter().any(|name| name == SECTION),
            entries,
        };
        let settings = [
            (
                "dotnet",
                self.data.dotnet.clone().unwrap_or_default().into(),
            ),
            ("lines", (self.data.max_lines() as f64).into()),
            ("grace", (self.data.grace().as_secs() as f64).into()),
        ];
        Content {
            sections: [(SECTION.to_owned(), section)].into(),
            marks: [("overview".to_owned(), running)].into(),
            settings: settings
                .map(|(id, value): (&str, Value)| (id.to_owned(), value))
                .into(),
            commands: Some(commands),
        }
    }

    /// The button of a page in Keel's sidebar, or an entry of the command center.
    fn command(&mut self, command: &str, cx: &mut Context<Msg>) {
        let (act, path) = match command.split_once(':') {
            Some(("start", path)) => (Act::Start, path),
            Some(("stop", path)) => (Act::Stop, path),
            Some(("restart", path)) => (Act::Restart, path),
            _ => {
                if command == "scan" {
                    self.scan(cx);
                }
                return;
            }
        };
        self.act(vec![PathBuf::from(path)], act, cx);
        self.settle(cx);
    }

    fn folder(&mut self, _id: &str, path: PathBuf, cx: &mut Context<Msg>) {
        self.add_root(path, cx);
        self.settle(cx);
    }

    fn load(&mut self, data: Value, cx: &mut Context<Msg>) {
        self.data = serde_json::from_value(data).unwrap_or_default();
        self.sync_servers();
        let (proxy, active) = (cx.proxy(), self.active.clone());
        thread::spawn(move || {
            loop {
                thread::sleep(TICK);
                if active.load(Ordering::Relaxed) {
                    proxy.send(Msg::Tick);
                }
            }
        });
    }

    fn section(&mut self, section: &str, collapsed: bool, cx: &mut Context<Msg>) {
        self.data.folded_sections.retain(|name| name != section);
        if collapsed {
            self.data.folded_sections.push(section.to_owned());
        }
        self.save(cx);
    }

    fn setting(&mut self, id: &str, value: Value, cx: &mut Context<Msg>) {
        let word = value
            .as_str()
            .map(str::trim)
            .filter(|word| !word.is_empty())
            .map(str::to_owned);
        let number = value.as_f64().map(|n| n.max(0.) as u64);
        match id {
            "dotnet" => self.data.dotnet = word,
            "lines" => self.data.console_lines = number.map(|n| n as usize),
            "grace" => self.data.stop_grace = number,
            _ => return,
        }
        self.sync_servers();
        self.save(cx);
    }

    fn closed(&mut self) {
        let tasks: Vec<_> = self
            .servers
            .values_mut()
            .filter_map(Server::take_task)
            .collect();
        thread::scope(|scope| {
            for task in tasks {
                scope.spawn(move || task.stop());
            }
        });
    }

    fn update(&mut self, msg: Msg, cx: &mut Context<Msg>) {
        match msg {
            Msg::Tick => {
                self.ticks += 1;
                let dotnet = self.dotnet();
                for server in self.servers.values_mut() {
                    server.tick(&dotnet);
                }
                self.poll_ports(cx);
            }
            Msg::Version {
                project,
                generation,
                version,
            } => {
                let dotnet = self.dotnet();
                if let Some(server) = self.servers.get_mut(&project) {
                    server.version_known(&dotnet, generation, version);
                }
            }
            Msg::Stopped { project, result } => {
                if let Some(server) = self.servers.get_mut(&project) {
                    server.stopped(result);
                }
            }
            Msg::Ports(found) => {
                self.polling = false;
                for server in self.servers.values_mut() {
                    let id = server.group().map(|g| g.id());
                    if let Some((_, ports)) = found.iter().find(|(group, _)| Some(*group) == id) {
                        server.set_ports(ports.clone());
                    }
                }
            }
            Msg::Scanned(found) => {
                self.scanning = false;
                let mut added = 0;
                for (root, paths) in found {
                    for path in paths {
                        if self.entry(&path).is_none() {
                            self.data.servers.push(Entry {
                                path,
                                root: root.clone(),
                                label: None,
                            });
                            added += 1;
                        }
                    }
                }
                self.sync_servers();
                self.save(cx);
                let text = if added == 0 {
                    self.tr("No new projects found.", "Keine neuen Projekte gefunden.")
                } else {
                    self.tr(
                        &format!("{added} projects added."),
                        &format!("{added} Projekte hinzugefügt."),
                    )
                };
                cx.notify(Level::Info, text);
            }
            Msg::Select(keys) => self.selected = keys,
            Msg::Filter(project, text) => {
                self.filters.insert(project, text);
            }
            Msg::Label(project, text) => {
                let label = (!text.trim().is_empty()).then(|| text.trim().to_owned());
                if let Some(entry) = self.data.servers.iter_mut().find(|e| e.path == project) {
                    entry.label = label;
                    self.save(cx);
                }
            }
            Msg::Do(project, what) => match what {
                Do::Act(act) => self.act(vec![project], act, cx),
                Do::Copy => {
                    if let Some(server) = self.servers.get(&project) {
                        let lines: Vec<&str> =
                            server.lines.iter().map(|l| l.text.as_str()).collect();
                        cx.copy(lines.join("\n"));
                    }
                }
                Do::Clear => {
                    if let Some(server) = self.servers.get_mut(&project) {
                        server.lines.clear();
                    }
                }
            },
            Msg::OpenUrl(url) => cx.open_url(url),
            Msg::OpenRepo(path) => cx.open_repo(path),
            Msg::PickRoot => cx.pick_folder("root"),
            Msg::Dropped(paths) => {
                for path in paths.into_iter().map(PathBuf::from).filter(|p| p.is_dir()) {
                    self.add_root(path, cx);
                }
            }
            Msg::RootInput(text) => self.root_input = text,
            Msg::AddRoot => {
                let root = PathBuf::from(self.root_input.trim());
                if root.is_dir() {
                    self.root_input.clear();
                    // The field is on the page and on the side of the overview.
                    cx.set_value("servers", "root", "");
                    cx.set_value("overview", "root", "");
                    self.add_root(root, cx);
                } else {
                    cx.notify(
                        Level::Error,
                        self.tr(
                            "That folder does not exist.",
                            "Diesen Ordner gibt es nicht.",
                        ),
                    );
                }
            }
            Msg::Start => self.act(self.targets(None), Act::Start, cx),
            Msg::Stop => self.act(self.targets(None), Act::Stop, cx),
            Msg::Restart => self.act(self.targets(None), Act::Restart, cx),
            Msg::Open(page) => cx.open_page(page),
            Msg::Menu(entry, row) => match entry.as_str() {
                "start" => self.act(self.targets(Some(row)), Act::Start, cx),
                "stop" => self.act(self.targets(Some(row)), Act::Stop, cx),
                "open" => cx.open_page(format!("s:{row}")),
                "restart" => self.act(self.targets(Some(row)), Act::Restart, cx),
                // Takes it out of the list; the files stay.
                "remove" => {
                    let path = PathBuf::from(row);
                    self.data.servers.retain(|e| e.path != path);
                    for group in &mut self.data.groups {
                        group.servers.retain(|p| *p != path);
                    }
                    self.selected.retain(|p| Path::new(p) != path);
                    self.act(vec![path], Act::Stop, cx);
                    self.sync_servers();
                    self.save(cx);
                }
                _ => {}
            },
            Msg::Group(name, act) => {
                let paths = self
                    .data
                    .groups
                    .iter()
                    .find(|g| g.name == name)
                    .map(|g| g.servers.clone())
                    .unwrap_or_default();
                self.act(paths, act, cx);
            }
            Msg::DeleteGroup(name) => {
                self.data.groups.retain(|g| g.name != name);
                self.save(cx);
            }
            Msg::NewGroup => {
                self.ask = Some(Ask::Group {
                    name: String::new(),
                    picked: Vec::new(),
                    error: String::new(),
                });
            }
            Msg::GroupName(text) => {
                if let Some(Ask::Group { name, .. }) = &mut self.ask {
                    *name = text;
                }
            }
            Msg::GroupPick(list) => {
                if let Some(Ask::Group { picked, .. }) = &mut self.ask {
                    *picked = list;
                }
            }
            Msg::GroupSave => {
                let Some(Ask::Group {
                    name,
                    picked,
                    error,
                }) = &mut self.ask
                else {
                    return;
                };
                let name = name.trim().to_owned();
                let used = self.data.groups.iter().any(|g| g.name == name);
                if name.is_empty() || used {
                    *error = if used {
                        "A group of that name exists.".into()
                    } else {
                        "A name is needed.".into()
                    };
                    return;
                }
                let servers = self
                    .data
                    .servers
                    .iter()
                    .filter(|e| picked.contains(&e.long_name()))
                    .map(|e| e.path.clone())
                    .collect();
                self.data.groups.push(Grouping { name, servers });
                self.ask = None;
                self.save(cx);
            }
            Msg::Close => self.ask = None,
        }
        self.settle(cx);
    }

    fn view(&self, page: &str) -> Element<Msg> {
        if let Some(path) = page.strip_prefix("s:") {
            return self.server_page(Path::new(path));
        }
        if let Some(name) = page.strip_prefix("g:") {
            return self.group_page(name);
        }
        self.servers_page(page == "overview")
    }

    fn dialog(&self) -> Option<Dialog<Msg>> {
        self.ask_dialog()
    }
}

impl Dotnets {
    /// `flat`: Keel shows it inside a panel already (as a side of the overview).
    fn servers_page(&self, flat: bool) -> Element<Msg> {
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
                .on_click(Msg::Open(format!("g:{}", group.name)))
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
                                .on_click(Msg::Start),
                        )
                        .child(
                            icon_button("stop", "square", self.tr("Stop", "Stoppen"))
                                .disabled(none)
                                .on_click(Msg::Stop),
                        )
                        .child(
                            icon_button("restart", "rotate-cw", self.tr("Restart", "Neu starten"))
                                .disabled(none)
                                .on_click(Msg::Restart),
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
                        .on_open(|path| Msg::Open(format!("s:{path}"))),
                ))
                .child(h_flex().gap(px(8.)).flex_wrap().children(groups))
                .child(text(self.tr(
                    "Double-click a server to open it. Drop a folder here to look for projects in it.",
                    "Ein Doppelklick öffnet einen Server. Ziehe einen Ordner hierher, um darin nach Projekten zu suchen.",
                ))),
            )
    }

    fn ask_dialog(&self) -> Option<Dialog<Msg>> {
        match self.ask.as_ref()? {
            Ask::Group {
                name,
                picked,
                error,
            } => {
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
                Some(
                    Dialog::new(
                        "group",
                        self.tr("New group", "Neue Gruppe"),
                        Msg::Close,
                        body,
                    )
                    .ok(self.tr("Create", "Anlegen"), Msg::GroupSave),
                )
            }
        }
    }
}

fn main() -> std::io::Result<()> {
    run(Dotnets::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_settings_of_keel_before_the_plugin_and_ignores_garbage() {
        let old = json!({
            "server_roots": ["/s"],
            "servers": [{"path": "/s/Api/Api.csproj", "root": "/s"}],
            "groups": [{"name": "g", "servers": ["/s/Api/Api.csproj"]}],
            "stop_grace": 5,
        });
        let data: Data = serde_json::from_value(old).unwrap();
        assert_eq!(data.roots, [PathBuf::from("/s")]);
        assert_eq!(data.servers[0].name(), "Api");
        assert_eq!(data.servers[0].long_name(), "Api (Api)");
        assert_eq!(data.grace(), Duration::from_secs(5));
        assert!(serde_json::from_value::<Data>(json!(3)).is_err());
    }

    #[test]
    fn lists_servers_and_a_group_without_a_process() {
        let mut plugin = Dotnets::new();
        plugin.data.servers.push(Entry {
            path: "/s/a.csproj".into(),
            root: "/s".into(),
            label: None,
        });
        plugin.data.groups.push(Grouping {
            name: "g".into(),
            servers: vec!["/s/a.csproj".into()],
        });
        plugin.sync_servers();
        plugin.selected = vec!["/s/a.csproj".into()];
        // Drawing needs no process; the SDK turns these into the tree.
        let _ = (plugin.view("servers"), plugin.dialog(), plugin.content());
        assert_eq!(plugin.targets(None), [PathBuf::from("/s/a.csproj")]);
    }

    #[test]
    fn marks_a_page_by_its_worst_server() {
        use State::{Building, Failed, Running, Stopped};
        assert_eq!(Dotnets::tone([]), None);
        assert_eq!(Dotnets::tone([(Stopped, 3)]), None);
        assert_eq!(Dotnets::tone([(Running, 0)]), Some(Tone::Good));
        assert_eq!(Dotnets::tone([(Running, 1)]), Some(Tone::Warn));
        assert_eq!(
            Dotnets::tone([(Running, 0), (Building, 0)]),
            Some(Tone::Warn)
        );
        assert_eq!(
            Dotnets::tone([(Running, 0), (Failed(None), 0)]),
            Some(Tone::Bad)
        );
    }

    /// Keel's side of a start: hello, the saved data, the end of the input.
    #[test]
    fn registers_a_page_for_each_server_and_group() {
        let data = json!({
            "servers": [{"path": "/s/Api/Api.csproj", "root": "/s"}],
            "groups": [{"name": "all", "servers": ["/s/Api/Api.csproj"]}],
        });
        let input = format!(
            "{}\n{}\n",
            json!({"type": "hello", "protocol": "0.2", "language": "de"}),
            json!({"type": "ready", "data": data}),
        );
        let mut out = Vec::new();
        run_on(
            Dotnets::new(),
            std::io::Cursor::new(input.into_bytes()),
            &mut out,
        )
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        let register = said(&text, "register");
        let update = said(&text, "update");
        assert_eq!(register["overview"][0]["id"], "overview");
        let entries = &update["sections"][".NET"]["entries"];
        let ids: Vec<&str> = entries
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["s:/s/Api/Api.csproj", "g:all"]);
        assert_eq!(entries[0]["action"]["command"], "start:/s/Api/Api.csproj");
        assert_eq!(update["marks"]["overview"]["detail"], "0 laufen");
    }

    /// The last message of this kind.
    fn said(output: &str, kind: &str) -> Value {
        let of_kind = format!("{{\"type\":\"{kind}\"");
        let last = output.lines().rfind(|l| l.starts_with(&of_kind)).unwrap();
        serde_json::from_str(last).unwrap()
    }

    /// Keel says a section was folded; the plugin keeps it and registers it so.
    #[test]
    fn keeps_a_folded_section_and_says_so() {
        let data = json!({"servers": [{"path": "/s/Api/Api.csproj", "root": "/s"}]});
        let input = format!(
            "{}\n{}\n{}\n",
            json!({"type": "hello", "protocol": "0.2", "language": "en"}),
            json!({"type": "ready", "data": data}),
            json!({"type": "section", "section": ".NET", "collapsed": true}),
        );
        let mut out = Vec::new();
        run_on(
            Dotnets::new(),
            std::io::Cursor::new(input.into_bytes()),
            &mut out,
        )
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(said(&text, "update")["sections"][".NET"]["collapsed"], true);
        let saved = text.lines().rfind(|l| l.contains("\"save\"")).unwrap();
        let saved: Value = serde_json::from_str(saved).unwrap();
        assert_eq!(saved["data"]["folded_sections"], json!([".NET"]));
    }

    /// The sidebar has room for only some: the Servers page reaches the others.
    #[test]
    fn opens_a_server_from_its_row() {
        let data = json!({"servers": [{"path": "/s/Api/Api.csproj", "root": "/s"}]});
        let input = format!(
            "{}\n{}\n{}\n{}\n",
            json!({"type": "hello", "protocol": "0.2", "language": "en"}),
            json!({"type": "ready", "data": data}),
            json!({"type": "show", "page": "servers"}),
            json!({"type": "event", "surface": "servers", "node": "servers",
                "name": "on_open", "value": "/s/Api/Api.csproj"}),
        );
        let mut out = Vec::new();
        run_on(
            Dotnets::new(),
            std::io::Cursor::new(input.into_bytes()),
            &mut out,
        )
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(said(&text, "open_page")["page"], "s:/s/Api/Api.csproj");
    }

    /// Settings are on Keel's settings page; a change comes as a message.
    #[test]
    fn takes_its_settings_from_keels_settings_page() {
        let input = format!(
            "{}\n{}\n{}\n{}\n",
            json!({"type": "hello", "protocol": "0.2", "language": "en"}),
            json!({"type": "ready", "data": json!({})}),
            json!({"type": "setting", "id": "grace", "value": 12.0}),
            json!({"type": "setting", "id": "dotnet", "value": " /opt/dotnet "}),
        );
        let mut out = Vec::new();
        run_on(
            Dotnets::new(),
            std::io::Cursor::new(input.into_bytes()),
            &mut out,
        )
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        let first = text.lines().find(|l| l.contains("\"register\"")).unwrap();
        let first: Value = serde_json::from_str(first).unwrap();
        let ids: Vec<&str> = first["settings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["dotnet", "lines", "grace"]);
        let saved = text.lines().rfind(|l| l.contains("\"save\"")).unwrap();
        let saved: Value = serde_json::from_str(saved).unwrap();
        assert_eq!(saved["data"]["stop_grace"], 12);
        assert_eq!(saved["data"]["dotnet"], "/opt/dotnet");
    }
}
