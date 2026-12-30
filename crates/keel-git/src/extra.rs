//! Worktrees, submodules, blame, the history of one file, and cloning.

use crate::runner::LONG_TIMEOUT;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::history::Commit;
use crate::work::{Change, args, parse_name_status, said};

type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    pub head: String,
    /// `None` with a detached HEAD.
    pub branch: Option<String>,
    /// The reason given when locking, possibly empty.
    pub locked: Option<String>,
    /// Its folder is gone.
    pub prunable: bool,
    /// The repository itself, which cannot be removed.
    pub main: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmoduleState {
    /// Recorded, but not checked out.
    Missing,
    /// On another commit than recorded, or with changes of its own.
    Changed,
    Clean,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submodule {
    pub path: PathBuf,
    pub state: SubmoduleState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameLine {
    /// `None` for a line not committed yet.
    pub oid: Option<String>,
    pub author: String,
    pub time: i64,
    pub summary: String,
    pub text: String,
}

fn parse_worktrees(output: &[u8]) -> Vec<Worktree> {
    let mut list: Vec<Worktree> = Vec::new();
    for line in output.split(|&byte| byte == 0) {
        let line = String::from_utf8_lossy(line);
        let (key, value) = line.split_once(' ').unwrap_or((&line, ""));
        if key == "worktree" {
            list.push(Worktree {
                path: crate::normalize(Path::new(value)),
                main: list.is_empty(),
                ..Worktree::default()
            });
            continue;
        }
        let Some(tree) = list.last_mut() else {
            continue;
        };
        match key {
            "HEAD" => tree.head = value.to_owned(),
            "branch" => {
                tree.branch = Some(
                    value
                        .strip_prefix("refs/heads/")
                        .unwrap_or(value)
                        .to_owned(),
                );
            }
            "locked" => tree.locked = Some(value.to_owned()),
            "prunable" => tree.prunable = true,
            _ => {}
        }
    }
    list
}

fn parse_blame(output: &[u8]) -> Vec<BlameLine> {
    let mut known: std::collections::HashMap<String, (String, i64, String)> = Default::default();
    let mut lines = Vec::new();
    let mut oid = String::new();
    for line in output.split(|&byte| byte == b'\n') {
        if let Some(text) = line.strip_prefix(b"\t") {
            let (author, time, summary) = known.get(&oid).cloned().unwrap_or_default();
            lines.push(BlameLine {
                oid: (!oid.bytes().all(|b| b == b'0')).then(|| oid.clone()),
                author,
                time,
                summary,
                text: String::from_utf8_lossy(text)
                    .trim_end_matches('\r')
                    .to_owned(),
            });
            continue;
        }
        let line = String::from_utf8_lossy(line);
        let (key, value) = line.split_once(' ').unwrap_or((&line, ""));
        if key.len() >= 40 && key.bytes().all(|b| b.is_ascii_hexdigit()) {
            oid = key.to_owned();
            continue;
        }
        // Told only the first time a commit appears.
        let entry = known.entry(oid.clone()).or_default();
        match key {
            "author" => entry.0 = value.to_owned(),
            "author-time" => entry.1 = value.parse().unwrap_or_default(),
            "summary" => entry.2 = value.to_owned(),
            _ => {}
        }
    }
    lines
}

/// Where a project lists commits that only reformat.
pub const IGNORED_REVS: &str = ".git-blame-ignore-revs";

impl crate::Git {
    pub fn worktrees(&self, repo: &Path) -> Result<Vec<Worktree>> {
        let output = self.checked(repo, &args(&["worktree", "list", "--porcelain", "-z"]))?;
        Ok(parse_worktrees(&output.stdout))
    }

    /// Checks out `branch` in a new folder; `create` starts it at HEAD.
    pub fn add_worktree(
        &self,
        repo: &Path,
        path: &str,
        branch: &str,
        create: bool,
    ) -> Result<String> {
        if branch.starts_with('-') {
            return Err(format!("not a branch name: {branch}"));
        }
        let mut command = vec!["worktree", "add"];
        if create {
            command.extend(["-b", branch, "--", path]);
        } else {
            command.extend(["--", path, branch]);
        }
        self.change(repo, &command)
    }

    /// `force` also removes a worktree with changes, or a locked one.
    pub fn remove_worktree(&self, repo: &Path, path: &Path, force: bool) -> Result<String> {
        let path = path.to_string_lossy();
        let mut command = vec!["worktree", "remove"];
        if force {
            command.extend(["--force", "--force"]);
        }
        command.extend(["--", &path]);
        self.change(repo, &command)
    }

    pub fn lock_worktree(&self, repo: &Path, path: &Path, lock: bool) -> Result<String> {
        let path = path.to_string_lossy();
        let verb = if lock { "lock" } else { "unlock" };
        self.change(repo, &["worktree", verb, "--", &path])
    }

    pub fn prune_worktrees(&self, repo: &Path) -> Result<String> {
        self.change(repo, &["worktree", "prune"])
    }

    /// The submodules `.gitmodules` names. Costs nothing without that file.
    pub fn submodules(&self, repo: &Path) -> Result<Vec<Submodule>> {
        if !repo.join(".gitmodules").is_file() {
            return Ok(Vec::new());
        }
        let changed: Vec<PathBuf> = self.changes(repo)?.into_iter().map(|c| c.path).collect();
        self.submodules_among(repo, &changed)
    }

    /// [`Git::submodules`] for a caller that knows the changed paths already.
    pub(crate) fn submodules_among(
        &self,
        repo: &Path,
        changed: &[PathBuf],
    ) -> Result<Vec<Submodule>> {
        if !repo.join(".gitmodules").is_file() {
            return Ok(Vec::new());
        }
        let listed = self.run(
            repo,
            &args(&[
                "config",
                "-f",
                ".gitmodules",
                "-z",
                "--get-regexp",
                r"^submodule\..*\.path$",
            ]),
            None,
        )?;
        Ok(listed
            .stdout
            .split(|&byte| byte == 0)
            // `key\nvalue`
            .filter_map(|record| {
                let record = String::from_utf8_lossy(record);
                let path = PathBuf::from(record.split_once('\n')?.1);
                let state = if !repo.join(&path).join(".git").exists() {
                    SubmoduleState::Missing
                } else if changed.contains(&path) {
                    SubmoduleState::Changed
                } else {
                    SubmoduleState::Clean
                };
                Some(Submodule { path, state })
            })
            .collect())
    }

    /// Without a revision the file as it is in the working tree. The commits in
    /// [`IGNORED_REVS`] are looked past; `true` says that they were.
    pub fn blame(
        &self,
        repo: &Path,
        path: &Path,
        revision: Option<&str>,
    ) -> Result<(Vec<BlameLine>, bool)> {
        let mut command = args(&[
            "--literal-pathspecs",
            "-c",
            "core.fsmonitor=false",
            "blame",
            "--porcelain",
            "--no-textconv",
        ]);
        command.extend(revision.map(OsString::from));
        command.push("--".into());
        command.push(path.into());
        let before_end = command.len() - 2 - usize::from(revision.is_some());
        let read = |command: &[OsString]| {
            self.guarded(repo, command, None)
                .map_err(|error| error.to_string())
        };
        if repo.join(IGNORED_REVS).is_file() {
            let mut ignoring = command.clone();
            ignoring.insert(
                before_end,
                format!("--ignore-revs-file={IGNORED_REVS}").into(),
            );
            let output = read(&ignoring)?;
            // A broken list must not take blame away: go on without it.
            if output.success {
                return Ok((parse_blame(&output.stdout), true));
            }
            // Newer git reads the list by itself; an empty name clears that.
            command.insert(before_end, "--ignore-revs-file=".into());
        }
        let output = read(&command)?;
        if !output.success {
            return Err(output.stderr);
        }
        Ok((parse_blame(&output.stdout), false))
    }

    /// The commits that touched the file, newest first, following renames; each
    /// with what it did to the file under the name it had then. From `HEAD`, or
    /// from `rev`.
    pub fn file_history(
        &self,
        repo: &Path,
        path: &Path,
        rev: Option<&str>,
        limit: usize,
    ) -> Result<Vec<(Commit, Change)>> {
        if rev.is_some_and(|rev| rev.is_empty() || rev.starts_with('-')) {
            return Err("invalid revision".into());
        }
        let mut command = args(&[
            "--literal-pathspecs",
            "-c",
            "log.showSignature=false",
            "log",
            "--follow",
            "--diff-merges=first-parent",
            "--name-status",
            "-z",
            "--format=%x01%H%x00%P%x00%an%x00%ae%x00%at%x00%s",
        ]);
        command.push(format!("--max-count={limit}").into());
        command.extend(rev.map(Into::into));
        command.push("--".into());
        command.push(path.into());
        let output = self.checked(repo, &command)?.stdout;
        Ok(output
            .split(|&byte| byte == 1)
            .filter_map(|record| {
                let mut fields = record.splitn(7, |&byte| byte == 0);
                let mut text = || {
                    fields
                        .next()
                        .map(|field| String::from_utf8_lossy(field).into_owned())
                };
                let commit = Commit {
                    oid: text()?,
                    parents: text()?.split_whitespace().map(str::to_owned).collect(),
                    author: text()?,
                    email: text()?,
                    time: text()?.parse().unwrap_or_default(),
                    subject: text()?,
                };
                let rest = fields.next()?;
                let start = rest.iter().position(|&byte| byte != b'\n')?;
                let change = parse_name_status(rest.get(start..)?).into_iter().next()?;
                Some((commit, change))
            })
            .collect())
    }

    /// Makes a folder a repository; files in it stay as they are.
    pub fn init_repository(&self, folder: &Path) -> Result<PathBuf> {
        said(
            self.local(folder, &["init"])
                .map_err(|error| error.to_string())?,
        )?;
        Ok(crate::normalize(folder))
    }

    /// Clones into `parent/name`, which must not exist yet.
    pub fn clone_repository(&self, url: &str, parent: &Path, name: &str) -> Result<PathBuf> {
        self.clone_into(url, None, parent, name)
    }

    /// Like [`Self::clone_repository`], but only `tag`, checked out. A branch of
    /// that name is not taken.
    pub fn clone_at_tag(&self, url: &str, tag: &str, parent: &Path, name: &str) -> Result<PathBuf> {
        if tag.is_empty() || tag.starts_with('-') {
            return Err(format!("not a tag: {tag}"));
        }
        self.clone_into(url, Some(tag), parent, name)
    }

    /// The newest tag of the repository at `url`, by version order, among those
    /// with the same part before the last `/` as `like`: a repository may
    /// release several things, such as `protocol/v1.0.0` and `v1.0.0`.
    pub fn latest_tag(&self, url: &str, like: &str) -> Result<Option<String>> {
        if url.is_empty() || url.starts_with('-') {
            return Err("an address is needed".into());
        }
        let args = [
            "ls-remote",
            "--tags",
            "--refs",
            "--sort=-v:refname",
            "--",
            url,
        ];
        let output = self
            .remote_with(&std::env::temp_dir(), &args, None, &[], LONG_TIMEOUT)
            .map_err(|error| error.to_string())?;
        let text = said(output)?;
        let prefix = |tag: &str| tag.rsplit_once('/').map(|(prefix, _)| prefix.to_owned());
        Ok(text
            .lines()
            .filter_map(|line| line.split_once("refs/tags/"))
            .map(|(_, tag)| tag.trim())
            .find(|tag| prefix(tag) == prefix(like))
            .map(str::to_owned))
    }

    fn clone_into(
        &self,
        url: &str,
        tag: Option<&str>,
        parent: &Path,
        name: &str,
    ) -> Result<PathBuf> {
        if url.is_empty() || name.is_empty() {
            return Err("an address and a folder name are needed".into());
        }
        let target = parent.join(name);
        if target.exists() {
            return Err(format!("{} already exists", target.display()));
        }
        let mut args = vec!["clone"];
        if let Some(tag) = tag {
            args.extend(["--depth", "1", "--branch", tag]);
        }
        args.extend(["--", url, name]);
        let output = self
            .remote_with(parent, &args, None, &[], LONG_TIMEOUT)
            .map_err(|error| error.to_string());
        let mut result = output.and_then(said);
        if let (Ok(_), Some(tag)) = (&result, tag) {
            // `--branch` also takes branches.
            let reference = format!("refs/tags/{tag}");
            let found = self.local(&target, &["rev-parse", "--verify", "--quiet", &reference]);
            if !matches!(found, Ok(output) if output.success) {
                result = Err(format!("{tag} is not a tag"));
            }
        }
        if result.is_err() {
            // A stopped clone does not clean up after itself.
            let _ = std::fs::remove_dir_all(&target);
        }
        result.map(|_| crate::normalize(&target))
    }

    /// A bare clone without file contents (`--filter=blob:none`) into `target`,
    /// which must not exist yet: the read-only cache behind a remote repository.
    /// Blobs are fetched on demand when a diff or file is opened. With `lean` the
    /// directory listings are left out too (`tree:0`): far less to download, but
    /// file history, blame and a commit's files then fetch trees as they go.
    pub fn clone_bare_cache(&self, url: &str, target: &Path, lean: bool) -> Result<PathBuf> {
        if url.is_empty() || url.starts_with('-') {
            return Err("an address is needed".into());
        }
        if target.exists() {
            return Err(format!("{} already exists", target.display()));
        }
        let (Some(parent), Some(name)) = (target.parent(), target.file_name()) else {
            return Err("no folder to clone into".into());
        };
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        let name = name.to_string_lossy();
        let result = self
            .remote_with(
                parent,
                &[
                    "clone",
                    "--bare",
                    if lean {
                        "--filter=tree:0"
                    } else {
                        "--filter=blob:none"
                    },
                    "--",
                    url,
                    &name,
                ],
                None,
                &[],
                LONG_TIMEOUT,
            )
            .map_err(|error| error.to_string())
            .and_then(said);
        if result.is_err() {
            let _ = std::fs::remove_dir_all(target);
        }
        result.map(|_| crate::normalize(target))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_blame_with_repeats_and_uncommitted_lines() {
        let a = "a".repeat(40);
        let zero = "0".repeat(40);
        let output = format!(
            "{a} 1 1 1\nauthor Ann\nauthor-time 5\nsummary first\nfilename f\n\tone\r\n\
             {zero} 2 2 1\nauthor Not Committed Yet\nfilename f\n\ttwo\n\
             {a} 2 3 1\n\t"
        );
        let mut bytes = output.into_bytes();
        bytes.extend_from_slice(b"thr\xffee\n");
        let lines = parse_blame(&bytes);
        assert_eq!(lines.len(), 3);
        assert_eq!(
            (lines[0].author.as_str(), lines[0].text.as_str()),
            ("Ann", "one")
        );
        assert_eq!(lines[1].oid, None);
        assert_eq!(lines[2].summary, "first");
        assert_eq!(lines[2].text, "thr\u{fffd}ee");
    }
}

#[cfg(test)]
mod fuzz {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn listings_never_panic(output in proptest::collection::vec(proptest::sample::select(vec!["worktree ", "HEAD ", "branch ", "author ", "author-time ", "0000000000000000000000000000000000000000", " ", "\t", "\n", "\0", "é"]), 0..40).prop_map(|p: Vec<&str>| p.concat().into_bytes())) {
            parse_worktrees(&output);
            parse_blame(&output);
        }
    }
}
