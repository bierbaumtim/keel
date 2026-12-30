use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use crate::askpass::{Asker, Server};
use crate::gpg;
use crate::process;
use crate::program;

pub const MIN_VERSION: (u32, u32) = (2, 38);

/// Prefix the askpass helper puts before the prompt it refused.
pub const PROMPT_MARKER: &str = "keel-askpass: ";

const HOST_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const LOCAL_TIMEOUT: Duration = Duration::from_secs(30);
pub const NETWORK_TIMEOUT: Duration = Duration::from_secs(300);
/// For clones and submodules, which may rightly take hours; they can be
/// cancelled.
pub(crate) const LONG_TIMEOUT: Duration = Duration::from_secs(6 * 3600);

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

/// Logins from the environment. `gh` would send some to any server.
const HOST_TOKENS: [&str; 7] = [
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
    "GITLAB_TOKEN",
    "GITLAB_ACCESS_TOKEN",
    "OAUTH_TOKEN",
];

#[derive(Clone, Default)]
pub struct Git {
    env: Vec<(OsString, OsString)>,
    askpass: Option<PathBuf>,
    cancel: Option<Arc<AtomicBool>>,
    batch: bool,
    asker: Option<Asker>,
    /// Shared by all clones: one writing action per repository at a time.
    locks: Arc<Locks>,
    /// Seconds, shared by all clones; 0 is [`NETWORK_TIMEOUT`].
    network: Arc<AtomicU64>,
    /// Reads a cache of a remote repository: git may fetch file contents while it
    /// runs, so every read may ask for a login and may take as long as a fetch.
    cache: bool,
    /// Shared by all clones.
    pub(crate) avatars: crate::avatar::Avatars,
    /// Shared by all clones.
    pub(crate) gitlinks: Arc<crate::guard::Gitlinks>,
    /// Shared by all clones.
    started: Arc<AtomicUsize>,
}

#[derive(Default)]
struct Locks {
    held: Mutex<HashSet<PathBuf>>,
    released: Condvar,
}

/// Holds a repository (with all its worktrees) until dropped.
pub(crate) struct Lock {
    locks: Arc<Locks>,
    family: PathBuf,
}

impl Drop for Lock {
    fn drop(&mut self) {
        self.locks
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.family);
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

    /// How many git processes this runner and its clones have started. Each
    /// costs tens of milliseconds on Windows, so tests keep the number down.
    pub fn processes_started(&self) -> usize {
        self.started.load(Ordering::Relaxed)
    }

    /// A runner whose processes stop as soon as `cancel` is set.
    pub fn cancellable(&self, cancel: Arc<AtomicBool>) -> Self {
        Self {
            cancel: Some(cancel),
            ..self.clone()
        }
    }

    /// The limit of commands that talk to a remote, also for runners already
    /// handed out. `None` is [`NETWORK_TIMEOUT`].
    pub fn set_network_timeout(&self, seconds: Option<u64>) {
        self.network.store(seconds.unwrap_or(0), Ordering::Relaxed);
    }

    pub(crate) fn network_timeout(&self) -> Duration {
        match self.network.load(Ordering::Relaxed) {
            0 => NETWORK_TIMEOUT,
            seconds => Duration::from_secs(seconds),
        }
    }

    pub(crate) fn can_cancel(&self) -> bool {
        self.cancel.is_some()
    }

    /// A runner for the cache of a remote repository ([`Git::clone_bare_cache`]).
    pub fn cache(&self) -> Self {
        Self {
            cache: true,
            ..self.clone()
        }
    }

    pub(crate) fn is_cache(&self) -> bool {
        self.cache
    }

    /// A runner that asks for SSH and GPG key passphrases instead of refusing them.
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
        let mut held = self
            .locks
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        while held.contains(&family) {
            held = self
                .locks
                .released
                .wait(held)
                .unwrap_or_else(PoisonError::into_inner);
        }
        held.insert(family.clone());
        Lock {
            locks: self.locks.clone(),
            family,
        }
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

    /// The CLI of a hosting service, with whatever login it already has. Runs
    /// outside the repository, which therefore cannot configure it.
    pub(crate) fn host_cli(&self, program: &str, args: &[&str]) -> Result<GitOutput, GitError> {
        self.host_command(program, args, &[])
    }

    /// `api` of such a CLI at `host`, which a repository names itself: other
    /// servers than the public ones get only the login that was made for them,
    /// not one from the environment.
    pub(crate) fn host_api(
        &self,
        program: &str,
        host: &str,
        args: &[&str],
    ) -> Result<GitOutput, GitError> {
        let without: &[&str] = match host {
            "github.com" | "gitlab.com" => &[],
            _ => &HOST_TOKENS,
        };
        let args = [&["api", "--hostname", host], args].concat();
        self.host_command(program, &args, without)
    }

