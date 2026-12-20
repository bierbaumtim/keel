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
    Filter(String),
    RootInput(String),
    AddRoot,
    Start,
    Stop,
    Restart,
    Clear,
    /// An entry of a row's menu, and the row.
    Menu(String, String),
    /// Start, stop or restart the servers of a group.
    Group(String, Act),
    DeleteGroup(String),
    NewGroup,
    GroupName(String),
    GroupPick(Vec<String>),
    GroupSave,
    OpenSettings,
    Field(Field, String),
    Close,
}

#[derive(Clone, Copy, PartialEq)]
enum Act {
    Start,
    Stop,
    Restart,
}

#[derive(Clone, Copy)]
enum Field {
    Dotnet,
    Lines,
    Grace,
}

enum Ask {
    Group {
        name: String,
        picked: Vec<String>,
        error: String,
    },
    Settings,
}

struct Dotnets {
    data: Data,
    servers: BTreeMap<PathBuf, Server>,
    selected: Vec<String>,
    filter: String,
    root_input: String,
    ask: Option<Ask>,
    /// Asked of Keel last, so that it is only told when it changes.
    busy: u32,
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
            filter: String::new(),
            root_input: String::new(),
            ask: None,
            busy: 0,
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
        if running != self.busy {
            self.busy = running;
            cx.busy(running);
        }
        self.active.store(running > 0, Ordering::Relaxed);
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

    fn group_view(&self, group: &Grouping) -> Element<Msg> {
        let name = group.name.clone();
        let act = |id: &str, label: String, act: Act| {
            let name = name.clone();
            button(format!("{id} {name}"))
                .small()
                .label(label)
                .on_click(Msg::Group(name, act))
        };
        let states: Vec<String> = group
            .servers
            .iter()
            .filter_map(|path| self.servers.get(path))
            .map(|s| self.state_text(s.state))
            .collect();
        h_flex()
            .gap(px(8.))
            .child(text(format!("{}: {}", group.name, states.join(", "))))
            .child(act("g-start", self.tr("Start", "Starten"), Act::Start))
            .child(act("g-stop", self.tr("Stop", "Stoppen"), Act::Stop))
            .child(act(
                "g-restart",
                self.tr("Restart", "Neu starten"),
                Act::Restart,
            ))
            .child(
                button(format!("g-delete {}", group.name))
                    .small()
                    .danger()
                    .label(self.tr("Delete group", "Gruppe löschen"))
                    .on_click(Msg::DeleteGroup(group.name.clone())),
            )
    }

    fn console(&self) -> Element<Msg> {
        let Some(server) = self
            .selected
            .first()
            .and_then(|path| self.servers.get(Path::new(path)))
        else {
            return text(self.tr(
                "Tick a server to see its output.",
                "Wähle einen Server, um seine Ausgabe zu sehen.",
            ));
        };
        let needle = self.filter.to_lowercase();
        let matching: Vec<&String> = server
            .lines
            .iter()
            .filter(|line| needle.is_empty() || line.to_lowercase().contains(&needle))
            .collect();
        let skip = matching.len().saturating_sub(SHOWN);
        let urls: Vec<String> = server.ports.iter().map(|&p| server.url(p)).collect();
        v_flex()
            .gap(px(4.))
            .size_full()
            .child(text(format!(
                "{} · {} · {}",
                self.state_text(server.state),
                urls.join("  "),
                self.tr(
                    &format!("{} errors, {} warnings", server.errors, server.warnings),
                    &format!("{} Fehler, {} Warnungen", server.errors, server.warnings)
                )
            )))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        input("filter")
                            .placeholder(self.tr("Filter output", "Ausgabe filtern"))
                            .value(self.filter.clone())
                            .on_change(Msg::Filter),
                    )
                    .child(
                        button("clear")
                            .small()
                            .label(self.tr("Clear", "Leeren"))
                            .on_click(Msg::Clear),
                    ),
            )
            .child(
                log(
                    "console",
                    matching.into_iter().skip(skip).cloned().collect::<Vec<_>>(),
                )
                .flex_1()
                .min_h(px(120.)),
            )
    }
}

impl Plugin for Dotnets {
    type Msg = Msg;

    fn name(&self) -> String {
        ".NET".into()
    }

    fn pages(&self) -> Vec<Item> {
        vec![Item::new("servers", self.tr("Servers", "Server"))]
    }

