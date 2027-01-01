//! A running plugin and its stored data. No UI here.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use keel_plugin_protocol::{FromPlugin, MAX_LINE, ToPlugin};
use serde_json::Value;

use crate::worker;

/// How long a plugin has to leave before it is killed.
const GRACE: Duration = Duration::from_secs(2);

/// How long a plugin that keeps things running has to stop them once its input
/// is closed. A server may take 10 seconds to shut down, and there are several.
const BUSY_GRACE: Duration = Duration::from_secs(30);

/// Messages waiting to be written to a plugin. A plugin that reads slower than
/// this has stopped.
const QUEUE: usize = 1024;

/// Lines of stderr kept to explain why a plugin ended.
const COMPLAINTS: usize = 20;

/// Lines in a row that may be unreadable before the plugin is given up.
const UNREADABLE: usize = 1000;

/// Bytes of lines read and not yet handled. A plugin that says more waits.
const QUEUED: usize = 32 * 1024 * 1024;

/// How long messages are handled before others get their turn.
pub const SLICE: Duration = Duration::from_millis(8);

#[derive(Debug)]
#[allow(
    clippy::large_enum_variant,
    reason = "few at a time, and moved at once"
)]
pub enum Output {
    Message(FromPlugin, Permit),
    /// The first of a run of lines that are no message.
    Unreadable,
    /// So many of them that it is not listened to any more.
    Broken,
    /// It ended; with what it wrote to stderr last.
    Exited(String),
}

pub struct Process {
    child: Option<Child>,
    /// Closed to ask the plugin to end.
    input: Option<SyncSender<ToPlugin>>,
    busy: bool,
    /// The queue to it ran full.
    stuck: Arc<AtomicBool>,
}

impl Process {
    /// Starts the program. Nothing here blocks on it: what is sent is written,
    /// and what it says is read, by threads.
    pub fn start(
        mut command: Command,
        env: &[(OsString, OsString)],
    ) -> io::Result<(Self, async_channel::Receiver<Output>)> {
        command.stdin(Stdio::piped());
        command.stdout(Stdio::piped());
        command.stderr(Stdio::piped());
        command.envs(env.iter().map(|(key, value)| (key, value)));
        keel_process::isolate(&mut command);
        let mut child = command.spawn()?;
        let (mut stdin, stdout, stderr) =
            match (child.stdin.take(), child.stdout.take(), child.stderr.take()) {
                (Some(i), Some(o), Some(e)) => (i, o, e),
                _ => return Err(io::Error::other("no pipes")),
            };

        let (input, messages) = mpsc::sync_channel::<ToPlugin>(QUEUE);
        thread::spawn(move || {
            for message in messages {
                let Ok(mut line) = serde_json::to_vec(&message) else {
                    continue;
                };
                line.push(b'\n');
                if stdin.write_all(&line).and_then(|()| stdin.flush()).is_err() {
                    break;
                }
            }
        });

        let complaints = Arc::new(Mutex::new(VecDeque::new()));
        let kept = complaints.clone();
        let errors = thread::spawn(move || {
            let mut reader = BufReader::new(stderr);
            let mut line = Vec::new();
            // Bounded, so that a plugin cannot fill the memory with one line.
            while matches!(reader.by_ref().take(4096).read_until(b'\n', &mut line), Ok(n) if n > 0)
            {
                let mut kept = kept.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                kept.push_back(String::from_utf8_lossy(&line).trim_end().to_owned());
                if kept.len() > COMPLAINTS {
                    kept.pop_front();
                }
                line.clear();
            }
        });

        // Bounded: a plugin that floods waits for the UI.
        let (sender, receiver) = async_channel::bounded(64);
        thread::spawn(move || {
            let budget = Budget::new(QUEUED);
            let room = |bytes| budget.take(bytes, || sender.is_closed());
            let going = read_outputs(BufReader::new(stdout), room, |output| {
                sender.send_blocking(output).is_ok()
            });
            if !going {
                return;
            }
            let _ = errors.join();
            let complaints = complaints
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let text = Vec::from_iter(complaints.iter().cloned()).join("\n");
            let _ = sender.send_blocking(Output::Exited(text));
        });

        let child = Some(child);
        let stuck = Arc::default();
        Ok((
            Self {
                child,
                input: Some(input),
                busy: false,
                stuck,
            },
            receiver,
        ))
    }

