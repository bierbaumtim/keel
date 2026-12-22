//! Reading what one changed file is compared by: both its versions and the
//! patch between them.

use std::ffi::OsString;
use std::path::Path;
use std::thread;

use crate::pool::joined;
use crate::runner::Git;
use crate::work::{Area, Change, Kind};

type Result<T> = std::result::Result<T, String>;

/// Where the two versions of a changed file come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Work(Area),
    /// From `base` (nothing for the first commit) to `rev`.
    Revision {
        base: Option<String>,
        rev: String,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct Compared {
    /// `None` where that side has no such file.
    pub old: Option<Vec<u8>>,
    pub new: Option<Vec<u8>>,
    /// `None` if none was asked for. An error of its own: a binary file needs
    /// no patch, whatever git says about making one.
    pub patch: Option<Result<Vec<u8>>>,
}

impl Git {
    /// Both versions of `change` and, if `with_patch`, the diff between them;
    /// read side by side, as git takes long to start.
    pub fn compare(
        &self,
        repo: &Path,
        change: &Change,
        source: &Source,
        with_patch: bool,
    ) -> Result<Compared> {
        // Asked once for all the reads: which filters must not run.
        let env = self.reading_env(repo).map_err(|error| error.to_string())?;
        let path = &change.path;
        let before = change.original.as_deref().unwrap_or(path);
        let blob = |revision: &str, path: &Path| self.blob_with(repo, revision, path, &env);
        let old = || -> Result<Option<Vec<u8>>> {
            match source {
                _ if change.submodule => Ok(None),
                Source::Revision { base: None, .. } => Ok(None),
                Source::Revision {
                    base: Some(base), ..
                } => blob(base, before),
                Source::Work(Area::Staged) => blob("HEAD", before),
                Source::Work(Area::Unstaged) => match change.unstaged {
                    Some(Kind::Untracked) => Ok(None),
                    // What HEAD has: the current side of the conflict.
                    Some(Kind::Conflicted) => blob("HEAD", path),
                    _ => blob("", path),
                },
            }
        };
        let new = || -> Result<Option<Vec<u8>>> {
            match source {
                _ if change.submodule => Ok(None),
                Source::Revision { rev, .. } => blob(rev, path),
                Source::Work(Area::Staged) => blob("", path),
                Source::Work(Area::Unstaged) => self.working_file(repo, path),
            }
        };
        let patch = || {
            with_patch.then(|| match source {
                Source::Work(area) => self.diff_with(repo, change, *area, &env),
                Source::Revision { base, rev } => {
                    self.revision_diff(repo, base.as_deref(), rev, change)
                }
            })
        };
        // A cache of a remote repository fetches what it lacks: side by side it
        // could ask for the same passphrase twice.
        if self.is_cache() {
            return Ok(Compared {
                old: old()?,
                new: new()?,
                patch: patch(),
            });
        }
        thread::scope(|scope| {
            let old = scope.spawn(old);
            let patch = scope.spawn(patch);
            let new = new();
            Ok(Compared {
                old: joined(old)?,
                new: new?,
                patch: joined(patch),
            })
        })
    }

    pub(crate) fn blob_object(revision: &str, path: &Path) -> OsString {
        let mut object = OsString::from(format!("{revision}:"));
        // Object names use forward slashes on every system.
        #[cfg(windows)]
        object.push(path.to_string_lossy().replace('\\', "/"));
        #[cfg(not(windows))]
        object.push(path);
        object
    }
}