    fn load(&mut self, data: Value, cx: &mut Context<Msg>) {
        self.german = cx.language().starts_with("de");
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
            Msg::Filter(text) => self.filter = text,
            Msg::RootInput(text) => self.root_input = text,
            Msg::AddRoot => {
                let root = PathBuf::from(self.root_input.trim());
                if root.is_dir() {
                    if !self.data.roots.contains(&root) {
                        self.data.roots.push(root);
                    }
                    self.root_input.clear();
                    self.save(cx);
                    self.scan(cx);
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
            Msg::Clear => {
                if let Some(server) = self
                    .selected
                    .first()
                    .and_then(|p| self.servers.get_mut(Path::new(p)))
                {
                    server.lines.clear();
                }
            }
            Msg::Menu(entry, row) => match entry.as_str() {
                "start" => self.act(self.targets(Some(row)), Act::Start, cx),
                "stop" => self.act(self.targets(Some(row)), Act::Stop, cx),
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
            Msg::OpenSettings => self.ask = Some(Ask::Settings),
            Msg::Field(field, text) => {
                let word = (!text.trim().is_empty()).then(|| text.trim().to_owned());
                match field {
                    Field::Dotnet => self.data.dotnet = word,
                    Field::Lines => self.data.console_lines = word.and_then(|w| w.parse().ok()),
                    Field::Grace => self.data.stop_grace = word.and_then(|w| w.parse().ok()),
                }
                self.sync_servers();
                self.save(cx);
            }
            Msg::Close => self.ask = None,
        }
        self.settle(cx);
    }

    fn view(&self, _page: &str) -> Element<Msg> {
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
        let menu = [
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
                h_flex()
                    .gap(px(8.))
                    .child(
                        button("start")
                            .small()
                            .primary()
                            .label(self.tr("Start", "Starten"))
                            .disabled(none)
                            .on_click(Msg::Start),
                    )
                    .child(
                        button("stop")
                            .small()
                            .label(self.tr("Stop", "Stoppen"))
                            .disabled(none)
                            .on_click(Msg::Stop),
                    )
                    .child(
                        button("restart")
                            .small()
                            .label(self.tr("Restart", "Neu starten"))
                            .disabled(none)
                            .on_click(Msg::Restart),
                    )
                    .child(
                        input("root")
                            .placeholder(self.tr(
                                "Folder to search for projects",
                                "Ordner, in dem Projekte gesucht werden",
                            ))
                            .value(self.root_input.clone())
                            .on_change(Msg::RootInput),
                    )
                    .child(
                        button("add-root")
                            .small()
                            .label(self.tr("Add and search", "Hinzufügen und suchen"))
                            .on_click(Msg::AddRoot),
                    )
                    .child(
                        button("new-group")
                            .small()
                            .label(self.tr("New group…", "Neue Gruppe…"))
                            .on_click(Msg::NewGroup),
                    )
                    .child(
                        button("settings")
                            .small()
                            .ghost()
                            .label(self.tr("Settings…", "Einstellungen…"))
                            .on_click(Msg::OpenSettings),
                    ),
            )
            .child(
                div().h(px(220.)).child(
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
                        .menu(menu, Msg::Menu),
                ),
            )
            .children(self.data.groups.iter().map(|g| self.group_view(g)))
            .child(div().flex_1().min_h_0().child(self.console()))
    }

    fn dialog(&self) -> Option<Dialog<Msg>> {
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
                    Dialog::new(self.tr("New group", "Neue Gruppe"), Msg::Close, body)
                        .ok(self.tr("Create", "Anlegen"), Msg::GroupSave),
                )
            }
            Ask::Settings => {
                let field = |id: &str, label: String, value: String, field: Field| {
                    v_flex().gap(px(4.)).child(text(label)).child(
                        input(id)
                            .value(value)
                            .on_change(move |t| Msg::Field(field, t)),
                    )
                };
                let body = v_flex()
                    .gap(px(8.))
                    .child(field(
                        "dotnet",
                        self.tr(
                            "dotnet program (empty: from the PATH)",
                            "dotnet-Programm (leer: aus dem PATH)",
                        ),
                        self.data.dotnet.clone().unwrap_or_default(),
                        Field::Dotnet,
                    ))
                    .child(field(
                        "lines",
                        self.tr("Lines of output kept", "Zeilen Ausgabe, die bleiben"),
                        self.data.max_lines().to_string(),
                        Field::Lines,
                    ))
                    .child(field(
                        "grace",
                        self.tr(
                            "Seconds to stop a server",
                            "Sekunden zum Stoppen eines Servers",
                        ),
                        self.data.grace().as_secs().to_string(),
                        Field::Grace,
                    ));
                Some(Dialog::new(
                    self.tr("Settings", "Einstellungen"),
                    Msg::Close,
                    body,
                ))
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
        plugin.ask = Some(Ask::Settings);
        // Drawing needs no process; the SDK turns these into the tree.
        let _ = (plugin.view("servers"), plugin.dialog(), plugin.pages());
        assert_eq!(plugin.targets(None), [PathBuf::from("/s/a.csproj")]);
    }
}
