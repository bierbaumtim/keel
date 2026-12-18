use std::path::Path;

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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The text is git's output.
    Done(String),
    Skipped(Skip),
    Failed(String),
    /// A merge or rebase pull hit conflicts and was aborted again.
    Conflict(String),
    TimedOut,
    Cancelled,
    /// A pull was stopped before git recorded a merge; files it had already
    /// changed are still there. They are not reset automatically.
    Interrupted,
}

/// Given as `-c`, this also reaches the merge, rebase and reset processes git
/// starts itself; submodules only move on explicit request.
pub(crate) const NO_RECURSE: [&str; 2] = ["-c", "submodule.recurse=false"];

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

fn text(output: &GitOutput) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let joined = format!("{}{}", output.stderr, crate::runner::redact(&stdout));
    joined.trim().to_owned()
}

fn finish(output: GitOutput) -> Outcome {
    let text = text(&output);
    if output.success {
        Outcome::Done(text)
    } else {
        Outcome::Failed(text)
    }
}

impl Git {
    pub fn perform(&self, repo: &Path, action: &Action) -> Outcome {
        let _lock = self.lock(repo);
        let result = match action {
            Action::Fetch { prune } => self.fetch_all(repo, *prune),
            Action::Pull(mode) => self.pull(repo, *mode),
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
            true => self.remote_long(repo, &args)?,
            false => self.remote(repo, &args)?,
        }))
    }

    /// The status, unless the repository must not be touched.
    fn clean_status(&self, repo: &Path) -> Result<Status, Stop> {
        let git_dir = self.local(repo, &["rev-parse", "--absolute-git-dir"])?;
        if !git_dir.success {
            return Err(Stop(Outcome::Failed(git_dir.stderr)));
        }
        let git_dir = String::from_utf8_lossy(&git_dir.stdout).trim().to_owned();
        if crate::status::operation(Path::new(&git_dir)).is_some() {
            return Err(Stop(Outcome::Skipped(Skip::OperationRunning)));
        }
        let status = self
            .status(repo)?
            .map_err(|error| Stop(Outcome::Failed(error)))?;
        if status.blocking > 0 {
            return Err(Stop(Outcome::Skipped(Skip::LocalChanges)));
        }
        Ok(status)
    }

    fn pull(&self, repo: &Path, mode: PullMode) -> Result<Outcome, Stop> {
        let status = self.clean_status(repo)?;
        if matches!(status.head, Head::Detached(_)) {
            return Ok(Outcome::Skipped(Skip::Detached));
        }
        if status.upstream.is_none() {
            return Ok(Outcome::Skipped(Skip::NoUpstream));
        }
        // Every choice is spelled out so that the user's configuration cannot
        // turn a fast-forward into a rebase, stash changes or move submodules.
        let mut args = NO_RECURSE.to_vec();
        args.extend(["pull", "--no-autostash", "--no-recurse-submodules"]);
        args.extend(match mode {
            PullMode::FfOnly => ["--no-rebase", "--ff-only"].as_slice(),
            PullMode::Merge => &["--no-rebase", "--ff", "--no-edit"],
            PullMode::Rebase => &["--rebase=true"],
        });
        let output = match self.remote(repo, &args) {
            Ok(output) if output.success => return Ok(finish(output)),
            Ok(output) => output,
            // Stopped half-way through: clean up before reporting it.
            Err(error) => {
                let cleanup = self.uncancellable();
                cleanup.abort_pull(repo)?;
                let left = cleanup.status(repo)?.is_ok_and(|s| s.blocking > 0);
                return if left {
                    Ok(Outcome::Interrupted)
                } else {
                    Err(error.into())
                };
            }
        };
        Ok(match self.abort_pull(repo)? {
            None => finish(output),
            Some(aborted) if aborted.success => Outcome::Conflict(text(&output)),
            Some(aborted) => Outcome::Failed(format!("{}\n{}", text(&output), text(&aborted))),
        })
    }

    /// Aborts a merge or rebase a pull left behind. The repository was clean and
    /// idle before, so nothing is lost; left half-merged it could not be resolved
    /// inside the app yet.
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
