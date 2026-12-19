use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::askpass::{Asker, Server};
use crate::process;

pub const MIN_VERSION: (u32, u32) = (2, 38);

/// Prefix the askpass helper puts before the prompt it refused.
pub const PROMPT_MARKER: &str = "keel-askpass: ";

const HOST_TIMEOUT: Duration = Duration::from_secs(30);
const LOCAL_TIMEOUT: Duration = Duration::from_secs(30);
const NETWORK_TIMEOUT: Duration = Duration::from_secs(300);
/// For clones and submodules, which may rightly take hours; they can be
/// cancelled.
const LONG_TIMEOUT: Duration = Duration::from_secs(6 * 3600);

#[derive(Debug)]
pub struct GitOutput {
    pub success: bool,
    pub stdout: Vec<u8>,
    /// Credentials in URLs are already removed.
    pub stderr: String,
}

impl GitOutput {
    /// Both streams as one text, for showing it.
    pub(crate) fn text(&self) -> String {
        let stdout = redact(&String::from_utf8_lossy(&self.stdout));
        format!("{}{stdout}", self.stderr).trim().to_owned()
    }
}

#[derive(Debug)]
pub enum GitError {
    Start(io::Error),
    Timeout,
    Cancelled,
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Start(error) => write!(f, "could not run git: {error}"),
            Self::Timeout => f.write_str("git did not finish in time"),
            Self::Cancelled => f.write_str("cancelled"),
        }
    }
}

impl std::error::Error for GitError {}

/// What git or ssh asked for and did not get.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prompt {
    Passphrase,
    HostKey,
    Password,
}

impl Prompt {
    /// Classifies ssh's or git's prompt; neither translates them. Only the start
    /// counts for a passphrase, because URLs put user names into git's prompts.
    pub(crate) fn of(prompt: &str) -> Self {
        let lower = prompt.to_lowercase();
        if lower.starts_with("enter passphrase") {
            Self::Passphrase
        } else if lower.contains("yes/no") {
            Self::HostKey
        } else {
            Self::Password
        }
    }

    pub fn refused_in(stderr: &str) -> Option<Self> {
        let (_, prompt) = stderr
            .lines()
            .find_map(|line| line.split_once(PROMPT_MARKER))?;
        Some(Self::of(prompt))
    }
}

#[derive(Clone, Default)]
pub struct Git {
    env: Vec<(OsString, OsString)>,
    askpass: Option<PathBuf>,
    cancel: Option<Arc<AtomicBool>>,
    batch: bool,
    asker: Option<Asker>,
    /// Shared by all clones: one writing action per repository at a time.
    locks: Arc<Locks>,
}

#[derive(Default)]
struct Locks {
    held: Mutex<HashMap<PathBuf, ()>>,
    released: Condvar,
}

/// Holds a repository (with all its worktrees) until dropped.
pub(crate) struct Lock {
    locks: Arc<Locks>,
    family: PathBuf,
}

impl Drop for Lock {
    fn drop(&mut self) {
        self.locks.held.lock().unwrap().remove(&self.family);
        self.locks.released.notify_all();
    }
}

impl Git {
    /// `env` is laid over the process environment. `askpass` is a program that
    /// refuses every prompt; it is only used where the user has none of their own.
    pub fn new(env: Vec<(OsString, OsString)>, askpass: Option<PathBuf>) -> Self {
        Self {
            env,
            askpass,
            ..Self::default()
        }
    }

    /// A runner whose processes stop as soon as `cancel` is set.
    pub fn cancellable(&self, cancel: Arc<AtomicBool>) -> Self {
        Self {
            cancel: Some(cancel),
            ..self.clone()
        }
    }

    pub(crate) fn can_cancel(&self) -> bool {
        self.cancel.is_some()
    }

    /// A runner that asks for SSH key passphrases instead of refusing them.
    pub fn with_asker(&self, asker: Asker) -> Self {
        Self {
            asker: Some(asker),
            ..self.clone()
        }
    }

