//! The past of a repository: commits, branches, tags and stashes.

use std::ffi::OsString;
use std::path::Path;
use std::thread;

use crate::actions::NO_RECURSE;
use crate::pool::joined;
use crate::runner::redact;
use crate::work::{Change, DIFF, args, parse_name_status, said};

type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub oid: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    /// Seconds since 1970.
    pub time: i64,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Search {
    #[default]
    None,
    Message(String),
    Author(String),
    Path(String),
    Hash(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefKind {
    Branch,
    Remote,
    Tag,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    /// `refs/heads/main`.
    pub full: String,
    /// `main`, `origin/main`, `v1`.
    pub name: String,
    pub kind: RefKind,
    /// The commit, also behind an annotated tag.
    pub oid: String,
    pub upstream: Option<String>,
    /// `>` ahead, `<` behind, `<>` both, `=` even; empty without upstream.
    pub track: String,
    /// The branch checked out here.
    pub head: bool,
    pub subject: String,
    /// When the tag was made, or the commit for everything else.
    pub time: i64,
    /// Tagger of an annotated tag, else the commit's author.
    pub author: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stash {
    /// `stash@{0}`; moves when stashes are added or dropped.
    pub selector: String,
    pub oid: String,
    /// The commit it was made on, the index, and untracked files if any.
    pub parents: Vec<String>,
    pub time: i64,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    pub name: String,
    /// For showing: credentials in the address are blanked.
    pub url: String,
    /// Only if pushing goes somewhere else.
    pub push_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reset {
    /// Keeps index and working tree.
    Soft,
    /// Keeps the working tree.
    Mixed,
    /// Throws uncommitted changes away.
    Hard,
    /// Like hard, but refuses to overwrite local changes.
    Keep,
}

/// NUL separated output as records of `N` fields.
pub(crate) fn fields<const N: usize>(output: &[u8]) -> impl Iterator<Item = [String; N]> {
    let mut parts = output
        .split(|&byte| byte == 0)
        .map(|part| String::from_utf8_lossy(part).into_owned());
    std::iter::from_fn(move || {
        let record: Vec<String> = parts.by_ref().take(N).collect();
        record.try_into().ok()
    })
}

/// Git would read a leading `-` as an option.
fn address(url: &str) -> Result<()> {
    if url.starts_with('-') {
        return Err("an address must not start with `-`".into());
    }
    Ok(())
}

fn words(list: &str) -> Vec<String> {
    list.split_whitespace().map(str::to_owned).collect()
}

/// The records of `log -z` in the format of [`Git::log`](crate::Git::log).
pub(crate) fn commits(output: &[u8]) -> Vec<Commit> {
    fields(output)
        .map(|[oid, parents, author, email, time, subject]| Commit {
            oid,
            parents: words(&parents),
            author,
            email,
            time: time.parse().unwrap_or_default(),
            subject,
        })
        .collect()
}

impl crate::Git {
    /// The newest `limit` commits reachable from `refs` (all refs if empty).
    pub fn log(
        &self,
        repo: &Path,
        refs: &[String],
        search: &Search,
        limit: usize,
    ) -> Result<Vec<Commit>> {
        let mut command = args(&[
            "--literal-pathspecs",
            "-c",
            "log.showSignature=false",
            "log",
            "--topo-order",
            "--no-decorate",
            "-z",
            "--format=%H%x00%P%x00%an%x00%ae%x00%at%x00%s",
        ]);
        command.push(format!("--max-count={limit}").into());
        if !self.select_commits(repo, refs, search, &mut command)? {
            return Ok(Vec::new());
        }
        Ok(commits(&self.checked(repo, &command)?.stdout))
    }

    /// How many commits [`Git::log`] would list without a limit.
    pub fn count_commits(&self, repo: &Path, refs: &[String], search: &Search) -> Result<usize> {
        let mut command = args(&["--literal-pathspecs", "rev-list", "--count"]);
        if !self.select_commits(repo, refs, search, &mut command)? {
            return Ok(0);
        }
        let output = self.checked(repo, &command)?;
        let count = String::from_utf8_lossy(&output.stdout);
        count
            .trim()
            .parse()
            .map_err(|_| "git counted no commits".into())
    }

    /// Adds which commits are meant; `false` if there can be none.
    fn select_commits(
        &self,
        repo: &Path,
        refs: &[String],
        search: &Search,
        command: &mut Vec<OsString>,
    ) -> Result<bool> {
        let born = self.resolve(repo, "HEAD")?.is_some();
        let mut revisions: Vec<OsString> = refs.iter().map(Into::into).collect();
        let mut path = None;
        match search {
            Search::None => {}
            Search::Message(text) => {
                command.extend(args(&["--regexp-ignore-case", "--fixed-strings"]));
                command.push(format!("--grep={text}").into());
            }
            Search::Author(text) => {
                command.extend(args(&["--regexp-ignore-case", "--fixed-strings"]));
                command.push(format!("--author={text}").into());
            }
            Search::Path(text) => path = Some(text),
            Search::Hash(text) => {
                let Some(oid) = self.resolve(repo, text)? else {
                    return Ok(false);
                };
                command.push("--no-walk".into());
                revisions = vec![oid.into()];
            }
        }
        if revisions.is_empty() {
            command.extend(args(&["--branches", "--remotes", "--tags"]));
            if born {
                revisions.push("HEAD".into());
            }
        }
        command.push("--end-of-options".into());
        command.extend(revisions);
        command.push("--".into());
        command.extend(path.map(OsString::from));
        Ok(true)
    }

    /// The commit `revision` names, if any.
    pub(crate) fn resolve(&self, repo: &Path, revision: &str) -> Result<Option<String>> {
        let mut command = args(&["rev-parse", "--verify", "-q", "--end-of-options"]);
        command.push(format!("{revision}^{{commit}}").into());
        let output = self.run(repo, &command, None)?;
        Ok(output
            .success
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned()))
    }

    pub fn references(&self, repo: &Path) -> Result<Vec<Reference>> {
        let output = self.checked(
            repo,
            &args(&[
                "for-each-ref",
                "--format=%(refname)%00%(objectname)%00%(*objectname)%00%(upstream:short)\
                 %00%(upstream:trackshort)%00%(HEAD)%00%(symref)%00%(contents:subject)%00%(creatordate:unix)\
                 %00%(authorname)%00%(taggername)%00",
                "refs/heads",
                "refs/remotes",
                "refs/tags",
            ]),
        )?;
        Ok(fields(&output.stdout)
            .filter_map(|record| {
                let [
                    full,
                    oid,
                    peeled,
                    upstream,
                    track,
                    head,
                    symref,
                    subject,
                    time,
                    author,
                    tagger,
                ] = record;
                // Records are separated by a newline after the last NUL.
                let full = full.trim_start_matches('\n').to_owned();
                let (kind, name) = if let Some(name) = full.strip_prefix("refs/heads/") {
                    (RefKind::Branch, name)
                } else if let Some(name) = full.strip_prefix("refs/remotes/") {
                    (RefKind::Remote, name)
                } else {
                    (RefKind::Tag, full.strip_prefix("refs/tags/")?)
                };
                // `origin/HEAD` only points at another one.
                if !symref.is_empty() {
                    return None;
                }
                Some(Reference {
                    name: name.to_owned(),
                    kind,
                    oid: if peeled.is_empty() { oid } else { peeled },
                    upstream: (!upstream.is_empty()).then_some(upstream),
                    track,
                    head: head == "*",
                    subject,
                    time: time.parse().unwrap_or_default(),
                    // An annotated tag names who tagged, anything else who wrote.
                    author: if tagger.is_empty() { author } else { tagger },
                    full,
                })
            })
            .collect())
    }

    pub fn stashes(&self, repo: &Path) -> Result<Vec<Stash>> {
        let output = self.checked(
            repo,
            &args(&[
                "-c",
                "log.showSignature=false",
                "stash",
                "list",
                "-z",
                "--format=%gd%x00%H%x00%P%x00%ct%x00%gs",
            ]),
        )?;
        Ok(fields(&output.stdout)
            .map(|[selector, oid, parents, time, message]| Stash {
                selector,
                oid,
                parents: words(&parents),
                time: time.parse().unwrap_or_default(),
                message,
            })
            .collect())
    }

    /// The whole message of a commit.
    pub fn message(&self, repo: &Path, revision: &str) -> Result<String> {
        let mut command = args(&[
            "-c",
            "log.showSignature=false",
            "log",
            "-1",
            "--format=%B",
            "--end-of-options",
        ]);
        command.push(revision.into());
        let output = self.checked(repo, &command)?;
        Ok(String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_owned())
    }

    /// Files that differ between `base` and `revision`; without a base, all of
    /// `revision` is new.
    pub fn revision_changes(
        &self,
        repo: &Path,
        base: Option<&str>,
        revision: &str,
    ) -> Result<Vec<Change>> {
        let mut command = args(&["diff-tree", "-r", "-z", "-M", "--name-status"]);
        command.extend(args(&["--no-commit-id", "--root", "--end-of-options"]));
        command.extend(base.map(OsString::from));
        command.push(revision.into());
        Ok(parse_name_status(&self.checked(repo, &command)?.stdout))
    }

    pub fn revision_diff(
        &self,
        repo: &Path,
        base: Option<&str>,
        revision: &str,
        change: &Change,
    ) -> Result<Vec<u8>> {
        let base = match base {
            Some(base) => base.to_owned(),
            // The empty tree, whatever hash the repository uses.
            None => {
                let command = args(&["hash-object", "-t", "tree", "--stdin"]);
                let output = self.run(repo, &command, Some(Vec::new()))?;
                String::from_utf8_lossy(&output.stdout).trim().to_owned()
            }
        };
        let mut command = args(&DIFF);
        command.extend(args(&["-M", "--end-of-options"]));
        command.extend([base.into(), revision.into(), "--".into()]);
        command.extend(change.original.iter().map(|path| path.clone().into()));
        command.push(change.path.clone().into());
        Ok(self.checked(repo, &command)?.stdout)
    }

    /// A git command that changes refs or the working tree.
    pub(crate) fn change(&self, repo: &Path, command: &[&str]) -> Result<String> {
        let _lock = self.lock(repo);
        let mut full = NO_RECURSE.to_vec();
        full.extend(command);
        said(
            self.remote(repo, &full)
                .map_err(|error| error.to_string())?,
        )
    }

    /// Refuses names git would not accept or would read as an option.
    fn valid(&self, repo: &Path, namespace: &str, name: &str) -> Result<()> {
        let command = args(&["check-ref-format", &format!("{namespace}/{name}")]);
        if name.starts_with('-') || !self.run(repo, &command, None)?.success {
            return Err(format!("invalid name: {name}"));
        }
        Ok(())
    }

    pub fn create_branch(
        &self,
        repo: &Path,
        name: &str,
        start: &str,
        switch: bool,
    ) -> Result<String> {
        self.valid(repo, "refs/heads", name)?;
        if switch {
            self.change(
                repo,
                &["switch", "--no-recurse-submodules", "-c", name, start],
            )
        } else {
            self.change(repo, &["branch", "--end-of-options", name, start])
        }
    }

    /// Leaves HEAD detached at `revision`.
    pub fn checkout_commit(&self, repo: &Path, revision: &str) -> Result<String> {
        self.change(
            repo,
            &[
                "switch",
                "--no-recurse-submodules",
                "--detach",
                "--end-of-options",
                revision,
            ],
        )
    }

    pub fn rename_branch(&self, repo: &Path, old: &str, new: &str) -> Result<String> {
        self.valid(repo, "refs/heads", new)?;
        self.change(repo, &["branch", "-m", "--end-of-options", old, new])
    }

    /// Without `force`, git refuses to lose unmerged commits.
    pub fn delete_branch(&self, repo: &Path, name: &str, force: bool) -> Result<String> {
        let flag = if force { "-D" } else { "-d" };
        self.change(repo, &["branch", flag, "--end-of-options", name])
    }

    pub fn set_upstream(&self, repo: &Path, branch: &str, upstream: &str) -> Result<String> {
        let upstream = format!("--set-upstream-to={upstream}");
        self.change(repo, &["branch", &upstream, "--end-of-options", branch])
    }

    /// Annotated if there is a message.
    pub fn create_tag(
        &self,
        repo: &Path,
        name: &str,
        revision: &str,
        message: &str,
    ) -> Result<String> {
        self.valid(repo, "refs/tags", name)?;
        let note = format!("--message={message}");
        let mut command = vec!["tag"];
        if !message.is_empty() {
            command.extend(["--cleanup=whitespace", "-a", &note]);
        }
        command.extend(["--end-of-options", name, revision]);
        self.change(repo, &command)
    }

    pub fn delete_tag(&self, repo: &Path, name: &str) -> Result<String> {
        self.change(repo, &["tag", "-d", "--end-of-options", name])
    }

    pub fn push_tag(&self, repo: &Path, name: &str) -> Result<String> {
        let remote = self.default_remote(repo)?;
        let refspec = format!("refs/tags/{name}");
        self.change(repo, &["push", &remote, &refspec])
    }

    pub fn stash_save(&self, repo: &Path, message: &str, untracked: bool) -> Result<String> {
        let message = format!("--message={message}");
        let mut command = vec!["stash", "push"];
        if untracked {
            command.push("--include-untracked");
        }
        if message != "--message=" {
            command.push(&message);
        }
        self.change(repo, &command)
    }

    pub fn reset(&self, repo: &Path, revision: &str, mode: Reset) -> Result<String> {
        let mode = match mode {
            Reset::Soft => "--soft",
            Reset::Mixed => "--mixed",
            Reset::Hard => "--hard",
            Reset::Keep => "--keep",
        };
        self.change(repo, &["reset", mode, "--end-of-options", revision])
    }

    /// Commits the opposite of `revision`; a merge is undone against its first
    /// parent. Conflicts are left to be resolved.
    pub fn revert(&self, repo: &Path, revision: &str, merge: bool) -> Result<String> {
        let mut command = vec!["revert", "--no-edit"];
        if merge {
            command.extend(["-m", "1"]);
        }
        command.extend(["--end-of-options", revision]);
        let done = self.change(repo, &command);
        self.end_if_empty(repo, crate::Operation::Revert, done)
    }

    pub fn remotes(&self, repo: &Path) -> Result<Vec<Remote>> {
        let text = |command: &[&str]| -> Result<String> {
            let output = self.checked(repo, &args(command))?;
            Ok(String::from_utf8_lossy(&output.stdout)
                .trim_end()
                .to_owned())
        };
        let remote = |name: &str| -> Result<Remote> {
            let url = text(&["remote", "get-url", "--end-of-options", name])?;
            let push = text(&["remote", "get-url", "--push", "--end-of-options", name])?;
            Ok(Remote {
                name: name.to_owned(),
                push_url: (push != url).then(|| redact(&push)),
                url: redact(&url),
            })
        };
        let names = text(&["remote"])?;
        thread::scope(|scope| {
            let remote = &remote;
            let read: Vec<_> = names
                .lines()
                .map(|name| scope.spawn(move || remote(name)))
                .collect();
            read.into_iter().map(joined).collect()
        })
    }

    pub fn add_remote(&self, repo: &Path, name: &str, url: &str) -> Result<String> {
        self.valid(repo, "refs/remotes", name)?;
        address(url)?;
        self.change(repo, &["remote", "add", "--end-of-options", name, url])
    }

    pub fn rename_remote(&self, repo: &Path, old: &str, new: &str) -> Result<String> {
        self.valid(repo, "refs/remotes", new)?;
        self.change(repo, &["remote", "rename", "--end-of-options", old, new])
    }

    pub fn set_remote_url(&self, repo: &Path, name: &str, url: &str) -> Result<String> {
        address(url)?;
        self.change(repo, &["remote", "set-url", "--end-of-options", name, url])
    }

    /// Also removes its remote-tracking branches.
    pub fn remove_remote(&self, repo: &Path, name: &str) -> Result<String> {
        self.change(repo, &["remote", "remove", "--end-of-options", name])
    }

    /// `verb` is `apply`, `pop` or `drop`.
    pub fn stash(&self, repo: &Path, verb: &str, stash: &Stash) -> Result<String> {
        // Someone may have stashed since the list was read.
        if self.resolve(repo, &stash.selector)?.as_deref() != Some(&stash.oid) {
            return Err("the stash list has changed; refresh and try again".into());
        }
        self.change(repo, &["stash", verb, &stash.selector])
    }
}
