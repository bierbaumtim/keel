//! Building, running and watching .NET projects. No UI dependencies.

mod scan;
#[cfg(windows)]
mod tcp_table;

pub use scan::{MAX_DEPTH, projects};

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

#[cfg(windows)]
use std::sync::Arc;

#[cfg(windows)]
use keel_process::Job;

/// How long a server has to shut down before it is killed.
pub const GRACE: Duration = Duration::from_secs(10);

/// Bytes of one output line that are kept.
const MAX_LINE: usize = 8 * 1024;

/// Colored output although it is piped, and no build log that redraws itself.
const ENV: [(&str, &str); 3] = [
    ("DOTNET_SYSTEM_CONSOLE_ALLOW_ANSI_COLOR_REDIRECTION", "1"),
    (
        "Logging__Console__FormatterOptions__ColorBehavior",
        "Enabled",
    ),
    ("MSBUILDTERMINALLOGGER", "off"),
];

/// The `dotnet` CLI and the environment it is run in.
#[derive(Debug, Clone)]
pub struct Dotnet {
    program: PathBuf,
    env: Vec<(OsString, OsString)>,
    grace: Duration,
}

impl Dotnet {
    pub fn new(program: impl Into<PathBuf>, env: Vec<(OsString, OsString)>) -> Self {
        Self {
            program: program.into(),
            env,
            grace: GRACE,
        }
    }

    /// How long the tasks started from now on have to stop.
    pub fn with_grace(self, grace: Duration) -> Self {
        Self { grace, ..self }
    }

    /// The major version of the SDK used for `project`, which `global.json`
    /// may pin. Blocks while `dotnet` answers.
    pub fn version(&self, project: &Path) -> io::Result<u32> {
        let mut command = Command::new(&self.program);
        command
            .arg("--version")
            .envs(self.env.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::null());
        if let Some(dir) = project.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            command.current_dir(dir);
        }
        #[cfg(windows)]
        keel_process::isolate(&mut command);
        let out = command.output()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let major = text
            .trim()
            .split('.')
            .next()
            .and_then(|part| part.parse().ok());
        match major {
            Some(major) if out.status.success() => Ok(major),
            _ => Err(io::Error::other(
                String::from_utf8_lossy(&out.stderr).trim().to_owned(),
            )),
        }
    }

    /// `output` gets the lines of stdout and stderr as they come.
    pub fn build(&self, project: &Path, output: Sender<String>) -> io::Result<Task> {
        self.start(&["build".as_ref(), project.as_ref()], project, output)
    }

    /// Runs what [`Dotnet::build`] built; `dotnet` applies the launch profile.
    pub fn run(&self, project: &Path, output: Sender<String>) -> io::Result<Task> {
        let args = [
            "run".as_ref(),
            "--project".as_ref(),
            project.as_ref(),
            "--no-build".as_ref(),
        ];
        let task = self.start(&args, project, output)?;
        // Not the build: closing its job would kill the build servers it leaves.
        #[cfg(windows)]
        let task = task.in_job()?;
        Ok(task)
    }

    fn start(
        &self,
        args: &[&std::ffi::OsStr],
        project: &Path,
        output: Sender<String>,
    ) -> io::Result<Task> {
        let mut command = Command::new(&self.program);
        command
            .args(args)
            .envs(self.env.iter().map(|(name, value)| (name, value)))
            .envs(ENV)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // For `global.json`, which is looked for from the working directory up.
        if let Some(dir) = project.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            command.current_dir(dir);
        }
        keel_process::isolate(&mut command);
        let mut child = command.spawn()?;
        if let Some(pipe) = child.stdout.take() {
            stream(pipe, output.clone());
        }
        if let Some(pipe) = child.stderr.take() {
            stream(pipe, output);
        }
        Ok(Task {
            child,
            grace: self.grace,
            #[cfg(windows)]
            job: None,
        })
    }
}

/// A running `dotnet` process with everything it has started. Dropping it
/// kills what [`Task::stop`] has not stopped.
#[derive(Debug)]
pub struct Task {
    child: Child,
    grace: Duration,
    #[cfg(windows)]
    job: Option<Arc<Job>>,
}

/// The processes of a task, to ask about from any thread.
#[derive(Debug, Clone)]
pub struct Group {
    id: u32,
    #[cfg(windows)]
    job: Option<Arc<Job>>,
}

impl Group {
    /// The ID of the task's first process.
    pub fn id(&self) -> u32 {
        self.id
    }
}

impl Task {
    /// For [`listening_ports`].
    pub fn group(&self) -> Group {
        Group {
            id: self.child.id(),
            #[cfg(windows)]
            job: self.job.clone(),
        }
    }

    #[cfg(windows)]
    fn in_job(mut self) -> io::Result<Self> {
        // Dropping `self` on failure stops the process again.
        self.job = Some(Arc::new(Job::new(&self.child)?));
        Ok(self)
    }