    /// One without a program, for tests to read what would be sent to it.
    #[cfg(test)]
    pub fn to_channel() -> (Self, mpsc::Receiver<ToPlugin>) {
        let (input, sent) = mpsc::sync_channel(QUEUE);
        let process = Self {
            child: None,
            input: Some(input),
            busy: false,
            stuck: Arc::default(),
        };
        (process, sent)
    }

    /// Never waits. If the plugin does not read what is sent, [`Self::is_stuck`]
    /// says so, and the message is lost with it.
    pub fn send(&self, message: ToPlugin) {
        // A plugin that is gone says so through its output.
        let Some(input) = &self.input else { return };
        if let Err(TrySendError::Full(_)) = input.try_send(message) {
            self.stuck.store(true, Ordering::Relaxed);
        }
    }

    pub fn is_stuck(&self) -> bool {
        self.stuck.load(Ordering::Relaxed)
    }

    /// Whether it keeps things running that it must be given time to stop.
    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }

    /// Stops it and waits, for quitting.
    pub fn stop_now(&mut self) {
        if let Some(child) = self.child.take() {
            end(child, self.input.take(), self.busy);
        }
    }
}

/// How many bytes of messages may wait.
pub struct Budget {
    limit: usize,
    used: Mutex<usize>,
    freed: Condvar,
}

impl Budget {
    fn new(limit: usize) -> Arc<Self> {
        Arc::new(Self {
            limit,
            used: Mutex::new(0),
            freed: Condvar::new(),
        })
    }

    /// Waits for room; `None` once `gone` says nobody will make any.
    fn take(self: &Arc<Self>, bytes: usize, gone: impl Fn() -> bool) -> Option<Permit> {
        // More than all of it would never fit.
        let bytes = bytes.min(self.limit);
        let mut used = self.used.lock().unwrap_or_else(PoisonError::into_inner);
        while *used + bytes > self.limit {
            if gone() {
                return None;
            }
            used = self
                .freed
                .wait_timeout(used, Duration::from_millis(100))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        *used += bytes;
        Some(Permit(Some((self.clone(), bytes))))
    }
}

/// Room in a [`Budget`], given back when dropped.
#[derive(Default)]
pub struct Permit(Option<(Arc<Budget>, usize)>);

impl std::fmt::Debug for Permit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Permit")
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        if let Some((budget, bytes)) = self.0.take() {
            *budget.used.lock().unwrap_or_else(PoisonError::into_inner) -= bytes;
            budget.freed.notify_all();
        }
    }
}

/// Handles outputs until `handle` says stop. Outputs that are waiting are taken
/// without yielding, so after `slice` of them it pauses for the window to draw.
pub async fn drain<P: Future<Output = ()>>(
    outputs: async_channel::Receiver<Output>,
    slice: Duration,
    mut handle: impl FnMut(Output) -> bool,
    pause: impl Fn() -> P,
) {
    let mut since = Instant::now();
    loop {
        let output = match outputs.try_recv() {
            Ok(output) => output,
            Err(_) => {
                let Ok(output) = outputs.recv().await else {
                    break;
                };
                // Waiting let the window draw, so it is not time to pause for.
                since = Instant::now();
                output
            }
        };
        if !handle(output) {
            break;
        }
        if since.elapsed() >= slice {
            pause().await;
            since = Instant::now();
        }
    }
}

#[derive(Debug, PartialEq)]
enum Line {
    Complete,
    /// Longer than allowed, and read away.
    TooLong,
    End,
}

