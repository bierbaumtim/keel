//! One server: its processes and its output. Driven by [`Server::tick`]; no
//! thread of its own, so the plugin decides what blocks.

use std::collections::{BTreeSet, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use keel_dotnet::{Dotnet, Group, Task};

use crate::ansi::{Line, parse};

/// A process without a port counts as running after this long.
const PATIENCE: Duration = Duration::from_secs(30);

/// Oldest .NET SDK that is supported.
pub const MIN_SDK: u32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Stopped,
    /// In line to be built; one build runs at a time.
    Waiting,
    Building,
    Starting,
    Running,
    Stopping,
    Failed(Option<i32>),
}

impl State {
    pub fn active(self) -> bool {
        !matches!(self, State::Stopped | State::Failed(_))
    }
}

pub struct Server {
    pub project: PathBuf,
    pub state: State,
    task: Option<Task>,
    output: (Sender<String>, Receiver<String>),
    pub lines: VecDeque<Line>,
    pub max_lines: usize,
    pub ports: BTreeSet<u16>,
    /// Ports the output named with `https`.
    secure: BTreeSet<u16>,
    started: Instant,
    /// Errors and warnings in the output since the start.
    pub errors: usize,
    pub warnings: usize,
    /// Build messages counted, as the build repeats them in its summary.
    diagnostics: HashSet<String>,
    /// Tells a late answer about an earlier start to go away.
    pub generation: u64,
    restart: bool,
    turn: u64,
}

impl Server {
    pub fn new(project: PathBuf, max_lines: usize) -> Self {
        Self {
            project,
            state: State::Stopped,
            task: None,
            output: channel(),
            lines: VecDeque::new(),
            max_lines,
            ports: BTreeSet::new(),
            secure: BTreeSet::new(),
            started: Instant::now(),
            errors: 0,
            warnings: 0,
            diagnostics: HashSet::new(),
            generation: 0,
            restart: false,
            turn: 0,
        }
    }

    /// The place in the line of builds, while waiting for it.
    pub fn turn(&self) -> Option<u64> {
        (self.state == State::Waiting).then_some(self.turn)
    }

    /// What to ask the system for ports, while there can be any.
    pub fn group(&self) -> Option<Group> {
        matches!(self.state, State::Starting | State::Running)
            .then(|| self.task.as_ref().map(Task::group))
            .flatten()
    }

    pub fn url(&self, port: u16) -> String {
        let scheme = if self.secure.contains(&port) {
            "https"
        } else {
            "http"
        };
        format!("{scheme}://localhost:{port}")
    }

    /// Gets in line; the plugin calls [`Server::begin`] when it is this one's turn.
    pub fn start(&mut self) {
        if self.state.active() {
            return;
        }
        static TURNS: AtomicU64 = AtomicU64::new(0);
        self.turn = TURNS.fetch_add(1, Ordering::Relaxed);
        self.generation += 1;
        self.lines.clear();
        self.ports.clear();
        self.secure.clear();
        (self.errors, self.warnings) = (0, 0);
        self.diagnostics.clear();
        self.output = channel();
        self.state = State::Waiting;
    }

    /// Its turn: the SDK is checked next, off the UI.
    pub fn begin(&mut self) -> bool {
        if self.state != State::Waiting {
            return false;
        }
        self.state = State::Building;
        true
    }

    pub fn version_known(
        &mut self,
        dotnet: &Dotnet,
        generation: u64,
        version: Result<u32, String>,
    ) {
        if self.generation != generation || self.state != State::Building {
            return;
        }
        match version {
            Ok(version) if version >= MIN_SDK => self.spawn(dotnet, Dotnet::build),
            Ok(version) => self.fail(format!(
                "The .NET SDK {version} is too old, {MIN_SDK} or newer is needed."
            )),
            Err(error) => self.fail(format!("dotnet cannot be run: {error}")),
        }
    }

    fn spawn(
        &mut self,
        dotnet: &Dotnet,
        step: fn(&Dotnet, &std::path::Path, Sender<String>) -> std::io::Result<Task>,
    ) {
        match step(dotnet, &self.project, self.output.0.clone()) {
            Ok(task) => self.task = Some(task),
            Err(error) => self.fail(format!("dotnet cannot be run: {error}")),
        }
    }

    fn fail(&mut self, message: String) {
        self.append(&message);
        self.state = State::Failed(None);
    }

    /// Takes over new output and follows the process. `true` if anything changed.
    pub fn tick(&mut self, dotnet: &Dotnet) -> bool {
        let new: Vec<String> = self.output.1.try_iter().collect();
        let mut changed = !new.is_empty();
        for line in &new {
            self.append(line);
        }
        let ended = self
            .task
            .as_mut()
            .and_then(|task| task.try_wait().ok().flatten());
        if let Some(status) = ended {
            changed = true;
            self.task = None;
            if !status.success() {
                self.ports.clear();
                self.state = State::Failed(status.code());
            } else if self.state == State::Building {
                self.append("──── dotnet run ────");
                self.state = State::Starting;
                self.started = Instant::now();
                self.spawn(dotnet, Dotnet::run);
            } else {
                self.ports.clear();
                self.state = State::Stopped;
            }
        }
        if self.state == State::Starting && self.started.elapsed() >= PATIENCE {
            self.state = State::Running;
            changed = true;
        }
        changed
    }

