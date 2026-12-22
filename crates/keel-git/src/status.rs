use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::SystemTime;

use crate::extra::{Submodule, SubmoduleState};
use crate::history::Reference;
use crate::pool::joined;
use crate::runner::{Git, GitError};
use crate::work::{Change, Kind, args, parse_changes};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Head {
    Branch(String),
    /// Abbreviated commit id.
    Detached(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub head: Head,
    pub upstream: Option<String>,
    /// Missing without an upstream, or when the upstream branch is gone.
    pub ahead_behind: Option<(u32, u32)>,
    /// Tracked files with staged or unstaged changes.
    pub changed: u32,
    pub untracked: u32,
    pub conflicted: u32,
    /// Changes that make pull and switch skip the repository. A submodule that is
    /// merely not on the recorded commit does not count, or a repository would
    /// stay blocked after every pull that moves a submodule.
    pub blocking: u32,
    /// Submodules on another commit than recorded, or with changes.
    pub changed_submodules: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub status: Status,
    pub operation: Option<Operation>,
    pub last_fetch: Option<SystemTime>,
    /// Local and remote branch names, without the remote's name.
    pub branches: Vec<String>,
    /// Submodules not checked out.
    pub submodules_missing: u32,
    /// Submodules on another commit than recorded, or with changes.
    pub submodules_changed: u32,
}

/// What the page of one repository reads about its state.
pub struct Inspection {
    pub snapshot: Result<Snapshot, String>,
    pub changes: Result<Vec<Change>, String>,
    /// Names of the two sides of a conflict or an operation.
    pub sides: Option<(String, String)>,
    pub pending: Option<String>,
    pub squash: bool,
    pub references: Result<Vec<Reference>, String>,
    pub submodules: Result<Vec<Submodule>, String>,
}

/// The git directory and the one all worktrees share.
pub(crate) type Dirs = (PathBuf, PathBuf);

impl Git {
    /// Everything the overview shows about one repository. The error is git's text.
    pub fn snapshot(&self, repo: &Path) -> Result<Snapshot, String> {
        let (dirs, bare) = self.layout(repo)?;
        if bare {
            return self.cache_snapshot(repo, &dirs);
        }
        let branches = self.refs(repo)?.into_iter().map(|r| r.branch).collect();
        let status = self.status(repo).map_err(|error| error.to_string())??;
        // A broken `.gitmodules` must not hide the rest of the repository.
        let submodules = self
            .submodules_among(repo, &status.changed_submodules)
            .unwrap_or_default();
        Ok(snapshot(&dirs, status, branches, &submodules))
    }

    /// [`Git::snapshot`] and the changed files and what goes with them, reading
    /// each thing once. Untracked files are counted one by one here, not by
    /// folder.
    pub fn inspect(&self, repo: &Path) -> Inspection {
        let layout = self.layout(repo);
        if let Ok((dirs, true)) = &layout {
            return Inspection {
                snapshot: self.cache_snapshot(repo, dirs),
                changes: Ok(Vec::new()),
                sides: None,
                pending: None,
                squash: false,
                references: self.references(repo),
                submodules: Ok(Vec::new()),
            };
        }
        let dirs = layout.map(|(dirs, _)| dirs);
        let (references, output) = thread::scope(|scope| {
            let references = scope.spawn(|| self.references(repo));
            let output = self
                .read_status(repo, &["--branch", "--untracked-files=all"])
                .map_err(|error| error.to_string())
                .and_then(|output| output);
            (joined(references), output)
        });
        let status = output.as_deref().map(parse_status);
        let changes = output.as_deref().map(parse_changes).map_err(String::clone);
        let submodules = match &changes {
            Ok(changes) => {
                let paths: Vec<PathBuf> = changes.iter().map(|c| c.path.clone()).collect();
                self.submodules_among(repo, &paths)
            }
            Err(error) if repo.join(".gitmodules").is_file() => Err(error.clone()),
            Err(_) => Ok(Vec::new()),
        };
        let snapshot = dirs.as_ref().map_err(String::clone).and_then(|dirs| {
            // A broken ref must not hide the rest of the repository.
            let branches = references
                .iter()
                .flatten()
                .filter_map(|reference| Ref::parse(&reference.full))
                .map(|r| r.branch)
                .collect();
            let status = status.clone().map_err(String::clone)?;
            let submodules = submodules.as_deref().unwrap_or_default();
            Ok(snapshot(dirs, status, branches, submodules))
        });
        let git_dir = dirs.ok().map(|(git_dir, _)| git_dir);
        let conflicted = changes.as_ref().is_ok_and(|all| {
            all.iter()
                .any(|change| change.unstaged == Some(Kind::Conflicted))
        });
        let operating = snapshot.as_ref().is_ok_and(|s| s.operation.is_some());
        let sides = match (&git_dir, status) {
            (Some(git_dir), Ok(status)) if operating || conflicted => {
                Some(self.side_names(repo, git_dir, status.head))
            }
            _ => None,
        };
        Inspection {
            sides,
            pending: git_dir.as_deref().and_then(crate::ops::pending_message),
            squash: git_dir.is_some_and(|dir| crate::ops::squash_pending(&dir)),
            snapshot,
            changes,
            references,
            submodules,
        }
    }

    /// The directories, and whether the repository is bare.
    fn layout(&self, repo: &Path) -> Result<(Dirs, bool), String> {
        // Where an ordinary checkout keeps them is known without starting git.
        let own = repo.join(".git");
        if own.join("HEAD").is_file() && !own.join("commondir").exists() {
            return Ok(((own.clone(), own), false));
        }
        let dirs = self.read(
            repo,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--is-bare-repository",
                "--git-dir",
                "--git-common-dir",
            ],
        )?;
        let mut dirs = dirs.lines();
        let bare = dirs.next() == Some("true");
        let mut dirs = dirs.map(PathBuf::from);
        match (dirs.next(), dirs.next()) {
            (Some(git_dir), Some(common_dir)) => Ok(((git_dir, common_dir), bare)),
            _ => Err("unexpected rev-parse output".into()),
        }
    }

    /// Outer error: git did not run. Inner error: git refused.
    pub(crate) fn status(&self, repo: &Path) -> Result<Result<Status, String>, GitError> {
        let output = self.read_status(repo, &["--branch"])?;
        Ok(output.map(|output| parse_status(&output)))
    }

    /// `status --porcelain=v2 -z`, with the same errors as [`Git::status`].
    pub(crate) fn read_status(
        &self,
        repo: &Path,
        more: &[&str],
    ) -> Result<Result<Vec<u8>, String>, GitError> {
        // No fsmonitor: its value is a program the repository's config can name.
        let mut command = args(&[
            "-c",
            "core.fsmonitor=false",
            "--no-optional-locks",
            "status",
            "--porcelain=v2",
            "-z",
        ]);
        command.extend(args(more));
        let output = self.guarded(repo, &command, None)?;
        Ok(if output.success {
            Ok(output.stdout)
        } else {
            Err(output.stderr)
        })
    }

    pub(crate) fn refs(&self, repo: &Path) -> Result<Vec<Ref>, String> {
        let output = self.read(
            repo,
            &[
                "for-each-ref",
                "--format=%(refname)",
                "refs/heads",
                "refs/remotes",
            ],
        )?;
        Ok(output.lines().filter_map(Ref::parse).collect())
    }

    fn read(&self, repo: &Path, args: &[&str]) -> Result<String, String> {
        let output = self.local(repo, args).map_err(|error| error.to_string())?;
        if output.success {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        } else {
            Err(output.stderr)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Ref {
    pub remote: Option<String>,
    pub branch: String,
}

impl Ref {
    // shortcut: a remote whose name contains `/` is split at the first slash;
    // read `git remote` if such remotes show up.
    fn parse(name: &str) -> Option<Self> {
        if let Some(branch) = name.strip_prefix("refs/heads/") {
            return Some(Self {
                remote: None,
                branch: branch.into(),
            });
        }
        let (remote, branch) = name.strip_prefix("refs/remotes/")?.split_once('/')?;
        (branch != "HEAD").then(|| Self {
            remote: Some(remote.into()),
            branch: branch.into(),
        })
    }
}

pub(crate) fn snapshot(
    (git_dir, common_dir): &Dirs,
    status: Status,
    mut branches: Vec<String>,
    submodules: &[Submodule],
) -> Snapshot {
    let fetched = |dir: &Path| {
        fs::metadata(dir.join("FETCH_HEAD"))
            .and_then(|meta| meta.modified())
            .ok()
    };
    branches.sort();
    branches.dedup();
    let count = |state| submodules.iter().filter(|one| one.state == state).count() as u32;
    Snapshot {
        submodules_missing: count(SubmoduleState::Missing),
        submodules_changed: count(SubmoduleState::Changed),
        status,
        operation: operation(git_dir),
        last_fetch: fetched(git_dir).max(fetched(common_dir)),
        branches,
    }
}

pub(crate) fn operation(git_dir: &Path) -> Option<Operation> {
    let has = |name: &str| git_dir.join(name).exists();
    // A rebase that stops at a conflict also leaves CHERRY_PICK_HEAD or MERGE_HEAD.
    if has("rebase-merge") || has("rebase-apply") {
        Some(Operation::Rebase)
    } else if has("MERGE_HEAD") {
        Some(Operation::Merge)
    } else if has("CHERRY_PICK_HEAD") {
        Some(Operation::CherryPick)
    } else if has("REVERT_HEAD") {
        Some(Operation::Revert)
    } else {
        None
    }
}

/// `status --porcelain=v2 --branch -z`.
fn parse_status(output: &[u8]) -> Status {
    let text = String::from_utf8_lossy(output);
    let mut fields = text.split('\0');
    let (mut oid, mut branch) = ("", "");
    let mut status = Status {
        head: Head::Detached(String::new()),
        upstream: None,
        ahead_behind: None,
        changed: 0,
        untracked: 0,
        conflicted: 0,
        blocking: 0,
        changed_submodules: Vec::new(),
    };
    while let Some(field) = fields.next() {
        if let Some(value) = field.strip_prefix("# branch.oid ") {
            oid = value;
        } else if let Some(value) = field.strip_prefix("# branch.head ") {
            branch = value;
        } else if let Some(value) = field.strip_prefix("# branch.upstream ") {
            status.upstream = Some(value.into());
        } else if let Some(value) = field.strip_prefix("# branch.ab ") {
            let mut counts = value
                .split(' ')
                .filter_map(|n| n.trim_start_matches(['+', '-']).parse().ok());
            status.ahead_behind = counts.next().zip(counts.next());
        } else if field.starts_with("1 ") || field.starts_with("2 ") {
            status.changed += 1;
            let mut parts = field.split(' ').skip(1);
            let staged = !parts.next().is_some_and(|xy| xy.starts_with('.'));
            let submodule = parts.next().is_some_and(|sub| sub.starts_with('S'));
            if submodule {
                // The path is the last column; it may contain spaces.
                let columns = if field.starts_with("2 ") { 10 } else { 9 };
                let path = field.splitn(columns, ' ').nth(columns - 1);
                status.changed_submodules.extend(path.map(PathBuf::from));
            }
            if staged || !submodule {
                status.blocking += 1;
            }
            // A rename or copy is followed by the original path as its own field.
            if field.starts_with("2 ") {
                fields.next();
            }
        } else if field.starts_with("u ") {
            status.conflicted += 1;
            status.blocking += 1;
            if field
                .split(' ')
                .nth(2)
                .is_some_and(|sub| sub.starts_with('S'))
            {
                let path = field.splitn(11, ' ').nth(10);
                status.changed_submodules.extend(path.map(PathBuf::from));
            }
        } else if field.starts_with("? ") {
            status.untracked += 1;
        }
    }
    status.head = if branch == "(detached)" {
        Head::Detached(oid.chars().take(8).collect())
    } else {
        Head::Branch(branch.into())
    };
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_status_with_renames_conflicts_and_submodules() {
        let output = "# branch.oid 0123456789\0# branch.head main\0# branch.upstream origin/main\0\
# branch.ab +2 -3\0\
2 R. N... 100644 100644 100644 a b R100 new name\0? looks like untracked\0\
1 .M S.C. 160000 160000 160000 a a sub\0\
1 .M N... 100644 100644 100644 a a file\0\
u UU N... 1 2 3 4 a b c both\0? extra\0";
        let status = parse_status(output.as_bytes());
        assert_eq!(status.head, Head::Branch("main".into()));
        assert_eq!(status.upstream.as_deref(), Some("origin/main"));
        assert_eq!(status.ahead_behind, Some((2, 3)));
        assert_eq!(
            (status.changed, status.untracked, status.conflicted),
            (3, 1, 1)
        );
        assert_eq!(status.blocking, 3);
        assert_eq!(status.changed_submodules, [Path::new("sub")]);
    }

    #[test]
    fn parses_detached_head_and_missing_upstream() {
        let status = parse_status(b"# branch.oid 0123456789ab\0# branch.head (detached)\0");
        assert_eq!(status.head, Head::Detached("01234567".into()));
        assert_eq!(status.ahead_behind, None);
    }

    #[test]
    fn parses_refs() {
        assert_eq!(Ref::parse("refs/heads/a/b").unwrap().branch, "a/b");
        let remote = Ref::parse("refs/remotes/origin/a/b").unwrap();
        assert_eq!(
            (remote.remote.as_deref(), remote.branch.as_str()),
            (Some("origin"), "a/b")
        );
        assert!(Ref::parse("refs/remotes/origin/HEAD").is_none());
    }
}

#[cfg(test)]
mod fuzz {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn status_output_never_panics(output in proptest::collection::vec(proptest::sample::select(vec!["1 ", "2 ", "u ", "? ", "# branch.ab ", "# branch.head ", "+1 -2", "S", " ", "\0", "é"]), 0..40).prop_map(|p: Vec<&str>| p.concat().into_bytes())) {
            parse_status(&output);
        }
    }
}