/// Reads up to the next newline into `line`. A longer line is read away, so that
/// its rest is not taken for a message of its own.
fn next_line(reader: &mut impl BufRead, line: &mut Vec<u8>, limit: usize) -> io::Result<Line> {
    line.clear();
    let mut found = Line::End;
    loop {
        let buffer = match reader.fill_buf() {
            Ok(buffer) => buffer,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let newline = buffer.iter().position(|byte| *byte == b'\n');
        let used = newline.map_or(buffer.len(), |at| at + 1);
        if used == 0 {
            return Ok(found);
        }
        if found != Line::TooLong && line.len() + used <= limit {
            line.extend_from_slice(buffer.get(..used).unwrap_or(buffer));
            found = Line::Complete;
        } else {
            line.clear();
            found = Line::TooLong;
        }
        reader.consume(used);
        if newline.is_some() {
            return Ok(found);
        }
    }
}

/// Hands what the plugin says to `emit` until its output ends. `false` if there
/// is nothing left to do: nobody listens, or it was given up.
fn read_outputs(
    mut reader: impl BufRead,
    room: impl Fn(usize) -> Option<Permit>,
    mut emit: impl FnMut(Output) -> bool,
) -> bool {
    let mut line = Vec::new();
    let mut unreadable = 0;
    loop {
        let message = match next_line(&mut reader, &mut line, MAX_LINE) {
            Ok(Line::Complete) => serde_json::from_slice(&line).ok(),
            Ok(Line::TooLong) => None,
            Ok(Line::End) | Err(_) => return true,
        };
        let output = match message {
            Some(message) => {
                unreadable = 0;
                let Some(permit) = room(line.len()) else {
                    return false;
                };
                Output::Message(message, permit)
            }
            None => {
                unreadable += 1;
                match unreadable {
                    1 => Output::Unreadable,
                    UNREADABLE => Output::Broken,
                    _ => continue,
                }
            }
        };
        let broken = matches!(output, Output::Broken);
        if !emit(output) || broken {
            return false;
        }
    }
}

/// Closing its input asks it to end by itself, which a plugin with servers
/// needs: a signal would leave them behind, as they are not in its process group.
fn end(mut child: Child, input: Option<SyncSender<ToPlugin>>, busy: bool) {
    drop(input);
    let limit = if busy { BUSY_GRACE } else { Duration::ZERO };
    let deadline = Instant::now() + limit;
    while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    let _ = keel_process::stop(&mut child, GRACE);
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Some(child) = self.child.take() {
            let (input, busy) = (self.input.take(), self.busy);
            worker::spawn(move || end(child, input, busy));
        }
    }
}

/// An id is part of a file name, so only these are taken.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// The id for a plugin added now: its file name, apart from those in use.
pub fn new_id(program: &Path, taken: impl Fn(&str) -> bool) -> String {
    let stem = program.file_stem().unwrap_or_default().to_string_lossy();
    let mut base: String = stem
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(48)
        .collect();
    if !base.chars().any(|c| c.is_ascii_alphanumeric()) {
        base = "plugin".into();
    }
    let mut id = base.clone();
    let mut number = 2;
    while taken(&id) {
        id = format!("{base}-{number}");
        number += 1;
    }
    id
}

/// Builds the Rust project in `dir` and returns its one program. This runs the
/// project's build code, so it is only called after the user asked for it.
///
/// With a `name`, the package of that name is built, wherever below `dir` its
/// `Cargo.toml` is; without one, the project at `dir`. A `Cargo.lock` that comes
/// with the project is kept to; without one the newest versions are taken.
pub fn build(
    dir: &Path,
    name: Option<&str>,
    env: &[(OsString, OsString)],
) -> Result<PathBuf, String> {
    let mut command = Command::new("cargo");
    // The environment of the login shell: an app started from the desktop has no cargo on its path.
    command.envs(env.iter().map(|(key, value)| (key, value)));
    command.args([
        "build",
        "--release",
        "--message-format=json-render-diagnostics",
    ]);
    let mut package = dir.to_owned();
    if let Some(name) = name {
        let manifest = find_package(dir, name, 0)?;
        command.arg("--manifest-path").arg(&manifest);
        package = manifest;
    }
    // It is next to the workspace, which may be above the package.
    if package
        .ancestors()
        .take_while(|folder| folder.starts_with(dir))
        .any(|folder| folder.join("Cargo.lock").is_file())
    {
        command.arg("--locked");
    }
    let output = command
        .current_dir(dir)
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| format!("cargo: {error}"))?;
    if !output.status.success() {
        let text = String::from_utf8_lossy(&output.stderr);
        let tail: Vec<_> = text.lines().rev().take(COMPLAINTS).collect();
        return Err(tail.into_iter().rev().collect::<Vec<_>>().join("\n"));
    }
    let mut programs = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let is_bin = message
            .pointer("/target/kind")
            .and_then(Value::as_array)
            .is_some_and(|kinds| kinds.iter().any(|kind| kind == "bin"));
        if let Some(path) = message
            .get("executable")
            .and_then(Value::as_str)
            .filter(|_| is_bin)
        {
            programs.push(PathBuf::from(path));
        }
    }
    match programs.as_slice() {
        [program] => Ok(program.clone()),
        [] => Err("the project builds no program".into()),
        _ => Err("the project builds more than one program".into()),
    }
}

