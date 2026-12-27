use std::path::{Path, PathBuf};

use crate::runner::LONG_TIMEOUT;
use crate::runner::{Git, GitError, GitOutput};
use crate::status::{Head, Operation, Status};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PullMode {
    #[default]
    FfOnly,
    Merge,
    Rebase,
}

/// Something that can be done to many repositories at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Fetch {
        prune: bool,
    },
    Pull(PullMode),
    /// A pull of the one repository in front of the user. Local changes are
    /// left to git, and conflicts stay to be resolved. `stash` sets the changes
    /// aside and restores them; only when the user asked for it.
    PullHere {
        mode: PullMode,
        stash: bool,
    },
    Switch(String),
    /// Also checks out submodules that are missing.
    UpdateSubmodules,
}

/// Why a repository was left alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    LocalChanges,
    OperationRunning,
    Detached,
    NoUpstream,
    AlreadyThere,
    NoSuchBranch,
    /// Several remotes have the branch and none of them is `origin`.
    AmbiguousBranch,
    InvalidBranchName,
    /// The repository is a cache of a remote one, which is only read.
    ReadOnly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The text is git's output.
    Done(String),
    Skipped(Skip),
    Failed(String),
    /// A merge or rebase pull hit conflicts and was aborted again.
    Conflict(String),
    /// A pull left conflicts, or an unfinished merge or rebase, to resolve.
    Unresolved(String),
    /// Git refused and nothing changed; the local changes (the paths) may be
    /// the reason.
    NeedsStash(String, Vec<PathBuf>),
    TimedOut,
    Cancelled,
    /// A pull was stopped before git recorded a merge; files it had already
    /// changed are still there. They are not reset automatically.
    Interrupted,
}

/// Given as `-c`, this also reaches the merge, rebase and reset processes git
/// starts itself; submodules only move on explicit request.
pub(crate) const NO_RECURSE: [&str; 2] = ["-c", "submodule.recurse=false"];

/// Why this branch has nothing to pull from.
fn unpullable(status: &Status) -> Option<Skip> {
    if matches!(status.head, Head::Detached(_)) {
        Some(Skip::Detached)
    } else {
        status.upstream.is_none().then_some(Skip::NoUpstream)
    }
}

/// Ends an action early with its outcome.
struct Stop(Outcome);

impl From<GitError> for Stop {
    fn from(error: GitError) -> Self {
        Stop(match error {
            GitError::Cancelled => Outcome::Cancelled,
            GitError::Timeout => Outcome::TimedOut,
            error => Outcome::Failed(error.to_string()),
        })
    }
}

fn finish(output: GitOutput) -> Outcome {
    let text = output.text();
    if output.success {
        Outcome::Done(text)
    } else {
        Outcome::Failed(text)
    }
}

impl Git {
    pub fn perform(&self, repo: &Path, action: &Action) -> Outcome {
        if crate::cache::is_cache(repo) {
            return match action {
                Action::Fetch { .. } => match self.fetch_cache(repo) {
                    Ok(text) => Outcome::Done(text),
                    Err(error) => Outcome::Failed(error),
                },
                _ => Outcome::Skipped(Skip::ReadOnly),
            };
        }
        let _lock = self.lock(repo);
        let result = match action {
            Action::Fetch { prune } => self.fetch_all(repo, *prune),
            Action::Pull(mode) => self.pull(repo, *mode),
            Action::PullHere { mode, stash } => self.pull_here(repo, *mode, *stash),
            Action::Switch(branch) => self.switch(repo, branch),
            Action::UpdateSubmodules => self.update_submodules(repo),
        };
        result.unwrap_or_else(|Stop(outcome)| outcome)
    }

    fn fetch_all(&self, repo: &Path, prune: bool) -> Result<Outcome, Stop> {
        let prune = if prune { "--prune" } else { "--no-prune" };
        Ok(finish(self.remote(repo, &["fetch", "--all", prune])?))
    }

    fn update_submodules(&self, repo: &Path) -> Result<Outcome, Stop> {
        let args = ["submodule", "update", "--init", "--recursive"];
        // Without a way to cancel it, a stalled download must not hang for hours.
        Ok(finish(match self.can_cancel() {
            true => self.remote_with(repo, &args, None, &[], LONG_TIMEOUT)?,
            false => self.remote(repo, &args)?,
        }))
    }

    /// The status, unless an operation is under way.
    fn idle_status(&self, repo: &Path) -> Result<Status, Stop> {
        let git_dir = self.local(repo, &["rev-parse", "--absolute-git-dir"])?;
        if !git_dir.success {
            return Err(Stop(Outcome::Failed(git_dir.stderr)));
        }
        let git_dir = String::from_utf8_lossy(&git_dir.stdout).trim().to_owned();
        if crate::status::operation(Path::new(&git_dir)).is_some() {
            return Err(Stop(Outcome::Skipped(Skip::OperationRunning)));
        }
        self.status(repo)?
            .map_err(|error| Stop(Outcome::Failed(error)))
    }