    /// The same runner without a cancel flag, for cleaning up after a cancel.
    pub(crate) fn uncancellable(&self) -> Self {
        Self {
            cancel: None,
            ..self.clone()
        }
    }

    /// A runner for actions on many repositories: the credential manager must not
    /// open one window per repository.
    pub fn batch(&self) -> Self {
        Self {
            batch: true,
            ..self.clone()
        }
    }

    pub fn version(&self) -> Result<Option<(u32, u32)>, GitError> {
        let output = self.exec(self.command(None, &["--version"]), LOCAL_TIMEOUT)?;
        Ok(parse_version(&String::from_utf8_lossy(&output.stdout)))
    }

    /// Waits until no other writing action runs on the repository.
    pub(crate) fn lock(&self, repo: &Path) -> Lock {
        // Worktrees share the common directory and therefore its lock files.
        let family = self
            .local(
                repo,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )
            .ok()
            .filter(|output| output.success)
            .map(|output| PathBuf::from(String::from_utf8_lossy(&output.stdout).trim()))
            .unwrap_or_else(|| repo.to_owned());
        let mut held = self.locks.held.lock().unwrap();
        while held.contains_key(&family) {
            held = self.locks.released.wait(held).unwrap();
        }
        held.insert(family.clone(), ());
        Lock {
            locks: self.locks.clone(),
            family,
        }
    }

    pub(crate) fn local_with(
        &self,
        repo: &Path,
        args: &[impl AsRef<OsStr>],
        input: Option<Vec<u8>>,
    ) -> Result<GitOutput, GitError> {
        let command = self.command(Some(repo), args);
        self.exec_asking(command, input, LOCAL_TIMEOUT, None)
    }

    /// A command on disk that may still take as long as one on the network.
    pub(crate) fn local_env(
        &self,
        repo: &Path,
        args: &[impl AsRef<OsStr>],
        input: Option<Vec<u8>>,
        env: &[(String, String)],
    ) -> Result<GitOutput, GitError> {
        let mut command = self.command(Some(repo), args);
        command.envs(env.iter().map(|(name, value)| (name, value)));
        self.exec_asking(command, input, LOCAL_TIMEOUT, None)
    }

    /// How many `GIT_CONFIG_KEY_n` the environment already has.
    pub(crate) fn config_count(&self) -> usize {
        let name = OsStr::new("GIT_CONFIG_COUNT");
        self.env
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
            .or_else(|| std::env::var_os(name))
            .and_then(|value| value.to_str()?.parse().ok())
            .unwrap_or(0)
    }

    pub(crate) fn local_filtering(
        &self,
        repo: &Path,
        args: &[impl AsRef<OsStr>],
        input: Option<Vec<u8>>,
    ) -> Result<GitOutput, GitError> {
        let command = self.command(Some(repo), args);
        self.exec_asking(command, input, NETWORK_TIMEOUT, None)
    }

    /// Like [`Git::remote`], for what downloads whole repositories.
    pub(crate) fn remote_long(&self, repo: &Path, args: &[&str]) -> Result<GitOutput, GitError> {
        let mut command = self.command(Some(repo), args);
        let server = self.set_askpass(&mut command, repo)?;
        self.exec_asking(command, None, LONG_TIMEOUT, server.as_ref())
    }

    /// Like [`Git::remote`], with more environment variables.
    pub(crate) fn remote_env(
        &self,
        repo: &Path,
        args: &[&str],
        env: &[(&str, &OsStr)],
    ) -> Result<GitOutput, GitError> {
        let mut command = self.command(Some(repo), args);
        command.envs(env.iter().copied());
        let server = self.set_askpass(&mut command, repo)?;
        self.exec_asking(command, None, NETWORK_TIMEOUT, server.as_ref())
    }

