//! Merging, rebasing and cherry-picking, and getting through their conflicts.

use std::fs;
use std::path::{Path, PathBuf};

use crate::status::{Head, Operation};
use crate::work::{Change, args, os_path, parse_name_status, said};

type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MergeMode {
    /// Fast-forward where possible.
    #[default]
    Ff,
    NoFf,
    Squash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Incoming {
    pub oid: String,
    pub subject: String,
}

/// What a merge would do, found without touching the working tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    /// Commits that would come in, newest first.
    pub commits: Vec<Incoming>,
    pub files: Vec<Change>,
    /// The merge base, which `files` are compared from.
    pub base: String,
    pub conflicts: Vec<PathBuf>,
    pub fast_forward: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proceed {
    Continue,
    Abort,
    /// Leaves the commit at hand out; a merge has nothing to skip.
    Skip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RebaseAction {
    #[default]
    Pick,
    Reword,
    Edit,
    Squash,
    Fixup,
    Drop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebaseStep {
    pub action: RebaseAction,
    pub oid: String,
    pub subject: String,
    /// New message, for `Reword` and `Squash`.
    pub message: Option<String>,
}

/// The todo list git is given, and the messages it refers to.
fn todo(steps: &[RebaseStep]) -> Result<(String, Vec<String>)> {
    let first = steps.iter().find(|step| step.action != RebaseAction::Drop);
    if first.is_some_and(|step| matches!(step.action, RebaseAction::Squash | RebaseAction::Fixup)) {
        return Err("the first commit kept cannot be squashed into another".into());
    }
    let mut todo = String::new();
    let mut messages = Vec::new();
    // A commit and those squashed into it get their message at the end.
    let mut message: Option<&String> = None;
    let mut flush = |todo: &mut String, message: &mut Option<&String>| {
        if let Some(text) = message.take() {
            todo.push_str(&format!(
                "exec git commit --amend --cleanup=whitespace -F \"$(git rev-parse --git-path keel-rebase/{}.msg)\"\n",
                messages.len()
            ));
            messages.push(text.clone());
        }
    };
    for step in steps {
        let verb = match step.action {
            RebaseAction::Pick | RebaseAction::Reword => "pick",
            RebaseAction::Edit => "edit",
            RebaseAction::Squash => "squash",
            RebaseAction::Fixup => "fixup",
            RebaseAction::Drop => "drop",
        };
        if matches!(verb, "pick" | "edit") {
            flush(&mut todo, &mut message);
        }
        todo.push_str(&format!("{verb} {}\n", step.oid));
        if matches!(step.action, RebaseAction::Reword | RebaseAction::Squash)
            && let Some(text) = &step.message
        {
            message = Some(text);
        }
    }
    flush(&mut todo, &mut message);
    Ok((todo, messages))
}

impl crate::Git {
    fn succeeds(&self, repo: &Path, command: &[&str]) -> Result<bool> {
        Ok(self.run(repo, &args(command), None)?.success)
    }

    fn line(&self, repo: &Path, command: &[&str]) -> Result<String> {
        let output = self.checked(repo, &args(command))?;
        Ok(String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_owned())
    }

    pub fn merge_preview(&self, repo: &Path, other: &str) -> Result<Preview> {
        let range = format!("HEAD..{other}");
        let commits = self.line(
            repo,
            &[
                "log",
                "--no-show-signature",
                "--format=%H %s",
                "--end-of-options",
                &range,
            ],
        )?;
        let since_base = format!("HEAD...{other}");
        let files = self.checked(
            repo,
            &args(&[
                "diff",
                "-z",
                "-M",
                "--name-status",
                "--end-of-options",
                &since_base,
            ]),
        )?;
        let base = self.line(repo, &["merge-base", "HEAD", other])?;
        let tree = self.run(
            repo,
            &args(&[
                "merge-tree",
                "--write-tree",
                "--name-only",
                "--no-messages",
                "-z",
                "HEAD",
                other,
            ]),
            None,
        )?;
        // The tree, then the conflicted files. Failure without a tree is real.
        if !tree.success && tree.stdout.is_empty() {
            return Err(tree.stderr);
        }
        let conflicts = tree
            .stdout
            .split(|&byte| byte == 0)
            .skip(1)
            .filter(|name| !name.is_empty())
            .map(|name| PathBuf::from(String::from_utf8_lossy(name).into_owned()))
            .collect();
        Ok(Preview {
            commits: commits
                .lines()
                .filter_map(|line| line.split_once(' '))
                .map(|(oid, subject)| Incoming {
                    oid: oid.to_owned(),
                    subject: subject.to_owned(),
                })
                .collect(),
            files: parse_name_status(&files.stdout),
            base,
            conflicts,
            fast_forward: self.succeeds(repo, &["merge-base", "--is-ancestor", "HEAD", other])?,
        })
    }

    pub fn merge(&self, repo: &Path, other: &str, mode: MergeMode) -> Result<String> {
        let mode = match mode {
            MergeMode::Ff => "--ff",
            MergeMode::NoFf => "--no-ff",
            MergeMode::Squash => "--squash",
        };
        let other = self.short_name(repo, other)?;
        self.change(
            repo,
            &[
                "merge",
                "--no-edit",
                "--no-autostash",
                mode,
                "--end-of-options",
                other,
            ],
        )
    }

    /// `main` for `refs/heads/main`, as it reads in a merge message; the full
    /// name stays where a tag would take the short one.
    fn short_name<'a>(&self, repo: &Path, full: &'a str) -> Result<&'a str> {
        let Some(short) = full
            .strip_prefix("refs/heads/")
            .or_else(|| full.strip_prefix("refs/remotes/"))
        else {
            return Ok(full);
        };
        let tag = format!("refs/tags/{short}");
        let taken = self.succeeds(repo, &["rev-parse", "--verify", "-q", &tag])?;
        Ok(if taken { full } else { short })
    }

    /// A merge commit is applied as its difference to the first parent.
    pub fn cherry_pick(&self, repo: &Path, revision: &str, merge: bool) -> Result<String> {
        let mut command = vec!["cherry-pick"];
        if merge {
            command.extend(["-m", "1"]);
        }
        command.extend(["--end-of-options", revision]);
        let done = self.change(repo, &command);
        self.end_if_empty(repo, Operation::CherryPick, done)
    }

    /// A cherry-pick or revert with nothing to commit stays in progress, and
    /// aborting it would throw away what was staged since. It is ended here,
    /// which keeps every change.
    pub(crate) fn end_if_empty(
        &self,
        repo: &Path,
        operation: Operation,
        done: Result<String>,
    ) -> Result<String> {
        let verb = match operation {
            Operation::CherryPick => "cherry-pick",
            Operation::Revert => "revert",
            Operation::Merge | Operation::Rebase => return done,
        };
        // Conflicts and a commit that failed both leave the index changed. A
        // sequence, only started outside Keel, has further commits to pick.
        if done.is_ok()
            || self.git_dir(repo)?.join("sequencer").exists()
            || self.operation(repo)? != Some(operation)
            || !self.succeeds(repo, &["diff", "--cached", "--quiet", "HEAD"])?
        {
            return done;
        }
        self.change(repo, &[verb, "--quit"])?;
        Err(format!(
            "these changes are already there; the {verb} was ended with nothing to commit"
        ))
    }

    /// Replays the current branch on top of `onto`.
    pub fn rebase(&self, repo: &Path, onto: &str) -> Result<String> {
        self.change(
            repo,
            &[
                "rebase",
                "--no-autostash",
                "--no-autosquash",
                "--end-of-options",
                onto,
            ],
        )
    }

    /// The commits from `from` up to HEAD, oldest first, all picked; and what
    /// they sit on (`None`: `from` is the first commit).
    pub fn rebase_steps(
        &self,
        repo: &Path,
        from: &str,
    ) -> Result<(Option<String>, Vec<RebaseStep>)> {
        if !self.succeeds(repo, &["merge-base", "--is-ancestor", from, "HEAD"])? {
            return Err("this commit is not part of the current branch".into());
        }
        let parent = format!("{from}^");
        let base = self
            .succeeds(repo, &["rev-parse", "--verify", "-q", &parent])?
            .then(|| self.line(repo, &["rev-parse", &parent]))
            .transpose()?;
        let range = base
            .as_ref()
            .map_or("HEAD".to_owned(), |base| format!("{base}..HEAD"));
        if !self
            .line(repo, &["rev-list", "--min-parents=2", &range])?
            .is_empty()
        {
            return Err(
                "there are merge commits in this range; rebasing would flatten them".into(),
            );
        }
        let list = self.line(
            repo,
            &[
                "log",
                "--reverse",
                "--topo-order",
                "--no-show-signature",
                "--format=%H %s",
                &range,
            ],
        )?;
        let steps = list
            .lines()
            .map(|line| {
                let (oid, subject) = line.split_once(' ').unwrap_or((line, ""));
                RebaseStep {
                    action: RebaseAction::Pick,
                    oid: oid.to_owned(),
                    subject: subject.to_owned(),
                    message: None,
                }
            })
            .collect();
        Ok((base, steps))
    }

    pub fn rebase_interactive(
        &self,
        repo: &Path,
        base: Option<&str>,
        steps: &[RebaseStep],
    ) -> Result<String> {
        let (todo, messages) = todo(steps)?;
        // The list was made from the history as it was then.
        let oldest = match base {
            Some(base) => format!("{base}..HEAD"),
            None => "HEAD".into(),
        };
        let now = self.line(repo, &["rev-list", &oldest])?;
        let mut now: Vec<&str> = now.lines().collect();
        let mut listed: Vec<&str> = steps.iter().map(|step| step.oid.as_str()).collect();
        now.sort_unstable();
        listed.sort_unstable();
        if now != listed {
            return Err("the history has changed; open the rebase again".into());
        }
        let _lock = self.lock(repo);
        if self.operation(repo)?.is_some() {
            return Err("another operation is in progress".into());
        }
        let directory = self.git_dir(repo)?.join("keel-rebase");
        let write = || -> std::io::Result<()> {
            let _ = fs::remove_dir_all(&directory);
            fs::create_dir_all(&directory)?;
            for (index, message) in messages.iter().enumerate() {
                fs::write(directory.join(format!("{index}.msg")), message)?;
            }
            fs::write(directory.join("todo"), &todo)
        };
        write().map_err(|error| error.to_string())?;
        let mut command = vec![
            "rebase",
            "--interactive",
            "--no-autostash",
            "--no-autosquash",
            "--no-update-refs",
        ];
        match base {
            Some(base) => command.extend(["--end-of-options", base]),
            None => command.push("--root"),
        }
        let list = directory.join("todo");
        let output = self
            .remote_with(
                repo,
                &command,
                None,
                &[
                    ("GIT_SEQUENCE_EDITOR", "cp \"$KEEL_TODO\"".as_ref()),
                    ("KEEL_TODO", list.as_os_str()),
                ],
                self.network_timeout(),
            )
            .map_err(|error| error.to_string())?;
        said(output)
    }

    pub fn proceed(&self, repo: &Path, operation: Operation, how: Proceed) -> Result<String> {
        let verb = match operation {
            Operation::Merge => "merge",
            Operation::Rebase => "rebase",
            Operation::CherryPick => "cherry-pick",
            Operation::Revert => "revert",
        };
        let flag = match how {
            Proceed::Continue => "--continue",
            Proceed::Abort => "--abort",
            Proceed::Skip => "--skip",
        };
        if how != Proceed::Continue && self.operation(repo)? == Some(operation) {
            self.keep_unrelated(repo, Some(operation))?;
        }
        let done = self.change(repo, &[verb, flag]);
        match how {
            Proceed::Continue => self.end_if_empty(repo, operation, done),
            Proceed::Abort | Proceed::Skip => done,
        }
    }

    /// Whether a squash merge is waiting to be committed.
    pub fn squash_pending(&self, repo: &Path) -> bool {
        self.git_dir(repo).is_ok_and(|dir| squash_pending(&dir))
    }

    /// Back to before the squash merge; unstaged edits of other files stay.
    pub fn abort_squash(&self, repo: &Path) -> Result<String> {
        if self.squash_pending(repo) {
            self.keep_unrelated(repo, None)?;
        }
        self.change(repo, &["reset", "--merge"])
    }

    /// Giving up on an operation resets every staged file, also one it never
    /// touched, such as a change that was there before. Those are unstaged
    /// first, which keeps them. `None` is a squash merge.
    fn keep_unrelated(&self, repo: &Path, operation: Option<Operation>) -> Result<()> {
        let merged = self
            .merged_tree(repo, operation)
            .map_err(|error| format!("nothing was aborted: {error}"))?;
        let Some((result, conflicted)) = merged else {
            return Ok(());
        };
        let names = |command: &[&str]| -> Result<Vec<PathBuf>> {
            let output = self.checked(repo, &args(command))?;
            Ok(output
                .stdout
                .split(|&byte| byte == 0)
                .filter(|name| !name.is_empty())
                .map(os_path)
                .collect())
        };
        let touched = names(&[
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--name-only",
            "HEAD",
            &result,
        ])?;
        let unrelated: Vec<Change> = self
            .changes(repo)?
            .into_iter()
            .filter(|change| change.staged.is_some())
            // A rename counts as its two files, each on its own.
            .flat_map(|change| {
                let original = change.original.clone().map(|path| Change {
                    path,
                    original: None,
                    ..change.clone()
                });
                let new = Change {
                    original: None,
                    ..change
                };
                [Some(new), original].into_iter().flatten()
            })
            .filter(|change| !touched.contains(&change.path) && !conflicted.contains(&change.path))
            .collect();
        self.unstage(repo, &unrelated)
    }

    /// The tree the operation under way would produce, conflicts and all, and
    /// the files in conflict. Those, and what the tree differs in from HEAD,
    /// are what the operation touches.
    fn merged_tree(
        &self,
        repo: &Path,
        operation: Option<Operation>,
    ) -> Result<Option<(String, Vec<PathBuf>)>> {
        let git_dir = self.git_dir(repo)?;
        let read = |file: &str| fs::read_to_string(git_dir.join(file)).unwrap_or_default();
        let (ours, theirs) = match operation {
            Some(Operation::Merge) => {
                let heads = read("MERGE_HEAD");
                // shortcut: a merge of several branches, only possible outside
                // Keel, is left to git as it is.
                if heads.lines().count() != 1 {
                    return Ok(None);
                }
                ("HEAD".to_owned(), heads.trim().to_owned())
            }
            None => {
                // The newest of the squashed commits is listed first.
                let message = read("SQUASH_MSG");
                let tip = message
                    .lines()
                    .find_map(|line| line.strip_prefix("commit "));
                let Some(tip) = tip.and_then(|tip| tip.split_whitespace().next()) else {
                    return Ok(None);
                };
                ("HEAD".to_owned(), tip.to_owned())
            }
            Some(picked @ (Operation::CherryPick | Operation::Revert)) => {
                let head = if picked == Operation::CherryPick {
                    "CHERRY_PICK_HEAD"
                } else {
                    "REVERT_HEAD"
                };
                let parent = format!("{head}^");
                let has_parent = self.succeeds(repo, &["rev-parse", "--verify", "-q", &parent])?;
                let before = if has_parent {
                    self.line(repo, &["rev-parse", &format!("{parent}^{{tree}}")])?
                } else {
                    let empty = args(&["hash-object", "-w", "-t", "tree", "--stdin"]);
                    let output = self.run(repo, &empty, Some(Vec::new()))?;
                    String::from_utf8_lossy(&output.stdout).trim().to_owned()
                };
                let after = self.line(repo, &["rev-parse", &format!("{head}^{{tree}}")])?;
                // Reverting applies the change backwards.
                let (base, other) = match picked {
                    Operation::Revert => (after, before),
                    _ => (before, after),
                };
                // `merge-tree` takes the base from the history, so one is made
                // up for it; the commits stay unreferenced.
                // A fixed name: giving up must not need one to be configured.
                let commit = |tree: &str, parents: &[&str]| {
                    let mut command = vec!["-c", "user.name=Keel", "-c", "user.email=keel@invalid"];
                    command.extend(["commit-tree", "--no-gpg-sign", "-m", "keel"]);
                    for parent in parents {
                        command.extend(["-p", parent]);
                    }
                    command.push(tree);
                    self.line(repo, &command)
                };
                let base = commit(&base, &[])?;
                let now = self.line(repo, &["rev-parse", "HEAD^{tree}"])?;
                (commit(&now, &[&base])?, commit(&other, &[&base])?)
            }
            Some(Operation::Rebase) => return Ok(None),
        };
        let merged = self.run(
            repo,
            &args(&[
                "merge-tree",
                "--write-tree",
                "--name-only",
                "--no-messages",
                "-z",
                &ours,
                &theirs,
            ]),
            None,
        )?;
        // The tree, then the conflicted files.
        let mut names = merged
            .stdout
            .split(|&byte| byte == 0)
            .filter(|name| !name.is_empty());
        let Some(tree) = names.next() else {
            return Err(merged.stderr);
        };
        let tree = String::from_utf8_lossy(tree).into_owned();
        Ok(Some((tree, names.map(os_path).collect())))
    }

    pub(crate) fn git_dir(&self, repo: &Path) -> Result<PathBuf> {
        self.line(repo, &["rev-parse", "--path-format=absolute", "--git-dir"])
            .map(PathBuf::from)
    }

    fn operation(&self, repo: &Path) -> Result<Option<Operation>> {
        Ok(crate::status::operation(&self.git_dir(repo)?))
    }

    /// What to call the two sides of a conflict: names, never "ours/theirs".
    pub fn conflict_labels(&self, repo: &Path) -> Result<(String, String)> {
        let head = self.status(repo).map_err(|error| error.to_string())??.head;
        Ok(self.side_names(repo, &self.git_dir(repo)?, head))
    }

    /// [`Git::conflict_labels`] for a caller that knows where things stand.
    pub(crate) fn side_names(&self, repo: &Path, git_dir: &Path, head: Head) -> (String, String) {
        let describe = |revision: &str| {
            self.line(
                repo,
                &[
                    "log",
                    "-1",
                    "--no-show-signature",
                    "--format=%h %s",
                    revision,
                ],
            )
            .unwrap_or_else(|_| revision.to_owned())
        };
        let branch = match head {
            Head::Branch(name) => name,
            Head::Detached(_) => describe("HEAD"),
        };
        match crate::status::operation(git_dir) {
            // While rebasing, "current" is what one rebases onto.
            Some(Operation::Rebase) => {
                let onto = ["rebase-merge/onto", "rebase-apply/onto"]
                    .iter()
                    .find_map(|file| fs::read_to_string(git_dir.join(file)).ok());
                (
                    onto.map_or(branch, |onto| describe(onto.trim())),
                    describe("REBASE_HEAD"),
                )
            }
            Some(Operation::Merge) => (branch, describe("MERGE_HEAD")),
            Some(Operation::CherryPick) => (branch, describe("CHERRY_PICK_HEAD")),
            Some(Operation::Revert) => (branch, format!("Revert: {}", describe("REVERT_HEAD"))),
            // A stash that did not apply cleanly.
            None => (branch, "Stash".into()),
        }
    }

    /// Whether the current and the incoming side of a conflicted file have it;
    /// the other one deleted it.
    pub fn conflict_sides(&self, repo: &Path, path: &Path) -> Result<(bool, bool)> {
        // Read on every look at a conflict: the repository's config must not
        // start a program.
        let mut full = args(&[
            "-c",
            "core.fsmonitor=false",
            "--no-optional-locks",
            "--literal-pathspecs",
            "ls-files",
            "-u",
            "-z",
            "--",
        ]);
        full.push(path.into());
        let listed = self.filtering(repo, &full, None)?;
        // `<mode> <object> <stage>\t<path>`
        let has = |wanted: &[u8]| {
            listed
                .stdout
                .split(|&byte| byte == 0)
                .any(|entry| entry.windows(3).any(|window| window == wanted))
        };
        Ok((has(b" 2\t"), has(b" 3\t")))
    }

    /// Settles a conflicted file with one side as a whole, also when that side
    /// deleted it. Marks it resolved.
    pub fn take_side(&self, repo: &Path, path: &Path, incoming: bool) -> Result<()> {
        let _lock = self.lock(repo);
        let (current, theirs) = self.conflict_sides(repo, path)?;
        let exists = if incoming { theirs } else { current };
        let with_path = |command: &[&str]| {
            let mut full = args(&["--literal-pathspecs"]);
            full.extend(args(command));
            full.push("--".into());
            full.push(path.into());
            self.filtering(repo, &full, None)
        };
        if exists {
            let side = if incoming { "--theirs" } else { "--ours" };
            with_path(&["checkout", side])?;
            with_path(&["add"])?;
        } else {
            with_path(&["rm", "-f", "-q"])?;
        }
        Ok(())
    }

    /// The message git has ready for the next commit, after a merge or squash.
    pub fn pending_message(&self, repo: &Path) -> Option<String> {
        pending_message(&self.git_dir(repo).ok()?)
    }
}

pub(crate) fn squash_pending(git_dir: &Path) -> bool {
    git_dir.join("SQUASH_MSG").exists()
}

/// The message git proposes for the commit that ends what is under way.
pub(crate) fn pending_message(git_dir: &Path) -> Option<String> {
    let text = ["SQUASH_MSG", "MERGE_MSG"]
        .iter()
        .find_map(|file| fs::read_to_string(git_dir.join(file)).ok())?;
    let text: Vec<&str> = text.lines().filter(|line| !line.starts_with('#')).collect();
    Some(text.join("\n").trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puts_messages_after_their_group() {
        let step = |action, oid: &str, message: Option<&str>| RebaseStep {
            action,
            oid: oid.into(),
            subject: String::new(),
            message: message.map(Into::into),
        };
        use RebaseAction::*;
        let (list, messages) = todo(&[
            step(Reword, "a", Some("A")),
            step(Pick, "b", None),
            step(Squash, "c", Some("BC")),
            step(Drop, "d", None),
            step(Fixup, "e", None),
        ])
        .unwrap();
        let verbs: Vec<&str> = list
            .lines()
            .map(|line| line.split(' ').next().unwrap())
            .collect();
        assert_eq!(
            verbs,
            ["pick", "exec", "pick", "squash", "drop", "fixup", "exec"]
        );
        assert_eq!(messages, ["A", "BC"]);
        assert!(todo(&[step(Drop, "a", None), step(Fixup, "b", None)]).is_err());
    }
}