    /// The status, unless the repository must not be touched.
    fn clean_status(&self, repo: &Path) -> Result<Status, Stop> {
        let status = self.idle_status(repo)?;
        if status.blocking > 0 {
            return Err(Stop(Outcome::Skipped(Skip::LocalChanges)));
        }
        Ok(status)
    }

    /// A bulk pull: one that stops at a conflict is aborted again.
    fn pull(&self, repo: &Path, mode: PullMode) -> Result<Outcome, Stop> {
        let before = self.idle_status(repo)?;
        // Git refuses to pull, and to stash, over unresolved files.
        if before.conflicted > 0 {
            return Ok(Outcome::Skipped(Skip::LocalChanges));
        }
        if let Some(skip) = unpullable(&before) {
            return Ok(Outcome::Skipped(skip));
        }
        let changed = self.unstaged(repo)?;
        let output = self.run_pull(repo, mode, false, &before)?;
        if output.success {
            return Ok(finish(output));
        }
        if self.abort_would_lose(repo, &changed)? {
            return Ok(finish(output));
        }
        Ok(match self.abort_pull(repo)? {
            None if before.blocking > 0 => self.needs_stash(repo, mode, output)?,
            None => finish(output),
            Some(aborted) if aborted.success => Outcome::Conflict(output.text()),
            Some(aborted) => Outcome::Failed(format!("{}\n{}", output.text(), aborted.text())),
        })
    }

    fn pull_here(&self, repo: &Path, mode: PullMode, stash: bool) -> Result<Outcome, Stop> {
        let before = self.idle_status(repo)?;
        // Git refuses to pull, and to stash, over unresolved files.
        if before.conflicted > 0 {
            return Ok(Outcome::Skipped(Skip::LocalChanges));
        }
        if let Some(skip) = unpullable(&before) {
            return Ok(Outcome::Skipped(skip));
        }
        let output = self.run_pull(repo, mode, stash, &before)?;
        let after = match self.idle_status(repo) {
            Ok(after) => after,
            Err(Stop(Outcome::Skipped(Skip::OperationRunning))) => {
                return Ok(Outcome::Unresolved(output.text()));
            }
            Err(stop) => return Err(stop),
        };
        // Restoring a stash can conflict although git reports success.
        if after.conflicted > 0 {
            return Ok(Outcome::Unresolved(output.text()));
        }
        if output.success || stash || before.blocking == 0 {
            return Ok(finish(output));
        }
        self.needs_stash(repo, mode, output)
    }

    /// What became of a pull without a stash that git refused in a changed
    /// tree and left no operation behind.
    fn needs_stash(&self, repo: &Path, mode: PullMode, output: GitOutput) -> Result<Outcome, Stop> {
        // Offline or refused a login, stashing would not help either.
        let fetch = [NO_RECURSE.as_slice(), &["fetch", "--no-recurse-submodules"]].concat();
        if !self.remote(repo, &fetch)?.success {
            return Ok(finish(output));
        }
        let after = self.idle_status(repo)?;
        // Without anything incoming, or with a fast-forward that is impossible
        // anyway, stashing would not help. A rebase refuses before it fetches.
        let (ahead, behind) = after.ahead_behind.unwrap_or_default();
        if mode != PullMode::Rebase && (behind == 0 || (mode == PullMode::FfOnly && ahead > 0)) {
            return Ok(finish(output));
        }
        let names = [
            "diff",
            "--name-only",
            "-z",
            "--ignore-submodules=dirty",
            "HEAD",
        ];
        let changed = self.local(repo, &names)?;
        let changed = changed
            .stdout
            .split(|&byte| byte == 0)
            .filter(|path| !path.is_empty())
            .map(|path| PathBuf::from(String::from_utf8_lossy(path).into_owned()))
            .collect();
        Ok(Outcome::NeedsStash(output.text(), changed))
    }