    /// `without`: the variables it does not see.
    fn host_command(
        &self,
        program: &str,
        args: &[&str],
        without: &[&str],
    ) -> Result<GitOutput, GitError> {
        let mut command = Command::new(program);
        command.envs(self.env.iter().map(|(name, value)| (name, value)));
        command
            .current_dir(std::env::temp_dir())
            .env("GH_PROMPT_DISABLED", "1")
            .env("NO_COLOR", "1")
            .args(args);
        for name in without {
            command.env_remove(name);
        }
        self.exec(command, HOST_TIMEOUT)
    }

    /// A command that only touches the repository on disk.
    pub(crate) fn local(&self, repo: &Path, args: &[&str]) -> Result<GitOutput, GitError> {
        self.exec(self.command(Some(repo), args), LOCAL_TIMEOUT)
    }

    /// A command that may talk to a remote (also through a checkout filter) and
    /// therefore may be asked to log in, or that must not be cut off early.
    pub(crate) fn remote(&self, repo: &Path, args: &[&str]) -> Result<GitOutput, GitError> {
        self.remote_with(repo, args, None, &[], self.network_timeout())
    }

    /// [`Git::local`] with `input` on stdin, more variables and another limit.
    pub(crate) fn local_with(
        &self,
        repo: &Path,
        args: &[impl AsRef<OsStr>],
        input: Option<Vec<u8>>,
        env: &[(String, String)],
        timeout: Duration,
    ) -> Result<GitOutput, GitError> {
        if self.cache {
            let env: Vec<(&str, &OsStr)> = env
                .iter()
                .map(|(name, value)| (name.as_str(), OsStr::new(value)))
                .collect();
            let args: Vec<&OsStr> = args.iter().map(AsRef::as_ref).collect();
            return self.remote_with_os(repo, &args, input, &env, self.network_timeout());
        }
        let mut command = self.command(Some(repo), args);
        command.envs(env.iter().map(|(name, value)| (name, value)));
        self.exec_asking(command, input, timeout, None)
    }

    /// [`Git::remote`] with `input` on stdin, more variables and another limit.
    pub(crate) fn remote_with(
        &self,
        repo: &Path,
        args: &[&str],
        input: Option<Vec<u8>>,
        env: &[(&str, &OsStr)],
        timeout: Duration,
    ) -> Result<GitOutput, GitError> {
        self.remote_with_os(repo, args, input, env, timeout)
    }

    fn remote_with_os(
        &self,
        repo: &Path,
        args: &[impl AsRef<OsStr>],
        input: Option<Vec<u8>>,
        env: &[(&str, &OsStr)],
        timeout: Duration,
    ) -> Result<GitOutput, GitError> {
        let mut command = self.command(Some(repo), args);
        command.envs(env.iter().copied());
        let server = self.set_askpass(&mut command, repo)?;
        self.exec_asking(command, input, timeout, server.as_ref())
    }

    fn command(&self, repo: Option<&Path>, args: &[impl AsRef<OsStr>]) -> Command {
        let mut command = Command::new(program::git());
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
            self.set_gpg(command, repo, helper)?;
        }
        Ok(server)
    }

    /// Has git sign through `helper`, which asks for the passphrase. A program
    /// named by the repository itself is left alone: it would get the secret.
    fn set_gpg(&self, command: &mut Command, repo: &Path, helper: &Path) -> Result<(), GitError> {
        let configured = self.exec(
            self.command(
                Some(repo),
                &[
                    "config",
                    "-z",
                    "--show-scope",
                    "--type=path",
                    "--get-regexp",
                    r"^gpg\.(openpgp\.)?program$",
                ],
            ),
            LOCAL_TIMEOUT,
        )?;
        // `scope NUL key LF value NUL` for each, the one that counts last.
        let text = String::from_utf8_lossy(&configured.stdout);
        let fields: Vec<&str> = text.split_terminator('\0').collect();
        let last = fields.as_chunks::<2>().0.last();
        if last.is_some_and(|entry| matches!(entry[0], "local" | "worktree")) {
            return Ok(());
        }
        let program = last.and_then(|entry| entry[1].split_once('\n'));
        command.env(gpg::PROGRAM, program.map_or("gpg", |(_, program)| program));
        let first = self.config_count();
        for (index, key) in ["gpg.program", "gpg.openpgp.program"].iter().enumerate() {
            command
                .env(format!("GIT_CONFIG_KEY_{}", first + index), key)
                .env(format!("GIT_CONFIG_VALUE_{}", first + index), helper);
        }
        command.env("GIT_CONFIG_COUNT", (first + 2).to_string());
        Ok(())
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
        if command.get_program() == program::git() {
            self.started.fetch_add(1, Ordering::Relaxed);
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
        // From the last `@` of the address on, or everything without one.
        let at = tail.get(..end).and_then(|address| address.rfind('@'));
        match at.and_then(|at| tail.get(at..)) {
            Some(from_at) => {
                out.push_str("***");
                rest = from_at;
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