    pub fn set_ports(&mut self, ports: BTreeSet<u16>) {
        if !matches!(self.state, State::Starting | State::Running) {
            return;
        }
        if self.state == State::Starting && !ports.is_empty() {
            self.state = State::Running;
        }
        self.ports = ports;
    }

    /// The task to stop, which blocks and so is left to the caller; then call
    /// [`Server::stopped`]. `None` if there is nothing to wait for.
    pub fn stop(&mut self) -> Option<Task> {
        let Some(task) = self.task.take() else {
            // In line, still looking for the SDK, or a failure to put away.
            if matches!(
                self.state,
                State::Waiting | State::Building | State::Failed(_)
            ) {
                self.generation += 1;
                self.state = State::Stopped;
            }
            return None;
        };
        self.state = State::Stopping;
        Some(task)
    }

    pub fn stopped(&mut self, result: Result<(), String>) {
        self.ports.clear();
        self.state = State::Stopped;
        if let Err(error) = result {
            self.fail(error);
        }
        if std::mem::take(&mut self.restart) {
            self.start();
        }
    }

    /// Stops and starts again, unless it is stopped.
    pub fn restart(&mut self) -> Option<Task> {
        if !self.state.active() {
            return None;
        }
        match self.stop() {
            Some(task) => {
                self.restart = true;
                Some(task)
            }
            None => {
                self.start();
                None
            }
        }
    }

    /// For ending: what is running, taken for good.
    pub fn take_task(&mut self) -> Option<Task> {
        self.task.take()
    }

    fn append(&mut self, raw: &str) {
        let line = parse(raw);
        self.secure.extend(secure_ports(&line.text));
        if let Some((error, build)) = issue(&line.text)
            && !(build && self.repeated(line.text.trim()))
        {
            if error {
                self.errors += 1;
            } else {
                self.warnings += 1;
            }
        }
        while self.lines.len() >= self.max_lines.max(1) {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }

    /// Whether the build reported `message` before. Only the build's messages
    /// are remembered, or a running app would grow the set without end.
    fn repeated(&mut self, message: &str) -> bool {
        if self.state == State::Building {
            !self.diagnostics.insert(message.to_owned())
        } else {
            self.diagnostics.contains(message)
        }
    }
}

/// Whether a line reports an error or a warning, and whether the build said it.
fn issue(text: &str) -> Option<(bool, bool)> {
    let start = text.trim_start();
    if start.starts_with("fail:") || start.starts_with("crit:") {
        Some((true, false))
    } else if start.starts_with("warn:") {
        Some((false, false))
    } else if text.contains(": error ") {
        Some((true, true))
    } else if text.contains(": warning ") {
        Some((false, true))
    } else {
        None
    }
}

/// The ports of the `https://host:port` addresses in a line.
fn secure_ports(text: &str) -> impl Iterator<Item = u16> {
    text.split("https://").skip(1).filter_map(|rest| {
        let address = rest
            .split(|c: char| c == '/' || c == '"' || c == '\'' || c.is_whitespace())
            .next()
            .unwrap_or(rest);
        let port = address.rsplit_once(':')?.1;
        port.trim_end_matches(|c: char| !c.is_ascii_digit())
            .parse()
            .ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_issues_and_finds_secure_ports() {
        assert_eq!(issue("fail: x"), Some((true, false)));
        assert_eq!(issue("a.cs(1): warning CS1: y"), Some((false, true)));
        assert_eq!(issue("info: fine"), None);
        let ports: Vec<u16> = secure_ports("Now listening on: https://localhost:7001").collect();
        assert_eq!(ports, [7001]);
    }

    #[test]
    fn waits_in_line_and_stops_without_a_process() {
        let mut server = Server::new("/p/a.csproj".into(), 10);
        server.start();
        assert_eq!(server.state, State::Waiting);
        assert!(server.turn().is_some());
        assert!(server.begin());
        assert!(server.stop().is_none());
        assert_eq!(server.state, State::Stopped);
        // A late answer for the start before is ignored.
        server.version_known(&Dotnet::new("none", Vec::new()), 0, Ok(9));
        assert_eq!(server.state, State::Stopped);
        assert!(server.restart().is_none() && server.state == State::Stopped);
    }

    #[test]
    fn keeps_the_newest_lines() {
        let mut server = Server::new("/p/a.csproj".into(), 2);
        for line in ["a", "b", "c"] {
            server.append(line);
        }
        let texts: Vec<_> = server.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["b", "c"]);
    }
}