    /// `Some` once the process has ended. Its output may stay open longer, as
    /// build servers inherit the pipes, so do not wait for the end of that.
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }

    /// Blocks until everything is gone, so keep it off the UI thread.
    pub fn stop(mut self) -> io::Result<()> {
        self.end(self.grace)
    }

    /// Leaves an ended process alone: its ID may be someone else's by now, and
    /// the build servers it left behind are meant to stay.
    fn end(&mut self, grace: Duration) -> io::Result<()> {
        // A job names its processes safely, also after the first one has ended.
        // There is no gentle way to stop them without a console.
        #[cfg(windows)]
        if let Some(job) = &self.job {
            job.terminate()?;
            self.child.wait()?;
            return Ok(());
        }
        match self.child.try_wait()? {
            Some(_) => Ok(()),
            None => keel_process::stop(&mut self.child, grace),
        }
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        let _ = self.end(Duration::ZERO);
    }
}

fn stream(pipe: impl Read + Send + 'static, output: Sender<String>) {
    thread::spawn(move || {
        let mut pipe = BufReader::new(pipe);
        let mut line = Vec::new();
        while let Ok(chunk @ [_, ..]) = pipe.fill_buf() {
            let part = chunk.split(|&byte| byte == b'\n').next().unwrap_or(chunk);
            let ended = part.len() < chunk.len();
            let room = MAX_LINE.saturating_sub(line.len());
            line.extend(part.iter().take(room));
            let used = part.len() + usize::from(ended);
            pipe.consume(used);
            if ended && !send(&mut line, &output) {
                return;
            }
        }
        if !line.is_empty() {
            send(&mut line, &output);
        }
    });
}

/// `false` once nobody listens. The pipe is closed then.
fn send(line: &mut Vec<u8>, output: &Sender<String>) -> bool {
    let text = String::from_utf8_lossy(line)
        .trim_end_matches('\r')
        .to_owned();
    line.clear();
    output.send(text).is_ok()
}

/// The TCP ports each of these tasks listens on, asked of the system once for
/// all of them and keyed by [`Group::id`]. A task without one is missing.
#[cfg(unix)]
pub fn listening_ports(tasks: &[Group]) -> io::Result<HashMap<u32, BTreeSet<u16>>> {
    if tasks.is_empty() {
        return Ok(HashMap::new());
    }
    let groups: Vec<String> = tasks.iter().map(|task| task.id.to_string()).collect();
    // The exit code is 1 when nothing is found, so only the output counts.
    let out = Command::new("/usr/sbin/lsof")
        .args(["-nP", "-a", "-iTCP", "-sTCP:LISTEN", "-Fgn", "-g"])
        .arg(groups.join(","))
        .stdin(Stdio::null())
        .output()?;
    Ok(parse_lsof(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(windows)]
pub fn listening_ports(tasks: &[Group]) -> io::Result<HashMap<u32, BTreeSet<u16>>> {
    let mut ports: HashMap<u32, BTreeSet<u16>> = HashMap::new();
    let listeners = tcp_table::listeners()?;
    for task in tasks {
        let Some(job) = &task.job else { continue };
        let pids = job.pids()?;
        for &(pid, port) in &listeners {
            if pids.contains(&pid) {
                ports.entry(task.id).or_default().insert(port);
            }
        }
    }
    Ok(ports)
}

/// Field output: `g<group>` opens a process, `n<address>:<port>` is a socket.
#[cfg(unix)]
fn parse_lsof(output: &str) -> HashMap<u32, BTreeSet<u16>> {
    let mut ports: HashMap<u32, BTreeSet<u16>> = HashMap::new();
    let mut group = None;
    for line in output.lines() {
        if let Some(id) = line.strip_prefix('g') {
            group = id.parse().ok();
        } else if let (Some(group), Some(name)) = (group, line.strip_prefix('n'))
            && let Some(Ok(port)) = name.rsplit(':').next().map(str::parse)
        {
            ports.entry(group).or_default().insert(port);
        }
    }
    ports
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn reads_ports_per_group() {
        let output = "p10\ng7\nf3\nn*:5000\nf4\nn[::1]:5001\np11\ng7\nf3\nn127.0.0.1:5000\np12\ng9\nf3\nn*:80\n";
        let ports = parse_lsof(output);
        assert_eq!(ports[&7], [5000, 5001].into());
        assert_eq!(ports[&9], [80].into());
    }

    #[test]
    fn caps_long_lines_and_keeps_the_next() {
        let (output, lines) = std::sync::mpsc::channel();
        let text = format!("{}\r\nnext", "x".repeat(3 * MAX_LINE));
        stream(io::Cursor::new(text.into_bytes()), output);
        let lines: Vec<String> = lines.iter().collect();
        assert_eq!(lines, ["x".repeat(MAX_LINE), "next".into()]);
    }
}