    /// Runs `git pull`. One that is stopped half-way is aborted again.
    fn run_pull(
        &self,
        repo: &Path,
        mode: PullMode,
        stash: bool,
        before: &Status,
    ) -> Result<GitOutput, Stop> {
        // Every choice is spelled out so that the user's configuration cannot
        // turn a fast-forward into a rebase, stash changes or move submodules.
        let mut args = NO_RECURSE.to_vec();
        let autostash = if stash {
            "--autostash"
        } else {
            "--no-autostash"
        };
        args.extend(["pull", autostash, "--no-recurse-submodules"]);
        // A stash takes the changes out of the way of an abort.
        let changed = if stash {
            Vec::new()
        } else {
            self.unstaged(repo)?
        };
        args.extend(match mode {
            PullMode::FfOnly => ["--no-rebase", "--ff-only"].as_slice(),
            PullMode::Merge => &["--no-rebase", "--ff", "--no-edit"],
            PullMode::Rebase => &["--rebase=true"],
        });
        self.remote(repo, &args).or_else(|error| {
            let cleanup = self.uncancellable();
            if cleanup.abort_would_lose(repo, &changed)? {
                return Err(Stop(Outcome::Interrupted));
            }
            cleanup.abort_pull(repo)?;
            // Cut off before git recorded the merge, a stash is in no list yet;
            // quitting the merge puts it there.
            let stranded = stash
                && cleanup
                    .local(repo, &["rev-parse", "-q", "--verify", "MERGE_AUTOSTASH"])?
                    .success;
            if stranded {
                cleanup.remote(repo, &["merge", "--quit"])?;
            }
            let left = stranded
                || cleanup
                    .status(repo)?
                    .is_ok_and(|after| after.blocking != before.blocking);
            Err(if left {
                Stop(Outcome::Interrupted)
            } else {
                error.into()
            })
        })
    }

    /// The files with changes that are not staged.
    fn unstaged(&self, repo: &Path) -> Result<Vec<Vec<u8>>, GitError> {
        let names = ["diff", "--name-only", "-z", "--ignore-submodules=dirty"];
        let output = self.local(repo, &names)?;
        let paths = output.stdout.split(|&byte| byte == 0);
        Ok(paths
            .filter(|path| !path.is_empty())
            .map(<[u8]>::to_vec)
            .collect())
    }

    /// Whether aborting would take uncommitted work with it: a local change
    /// from before the pull that something, such as a hook, has staged since.
    fn abort_would_lose(&self, repo: &Path, changed: &[Vec<u8>]) -> Result<bool, GitError> {
        if changed.is_empty() {
            return Ok(false);
        }
        let now = self.unstaged(repo)?;
        Ok(changed.iter().any(|path| !now.contains(path)))
    }

    /// Aborts a merge or rebase a pull left behind. The repository was idle
    /// before, and git does not merge into changed files, so local changes stay.
    fn abort_pull(&self, repo: &Path) -> Result<Option<GitOutput>, GitError> {
        let git_dir = self.local(repo, &["rev-parse", "--absolute-git-dir"])?;
        let git_dir = String::from_utf8_lossy(&git_dir.stdout).trim().to_owned();
        let command = match crate::status::operation(Path::new(&git_dir)) {
            Some(Operation::Merge) => "merge",
            Some(Operation::Rebase) => "rebase",
            _ => return Ok(None),
        };
        let mut args = NO_RECURSE.to_vec();
        args.extend([command, "--abort"]);
        self.remote(repo, &args).map(Some)
    }

    fn switch(&self, repo: &Path, branch: &str) -> Result<Outcome, Stop> {
        let invalid = Ok(Outcome::Skipped(Skip::InvalidBranchName));
        if branch.starts_with('-') || branch.contains("@{") {
            return invalid;
        }
        if !self
            .local(repo, &["check-ref-format", "--branch", branch])?
            .success
        {
            return invalid;
        }
        let status = self.clean_status(repo)?;
        if status.head == Head::Branch(branch.to_owned()) {
            return Ok(Outcome::Skipped(Skip::AlreadyThere));
        }
        let refs = self
            .refs(repo)
            .map_err(|error| Stop(Outcome::Failed(error)))?;
        let remotes: Vec<&str> = refs
            .iter()
            .filter(|r| r.branch == branch)
            .filter_map(|r| r.remote.as_deref())
            .collect();
        let local = refs
            .iter()
            .any(|r| r.remote.is_none() && r.branch == branch);

        let mut args = NO_RECURSE.to_vec();
        args.extend(["switch", "--no-recurse-submodules"]);
        let tracked;
        if local {
            args.push(branch);
        } else {
            let remote = match remotes.as_slice() {
                [] => return Ok(Outcome::Skipped(Skip::NoSuchBranch)),
                [only] => only,
                many => match many.iter().find(|remote| **remote == "origin") {
                    Some(origin) => origin,
                    None => return Ok(Outcome::Skipped(Skip::AmbiguousBranch)),
                },
            };
            tracked = format!("{remote}/{branch}");
            args.extend(["--track", &tracked]);
        }
        // A large checkout or a filter such as git-lfs takes long and may log in.
        Ok(finish(self.remote(repo, &args)?))
    }
}
