//! Caches of remote repositories: bare clones without file contents, read like
//! any repository. Nothing is checked out, so only history and files at a
//! revision exist, and nothing can be changed.

use std::path::{Path, PathBuf};

use crate::runner::{Git, LONG_TIMEOUT};
use crate::status::{Dirs, Head, Snapshot, Status};
use crate::work::{args, os_path, said};

type Result<T> = std::result::Result<T, String>;

/// The refs a cache keeps: all branches and tags of the remote, as they are there.
const REFSPECS: [&str; 2] = ["+refs/heads/*:refs/heads/*", "+refs/tags/*:refs/tags/*"];

/// Whether `repo` looks like a bare repository, which Keel only has as the cache
/// of a remote one: scanning leaves bare repositories out. Looks at files only.
pub fn is_cache(repo: &Path) -> bool {
    !repo.join(".git").exists() && repo.join("HEAD").is_file() && repo.join("objects").is_dir()
}

impl Git {
    /// Takes in what is new on the remote, and drops what is gone there.
    pub fn fetch_cache(&self, repo: &Path) -> Result<String> {
        if !is_cache(repo) {
            return Err("not the cache of a remote repository".into());
        }
        let _lock = self.lock(repo);
        let mut command = vec!["fetch", "--prune", "--no-tags", "--", "origin"];
        command.extend(REFSPECS);
        let output = if self.can_cancel() {
            self.remote_with(repo, &command, None, &[], LONG_TIMEOUT)
        } else {
            self.remote(repo, &command)
        };
        output.map_err(|error| error.to_string()).and_then(said)
    }

    /// Whether the clone has no file contents. Not so if the server does not
    /// support filters: git then sends everything.
    pub fn cache_is_partial(&self, repo: &Path) -> bool {
        self.local(
            repo,
            &["config", "--get", "remote.origin.partialclonefilter"],
        )
        .is_ok_and(|output| output.success && !output.stdout.trim_ascii().is_empty())
    }

    /// Every file at `rev`, sorted. Needs no file contents.
    pub fn tree_files(&self, repo: &Path, rev: &str) -> Result<Vec<PathBuf>> {
        if rev.is_empty() || rev.starts_with('-') {
            return Err("invalid revision".into());
        }
        let mut command = args(&["ls-tree", "-r", "-z", "--name-only"]);
        command.extend([rev.into(), "--".into()]);
        let output = self.checked(repo, &command)?;
        let mut files: Vec<PathBuf> = output
            .stdout
            .split(|&byte| byte == 0)
            .filter(|name| !name.is_empty())
            .map(os_path)
            .collect();
        files.sort();
        Ok(files)
    }

    /// What the overview shows about a cache: its default branch, when it was
    /// last brought up to date, and no changes.
    pub(crate) fn cache_snapshot(&self, repo: &Path, dirs: &Dirs) -> Result<Snapshot> {
        let branches = self.refs(repo)?.into_iter().map(|r| r.branch).collect();
        let head = self.cache_head(repo)?;
        let status = Status {
            head,
            upstream: None,
            ahead_behind: None,
            changed: 0,
            untracked: 0,
            conflicted: 0,
            blocking: 0,
            changed_submodules: Vec::new(),
        };
        let mut snapshot = crate::status::snapshot(dirs, status, branches, &[]);
        // Before the first fetch there is only the clone itself.
        snapshot.last_fetch = snapshot.last_fetch.or_else(|| {
            std::fs::metadata(dirs.0.join("HEAD"))
                .and_then(|meta| meta.modified())
                .ok()
        });
        Ok(snapshot)
    }

    fn cache_head(&self, repo: &Path) -> Result<Head> {
        let branch = self.local(repo, &["symbolic-ref", "--short", "-q", "HEAD"]);
        if let Ok(output) = branch
            && output.success
        {
            return Ok(Head::Branch(
                String::from_utf8_lossy(&output.stdout).trim().to_owned(),
            ));
        }
        let oid = self.checked(repo, &args(&["rev-parse", "--short", "HEAD"]))?;
        Ok(Head::Detached(
            String::from_utf8_lossy(&oid.stdout).trim().to_owned(),
        ))
    }
}