    /// Like [`Git::remote`], with `input` on stdin.
    pub(crate) fn remote_with(
        &self,
        repo: &Path,
        args: &[&str],
        input: Option<Vec<u8>>,
    ) -> Result<GitOutput, GitError> {
        let mut command = self.command(Some(repo), args);
        let server = self.set_askpass(&mut command, repo)?;
        self.exec_asking(command, input, NETWORK_TIMEOUT, server.as_ref())
    }

    /// The CLI of a hosting service, with whatever login it already has. Runs
    /// outside the repository, which therefore cannot configure it.
    pub(crate) fn host_cli(&self, program: &str, args: &[&str]) -> Result<GitOutput, GitError> {
        let mut command = Command::new(program);
        command.envs(self.env.iter().map(|(name, value)| (name, value)));
        command
            .current_dir(std::env::temp_dir())
            .env("GH_PROMPT_DISABLED", "1")
            .env("NO_COLOR", "1")
            .args(args);
        self.exec(command, HOST_TIMEOUT)
    }

    /// A command that only touches the repository on disk.
    pub(crate) fn local(&self, repo: &Path, args: &[&str]) -> Result<GitOutput, GitError> {
        self.exec(self.command(Some(repo), args), LOCAL_TIMEOUT)
    }

    /// A command that may talk to a remote (also through a checkout filter) and
    /// therefore may be asked to log in, or that must not be cut off early.
    pub(crate) fn remote(&self, repo: &Path, args: &[&str]) -> Result<GitOutput, GitError> {
        self.remote_with(repo, args, None)
    }

    fn command(&self, repo: Option<&Path>, args: &[impl AsRef<OsStr>]) -> Command {
        let mut command = Command::new("git");
        command.envs(self.env.iter().map(|(name, value)| (name, value)));
        command
            .env("GIT_TERMINAL_PROMPT", "0")
            // Never opens an editor: what git proposes is taken as it is, and
            // an empty message still aborts.
            .env("GIT_EDITOR", "true")
            .env("GIT_MERGE_AUTOEDIT", "no");
        if self.batch {
            command.env("GCM_INTERACTIVE", "never");
        }
        if let Some(repo) = repo {
            command.arg("-C").arg(repo);
        }
        command.args(args);
        command
    }

    /// A variable counts as set whether it comes from the login shell or the process.
    fn has_var(&self, name: &str) -> bool {
        self.env.iter().any(|(key, _)| key == OsStr::new(name)) || std::env::var_os(name).is_some()
    }

    fn set_askpass(&self, command: &mut Command, repo: &Path) -> Result<Option<Server>, GitError> {
        let Some(helper) = &self.askpass else {
            return Ok(None);
        };
        command.env("KEEL_ASKPASS", "1");
        // GIT_ASKPASS would override core.askPass, so leave both alone if either is set.
        let configured = self.exec(
            self.command(Some(repo), &["config", "--get", "core.askPass"]),
            LOCAL_TIMEOUT,
        )?;
        if !configured.success && !self.has_var("GIT_ASKPASS") {
            command.env("GIT_ASKPASS", helper);
        }
        if !self.has_var("SSH_ASKPASS") {
            command
                .env("SSH_ASKPASS", helper)
                .env("SSH_ASKPASS_REQUIRE", "force");
        }
        let server = self
            .asker
            .as_ref()
            .map(|asker| Server::start(asker.clone(), repo))
            .transpose()
            .map_err(GitError::Start)?;
        if let Some(server) = &server {
            command.envs(server.environment());
        }
        Ok(server)
    }

    fn exec(&self, command: Command, timeout: Duration) -> Result<GitOutput, GitError> {
        self.exec_asking(command, None, timeout, None)
    }

