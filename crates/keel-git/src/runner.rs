use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::process;

pub const MIN_VERSION: (u32, u32) = (2, 38);

/// Prefix the askpass helper puts before the prompt it refused.
pub const PROMPT_MARKER: &str = "keel-askpass: ";

const LOCAL_TIMEOUT: Duration = Duration::from_secs(30);
const NETWORK_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug)]
pub struct GitOutput {
    pub success: bool,
    pub stdout: Vec<u8>,
    /// Credentials in URLs are already removed.
    pub stderr: String,
}

#[derive(Debug)]
pub enum GitError {
    Start(io::Error),
    Timeout,
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Start(error) => write!(f, "could not run git: {error}"),
            Self::Timeout => f.write_str("git did not finish in time"),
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
    pub fn refused_in(stderr: &str) -> Option<Self> {
        let prompt = stderr
            .lines()
            .find_map(|line| line.split_once(PROMPT_MARKER))?
            .1
            .to_lowercase();
        Some(if prompt.contains("passphrase") {
            Self::Passphrase
        } else if prompt.contains("yes/no") || prompt.contains("fingerprint") {
            Self::HostKey
        } else {
            Self::Password
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct Git {
    env: Vec<(OsString, OsString)>,
    askpass: Option<PathBuf>,
}

impl Git {
    /// `env` is laid over the process environment. `askpass` is a program that
    /// refuses every prompt; it is only used where the user has none of their own.
    pub fn new(env: Vec<(OsString, OsString)>, askpass: Option<PathBuf>) -> Self {
        Self { env, askpass }
    }

    pub fn version(&self) -> Result<Option<(u32, u32)>, GitError> {
        let output = self.exec(self.command(None, &["--version"]), LOCAL_TIMEOUT)?;
        Ok(parse_version(&String::from_utf8_lossy(&output.stdout)))
    }

    // shortcut: no cancel, only the timeout; add a cancel handle with the bulk actions (M1).
    pub fn fetch(&self, repo: &Path) -> Result<GitOutput, GitError> {
        let mut command = self.command(Some(repo), &["fetch", "--all", "--prune"]);
        self.set_askpass(&mut command, repo)?;
        self.exec(command, NETWORK_TIMEOUT)
    }

    fn command(&self, repo: Option<&Path>, args: &[&str]) -> Command {
        let mut command = Command::new("git");
        command.envs(self.env.iter().map(|(name, value)| (name, value)));
        command
            .env("GIT_TERMINAL_PROMPT", "0")
            // shortcut: fails every editor request; use the app helper once commands open one (M5).
            .env("GIT_EDITOR", "false")
            .env("GIT_MERGE_AUTOEDIT", "no");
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

    fn set_askpass(&self, command: &mut Command, repo: &Path) -> Result<(), GitError> {
        let Some(helper) = &self.askpass else {
            return Ok(());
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
        Ok(())
    }

    fn exec(&self, command: Command, timeout: Duration) -> Result<GitOutput, GitError> {
        let finished = process::run(command, timeout).map_err(GitError::Start)?;
        let status = finished.status.ok_or(GitError::Timeout)?;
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
    fn kills_a_hanging_process_tree() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 30 & wait"]);
        let started = std::time::Instant::now();
        let result = Git::default().exec(command, Duration::from_millis(200));
        assert!(matches!(result, Err(GitError::Timeout)));
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