/// The `Cargo.toml` below `dir` whose `[package] name` is `name`.
fn find_package(dir: &Path, name: &str, depth: usize) -> Result<PathBuf, String> {
    // shortcut: gives up below 8 levels, when a repository nests deeper than that.
    if depth > 8 {
        return Err(format!("no package {name} found"));
    }
    let manifest = dir.join("Cargo.toml");
    let named = fs::read_to_string(&manifest)
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok())
        .is_some_and(|table| {
            table
                .get("package")
                .and_then(|p| p.get("name"))
                .and_then(|n| n.as_str())
                == Some(name)
        });
    if named {
        return Ok(manifest);
    }
    let entries = fs::read_dir(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    for entry in entries.flatten() {
        let skipped =
            entry.file_name().to_string_lossy().starts_with('.') || entry.file_name() == "target";
        // `is_dir` of the entry does not follow links: a link cannot lead out of the clone.
        if !skipped
            && entry.file_type().is_ok_and(|kind| kind.is_dir())
            && let Ok(found) = find_package(&entry.path(), name, depth + 1)
        {
            return Ok(found);
        }
    }
    Err(format!("no package {name} found"))
}

fn data_file(config: &Path, id: &str) -> Result<PathBuf, String> {
    if !valid_id(id) {
        return Err(format!("invalid plugin id: {id}"));
    }
    Ok(config.with_file_name("plugins").join(format!("{id}.json")))
}

/// What the plugin saved; `Null` if it never did. A file that cannot be read is
/// put aside, so that the next save does not remove it.
pub fn load_data(config: &Path, id: &str) -> Result<Value, String> {
    let path = data_file(config, id)?;
    let error = match fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(data) => return Ok(data),
            Err(error) => error.to_string(),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Value::Null),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let aside = path.with_extension("json.broken");
    let kept = match fs::rename(&path, &aside) {
        Ok(()) => aside,
        Err(_) => path,
    };
    Err(format!("{}: {error}", kept.display()))
}

