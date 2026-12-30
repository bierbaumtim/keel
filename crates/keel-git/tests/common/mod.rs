//! Temporary repositories, isolated from the user's git configuration (signing,
//! hooks, templates).

#![allow(clippy::unwrap_used, reason = "test code")]

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use keel_git::Git;

pub struct Fixture {
    pub root: PathBuf,
}

fn isolation() -> Vec<(OsString, OsString)> {
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    [
        ("GIT_CONFIG_GLOBAL", null),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_AUTHOR_NAME", "t"),
        ("GIT_AUTHOR_EMAIL", "t@example.invalid"),
        ("GIT_COMMITTER_NAME", "t"),
        ("GIT_COMMITTER_EMAIL", "t@example.invalid"),
    ]
    .into_iter()
    .map(|(name, value)| (name.into(), value.into()))
    .collect()
}

impl Fixture {
    pub fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("keel {name} {}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        Self {
            root: keel_git::normalize(&root),
        }
    }

    pub fn runner(&self) -> Git {
        Git::new(isolation(), None)
    }

    pub fn git(&self, dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .envs(isolation())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    pub fn write(&self, repo: &Path, file: &str, content: &str) {
        fs::write(repo.join(file), content).unwrap();
    }

    pub fn commit(&self, repo: &Path, file: &str, content: &str) {
        self.write(repo, file, content);
        self.git(repo, &["add", file]);
        self.git(repo, &["commit", "-q", "-m", content]);
    }

    /// A repository with one commit on `main`, and a clone of it.
    pub fn origin_and_clone(&self) -> (PathBuf, PathBuf) {
        let (origin, clone) = (self.root.join("origin"), self.root.join("clone"));
        fs::create_dir(&origin).unwrap();
        self.git(&origin, &["init", "-q", "-b", "main"]);
        self.commit(&origin, "file", "one");
        self.git(&self.root, &["clone", "-q", "origin", "clone"]);
        (origin, clone)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