    fn exec_asking(
        &self,
        command: Command,
        input: Option<Vec<u8>>,
        timeout: Duration,
        server: Option<&Server>,
    ) -> Result<GitOutput, GitError> {
        let cancelled = || {
            self.cancel
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Relaxed))
        };
        if cancelled() {
            return Err(GitError::Cancelled);
        }
        let waiting = server.map(|server| &*server.waiting);
        let finished = process::run(command, input, timeout, self.cancel.as_deref(), waiting)
            .map_err(GitError::Start)?;
        let status = finished.status.ok_or_else(|| {
            if cancelled() {
                GitError::Cancelled
            } else {
                GitError::Timeout
            }
        })?;
        Ok(GitOutput {
            success: status.success(),
            stdout: finished.stdout,
            stderr: redact(&String::from_utf8_lossy(&finished.stderr)),
        })
    }
}

/// Replaces the user info of every URL (`https://user:token@host`) with `***`.
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(found) = rest.find("://") {
        let (head, tail) = rest.split_at(found + 3);
        out.push_str(head);
        let end = tail
            .find(|c: char| c == '/' || c == '\'' || c == '"' || c.is_whitespace())
            .unwrap_or(tail.len());
        match tail[..end].rfind('@') {
            Some(at) => {
                out.push_str("***");
                rest = &tail[at..];
            }
            None => rest = tail,
        }
    }
    out.push_str(rest);
    out
}

fn parse_version(output: &str) -> Option<(u32, u32)> {
    let mut parts = output.strip_prefix("git version ")?.trim().split('.');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_versions() {
        assert_eq!(parse_version("git version 2.56.1\n"), Some((2, 56)));
        assert_eq!(parse_version("git version 2.47.0.windows.1"), Some((2, 47)));
        assert_eq!(parse_version("nonsense"), None);
    }

    #[test]
    fn redacts_credentials_in_urls_only() {
        assert_eq!(
            redact("fatal: 'https://me:s3cr3t@host/x.git' and ssh://git@host:22/y"),
            "fatal: 'https://***@host/x.git' and ssh://***@host:22/y"
        );
        assert_eq!(redact("https://host/a@b"), "https://host/a@b");
    }

    #[test]
    fn classifies_refused_prompts() {
        let refused = |prompt: &str| Prompt::refused_in(&format!("x\n{PROMPT_MARKER}{prompt}\ny"));
        assert_eq!(
            refused("Enter passphrase for key '/k': "),
            Some(Prompt::Passphrase)
        );
        assert_eq!(
            refused("Are you sure (yes/no/[fingerprint])? "),
            Some(Prompt::HostKey)
        );
        assert_eq!(
            refused("Password for 'https://host': "),
            Some(Prompt::Password)
        );
        assert_eq!(Prompt::refused_in("fatal: other"), None);
    }

    /// Only meaningful when the tests run from a terminal.
    #[cfg(unix)]
    #[test]
    fn children_have_no_controlling_terminal() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", ": </dev/tty"]);
        let output = Git::default().exec(command, LOCAL_TIMEOUT).unwrap();
        assert!(!output.success);
    }

    #[cfg(unix)]
    #[test]
    fn the_timeout_rests_while_the_user_is_asked() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 0.5"]);
        let waiting = std::sync::atomic::AtomicUsize::new(1);
        let finished = process::run(
            command,
            None,
            Duration::from_millis(100),
            None,
            Some(&waiting),
        )
        .unwrap();
        assert!(finished.status.is_some());
    }

    #[cfg(unix)]
    #[test]
    fn kills_a_hanging_process_tree() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 30 & wait"]);
        let started = std::time::Instant::now();
        let result = Git::default().exec(command, Duration::from_millis(200));
        assert!(matches!(result, Err(GitError::Timeout)));
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}

#[cfg(test)]
mod fuzz {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn no_password_is_left_in_a_url(user in "[a-z]{0,8}", secret in "[A-Z0-9@:!%]{1,12}", text in ".{0,40}") {
            let line = format!("{text} https://{user}:Q{secret}Q@host/x.git {text}");
            let shown = redact(&line);
            prop_assert!(shown.contains("https://***@host/x.git"), "{}", shown);
            let secret = format!("Q{secret}Q");
            prop_assert!(!shown.replace(&text, "").contains(&secret), "{}", shown);
        }
    }
}