pub fn save_data(config: &Path, id: &str, data: &Value) -> Result<(), String> {
    let path = data_file(config, id)?;
    let text = serde_json::to_string_pretty(data).map_err(|error| error.to_string())?;
    crate::config::write(&path, &text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::future::Future as _;

    /// A plugin that never reads is noticed, and nothing waits for it.
    #[cfg(unix)]
    #[test]
    fn notices_a_plugin_that_does_not_read() {
        let mut command = Command::new("sleep");
        command.arg("30");
        let (mut process, _outputs) = Process::start(command, &[]).unwrap();
        let big = "x".repeat(200_000);
        for _ in 0..(QUEUE + 8) {
            process.send(ToPlugin::Command {
                command: big.clone(),
            });
        }
        assert!(process.is_stuck());
        process.stop_now();
    }

    #[test]
    fn reads_away_a_line_that_is_too_long() {
        let mut reader = io::Cursor::new(b"123456789\nok\nhalf".to_vec());
        let mut line = Vec::new();
        let mut next = |line: &mut Vec<u8>| next_line(&mut reader, line, 4).unwrap();
        assert_eq!(next(&mut line), Line::TooLong);
        assert_eq!(next(&mut line), Line::Complete);
        assert_eq!(line, b"ok\n");
        assert_eq!(next(&mut line), Line::Complete);
        assert_eq!(line, b"half");
        assert_eq!(next(&mut line), Line::End);
    }

    #[test]
    fn says_once_that_lines_are_unreadable_and_gives_up() {
        let mut input = b"a\n\xff\nb\nc\nd\n{\"type\":\"close_dialog\",\"id\":\"a\"}\n".to_vec();
        input.extend(b"x\n".repeat(UNREADABLE + 1));
        input.extend(b"{\"type\":\"close_dialog\",\"id\":\"a\"}\n");
        let mut outputs = Vec::new();
        let room = |_| Some(Permit::default());
        let going = read_outputs(io::Cursor::new(input), room, |output| {
            outputs.push(output);
            true
        });
        assert!(!going);
        assert!(
            matches!(
                outputs.as_slice(),
                [
                    Output::Unreadable,
                    Output::Message(FromPlugin::CloseDialog { .. }, _),
                    Output::Unreadable,
                    Output::Broken,
                ]
            ),
            "{outputs:?}"
        );
    }

    #[test]
    fn waits_for_room_and_ends_when_nobody_is_left() {
        let budget = Budget::new(10);
        let first = budget.take(8, || false).unwrap();
        let waiting = thread::spawn({
            let budget = budget.clone();
            move || budget.take(8, || false).is_some()
        });
        thread::sleep(Duration::from_millis(50));
        assert!(!waiting.is_finished());
        drop(first);
        assert!(waiting.join().unwrap());
        let _held = budget.take(10, || false).unwrap();
        assert!(budget.take(1, || true).is_none());
        // One line over the whole budget must not wait for ever.
        assert!(Budget::new(1).take(2, || false).is_some());
    }

    #[test]
    fn pauses_while_messages_keep_waiting() {
        let (sender, outputs) = async_channel::unbounded();
        for _ in 0..100 {
            sender.try_send(Output::Unreadable).unwrap();
        }
        sender.close();
        let pauses = std::cell::Cell::new(0);
        let handle = |_| {
            thread::sleep(Duration::from_millis(1));
            true
        };
        let pause = || {
            pauses.set(pauses.get() + 1);
            std::future::ready(())
        };
        let drained = std::pin::pin!(drain(outputs, SLICE, handle, pause))
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()));
        assert!(drained.is_ready());
        assert!(pauses.get() >= 10, "{}", pauses.get());
    }

    #[test]
    fn does_not_pause_after_waiting_for_a_message() {
        let (sender, outputs) = async_channel::unbounded();
        let pauses = std::cell::Cell::new(0);
        let pause = || {
            pauses.set(pauses.get() + 1);
            std::future::ready(())
        };
        let mut drained = std::pin::pin!(drain(outputs, SLICE, |_| true, pause));
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(drained.as_mut().poll(&mut cx).is_pending());
        thread::sleep(SLICE * 2);
        sender.try_send(Output::Unreadable).unwrap();
        sender.close();
        assert!(drained.as_mut().poll(&mut cx).is_ready());
        assert_eq!(pauses.get(), 0);
    }

    #[test]
    fn builds_the_one_program_of_a_project() {
        let dir = std::env::temp_dir().join(format!("keel plugin build {}", std::process::id()));
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"p\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n",
        )
        .unwrap();
        fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
        // Without a lock file; cargo then writes one.
        assert!(build(&dir, None, &[]).unwrap().is_file());
        assert!(build(&dir, Some("p"), &[]).unwrap().is_file());
        // One that does not fit is refused, not changed.
        let lock = dir.join("Cargo.lock");
        let text = fs::read_to_string(&lock).unwrap();
        fs::write(&lock, text.replace("0.1.0", "0.0.9")).unwrap();
        for name in [None, Some("p")] {
            assert!(build(&dir, name, &[]).is_err_and(|e| e.contains("lock")));
        }
        fs::write(&lock, text).unwrap();
        fs::create_dir(dir.join("src/bin")).unwrap();
        fs::write(dir.join("src/bin/two.rs"), "fn main() {}").unwrap();
        assert!(build(&dir, None, &[]).is_err_and(|e| e.contains("more than one")));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn finds_a_package_by_its_name() {
        let dir = std::env::temp_dir().join(format!("keel plugin find {}", std::process::id()));
        for (sub, name) in [("a", "one"), ("b/c", "two")] {
            fs::create_dir_all(dir.join(sub)).unwrap();
            fs::write(
                dir.join(sub).join("Cargo.toml"),
                format!("[package]\nname = \"{name}\"\n"),
            )
            .unwrap();
        }
        assert_eq!(
            find_package(&dir, "two", 0).unwrap(),
            dir.join("b/c/Cargo.toml")
        );
        assert!(find_package(&dir, "three", 0).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn keeps_the_data_of_each_plugin_apart() {
        let dir = std::env::temp_dir().join(format!("keel plugin data {}", std::process::id()));
        let config = dir.join("config.toml");
        assert_eq!(load_data(&config, "a").unwrap(), Value::Null);
        save_data(&config, "a", &json!({"n": 1})).unwrap();
        save_data(&config, "b", &json!(2)).unwrap();
        assert_eq!(load_data(&config, "a").unwrap(), json!({"n": 1}));
        assert_eq!(load_data(&config, "b").unwrap(), json!(2));
        for id in ["", "..", "a/b", "A", "a.b"] {
            assert!(save_data(&config, id, &json!(1)).is_err(), "{id}");
        }
        fs::write(dir.join("plugins/a.json"), "{half").unwrap();
        assert!(load_data(&config, "a").is_err());
        assert!(dir.join("plugins/a.json.broken").exists());
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(new_id(Path::new("/x/My Tool.exe"), |_| false), "my-tool");
        assert_eq!(new_id(Path::new("/x/t"), |id| id == "t"), "t-2");
        assert_eq!(new_id(Path::new("/x/..."), |_| false), "plugin");
    }
}
