//! Looking back and around: the reflog, finished branches, text search, recent
//! commits and sparse checkouts.

use std::collections::{BTreeSet, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::actions::NO_RECURSE;
use crate::history::{Commit, commits, fields};
use crate::work::{args, os_path, said};

type Result<T> = std::result::Result<T, String>;

/// Matches kept of one repository.
pub const MAX_MATCHES: usize = 200;
/// Recent commits read of one repository.
pub const MAX_RECENT: usize = 1000;

/// One move of `HEAD`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReflogEntry {
    pub oid: String,
    /// `reset: moving to HEAD~1`.
    pub action: String,
    /// When `HEAD` moved, in seconds since 1970.
    pub time: i64,
    pub subject: String,
}

/// A local branch that has nothing left to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    pub name: String,
    pub oid: String,
    /// All its commits are in the default branch, so deleting it loses none.
    pub merged: bool,
    /// The branch it tracked is not there any more.
    pub gone: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub path: PathBuf,
    pub line: usize,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SparseFile {
    pub path: PathBuf,
    /// Checked out, or to be.
    pub wanted: bool,
}

impl crate::Git {
    /// Where `HEAD` has been, newest first.
    pub fn reflog(&self, repo: &Path, limit: usize) -> Result<Vec<ReflogEntry>> {
        if self.resolve(repo, "HEAD")?.is_none() {
            return Ok(Vec::new());
        }
        let mut command = args(&[
            "-c",
            "log.showSignature=false",
            "log",
            "-g",
            "-z",
            "--date=unix",
            "--format=%H%x00%gd%x00%gs%x00%s",
        ]);
        command.push(format!("--max-count={limit}").into());
        command.push("HEAD".into());
        command.push("--".into());
        let output = self.checked(repo, &command)?;
        Ok(fields(&output.stdout)
            .map(|[oid, selector, action, subject]| ReflogEntry {
                oid,
                // `HEAD@{1700000000}`
                time: selector
                    .rsplit_once('{')
                    .and_then(|(_, time)| time.trim_end_matches('}').parse().ok())
                    .unwrap_or_default(),
                action,
                subject,
            })
            .collect())
    }

    /// The remote's default branch, else `main` or `master`.
    fn default_branch(&self, repo: &Path) -> Result<Option<String>> {
        if let Ok(remote) = self.default_remote(repo) {
            let head = format!("refs/remotes/{remote}/HEAD");
            let output = self.run(repo, &args(&["symbolic-ref", "-q", &head]), None)?;
            let target = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if output.success && self.resolve(repo, &target)?.is_some() {
                return Ok(Some(target));
            }
        }
        for name in ["refs/heads/main", "refs/heads/master"] {
            if self.resolve(repo, name)?.is_some() {
                return Ok(Some(name.to_owned()));
            }
        }
        Ok(None)
    }

    fn lines(&self, repo: &Path, command: &[&str]) -> Result<Vec<String>> {
        let output = self.checked(repo, &args(command))?;
        Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::to_owned)
            .collect())
    }

    /// Local branches that are merged or whose upstream is gone. Never one that
    /// is checked out, `main`, `master` or the default branch.
    pub fn finished_branches(&self, repo: &Path) -> Result<Vec<Finished>> {
        let base = self.default_branch(repo)?;
        let merged = match &base {
            Some(base) => self.lines(
                repo,
                &[
                    "for-each-ref",
                    &format!("--merged={base}"),
                    "--format=%(refname)",
                    "refs/heads",
                ],
            )?,
            None => Vec::new(),
        };
        let all = self.lines(
            repo,
            &[
                "for-each-ref",
                "--format=%(refname)",
                "refs/heads",
                "refs/remotes",
            ],
        )?;
        let output = self.checked(
            repo,
            &args(&[
                "for-each-ref",
                "--format=%(refname)%00%(objectname)%00%(HEAD)%00%(worktreepath)%00%(upstream)%00",
                "refs/heads",
            ]),
        )?;
        // `main` of `refs/remotes/origin/main`.
        let default = base.as_deref().and_then(|base| base.rsplit('/').next());
        Ok(fields(&output.stdout)
            .filter_map(|[full, oid, head, worktree, upstream]| {
                let full = full.trim_start_matches('\n');
                let name = full.strip_prefix("refs/heads/")?;
                let kept = head == "*"
                    || !worktree.is_empty()
                    || ["main", "master"].contains(&name)
                    || Some(name) == default;
                let finished = Finished {
                    name: name.to_owned(),
                    merged: merged.iter().any(|other| other == full),
                    gone: !upstream.is_empty() && !all.contains(&upstream),
                    oid,
                };
                (!kept && (finished.merged || finished.gone)).then_some(finished)
            })
            .collect())
    }

    /// Deletes a branch as it was listed: one that has moved since, or is no
    /// longer merged, is left alone.
    pub fn delete_finished(&self, repo: &Path, branch: &Finished) -> Result<String> {
        let _lock = self.lock(repo);
        if !self.finished_branches(repo)?.contains(branch) {
            return Err(format!("{}: changed, not deleted", branch.name));
        }
        let command = args(&["branch", "-D", "--end-of-options", &branch.name]);
        let output = self.checked(repo, &command)?;
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    /// Lines containing `text`, ignoring case, in tracked and new files.
    // shortcut: all of git's output is read before it is capped; stream it if
    // short words in large repositories run into the time limit.
    pub fn grep(&self, repo: &Path, text: &str) -> Result<Vec<Match>> {
        let mut command = args(&[
            "-c",
            "core.fsmonitor=false",
            "--no-optional-locks",
            "grep",
            "-z",
            "-n",
            "-I",
            "-i",
            "--fixed-strings",
            "--untracked",
            "--no-textconv",
            "--no-recurse-submodules",
            "--no-color",
            "--max-count=50",
            "-e",
        ]);
        command.push(OsString::from(text));
        let output = self.run(repo, &command, None)?;
        // Without a match git fails, silently.
        if !output.success && !output.stderr.trim().is_empty() {
            return Err(output.stderr);
        }
        Ok(parse_grep(&output.stdout))
    }

    /// The commits of all branches since `days` ago, newest first.
    pub fn recent(&self, repo: &Path, days: u32) -> Result<Vec<Commit>> {
        let mut command = args(&[
            "-c",
            "log.showSignature=false",
            "log",
            "--branches",
            "--remotes",
            "--no-decorate",
            "-z",
            "--format=%H%x00%P%x00%an%x00%ae%x00%at%x00%s",
        ]);
        command.push(format!("--since={days}.days.ago").into());
        command.push(format!("--max-count={MAX_RECENT}").into());
        command.push("--".into());
        Ok(commits(&self.checked(repo, &command)?.stdout))
    }

    /// The folders checked out; `None` if all of them are.
    pub fn sparse_folders(&self, repo: &Path) -> Result<Option<Vec<String>>> {
        let command = args(&["config", "--bool", "--get", "core.sparseCheckout"]);
        let output = self.run(repo, &command, None)?;
        if String::from_utf8_lossy(&output.stdout).trim() != "true" {
            return Ok(None);
        }
        self.lines(repo, &["sparse-checkout", "list"]).map(Some)
    }

    /// Every tracked file, and whether it is checked out.
    pub fn sparse_files(&self, repo: &Path) -> Result<Vec<SparseFile>> {
        let output = self.checked(
            repo,
            &args(&[
                "-c",
                "core.fsmonitor=false",
                "--no-optional-locks",
                "ls-files",
                "-z",
                "-t",
                "--cached",
            ]),
        )?;
        let mut files: Vec<SparseFile> = output
            .stdout
            .split(|&byte| byte == 0)
            .filter_map(|name| {
                let (tag, path) = name.split_at_checked(2)?;
                Some(SparseFile {
                    path: os_path(path),
                    wanted: tag != b"S ",
                })
            })
            .collect();
        // A conflicted file is listed once per side.
        files.dedup();
        Ok(files)
    }

    /// Checks out the files marked, of all that [`Git::sparse_files`] listed.
    pub fn set_sparse(&self, repo: &Path, files: &[SparseFile]) -> Result<String> {
        if files.iter().all(|file| file.wanted) {
            return self.change(repo, &["sparse-checkout", "disable"]);
        }
        let (cone, patterns) = sparse_patterns(files)?;
        let mode = if cone { "--cone" } else { "--no-cone" };
        let mut command = NO_RECURSE.to_vec();
        command.extend(["sparse-checkout", "set", mode, "--stdin"]);
        let input: String = patterns.iter().map(|line| format!("{line}\n")).collect();
        let _lock = self.lock(repo);
        said(
            self.remote_with(
                repo,
                &command,
                Some(input.into_bytes()),
                &[],
                self.network_timeout(),
            )
            .map_err(|error| error.to_string())?,
        )
    }
}

/// What to tell `sparse-checkout set`: folders in cone mode where that means
/// exactly the files marked (it keeps the files beside and above a chosen
/// folder), else one pattern for each whole folder and single file.
fn sparse_patterns(files: &[SparseFile]) -> Result<(bool, Vec<String>)> {
    // Git's own separator, on every platform.
    let mut names = Vec::new();
    for SparseFile { path, wanted } in files {
        let name = path
            .to_str()
            .filter(|name| !name.contains('\n'))
            .ok_or_else(|| format!("cannot select {}", path.display()))?;
        names.push((name, *wanted));
    }
    let folders = |name| std::iter::successors(parent(name), |folder| parent(folder));
    // Folders with a file that is left out.
    let partly: HashSet<&str> = names
        .iter()
        .filter(|(_, wanted)| !wanted)
        .flat_map(|&(name, _)| folders(name))
        .collect();
    let mut whole = BTreeSet::new();
    let mut single = Vec::new();
    for &(name, wanted) in &names {
        if wanted {
            // The outermost folder that is wanted as a whole.
            match folders(name).filter(|f| !partly.contains(f)).last() {
                Some(folder) => {
                    whole.insert(folder);
                }
                None => single.push(name),
            }
        }
    }
    let above: HashSet<&str> = whole.iter().flat_map(|folder| folders(folder)).collect();
    let cone = !whole.iter().any(|folder| folder.starts_with('"'))
        && names.iter().all(|&(name, wanted)| {
            let kept = match parent(name) {
                None => true,
                Some(beside) => above.contains(beside) || folders(name).any(|f| whole.contains(f)),
            };
            kept == wanted
        });
    let patterns = if cone {
        whole.into_iter().map(str::to_owned).collect()
    } else {
        let folders = whole.into_iter().map(|f| format!("/{}/", literal(f)));
        folders
            .chain(single.into_iter().map(|f| format!("/{}", literal(f))))
            .collect()
    };
    Ok((cone, patterns))
}

fn parent(name: &str) -> Option<&str> {
    name.rsplit_once('/').map(|(folder, _)| folder)
}

/// A name as a pattern that means only itself.
fn literal(name: &str) -> String {
    let mut pattern = String::new();
    for letter in name.chars() {
        if matches!(letter, '\\' | '*' | '?' | '[') {
            pattern.push('\\');
        }
        pattern.push(letter);
    }
    // Trailing spaces are dropped unless each is escaped.
    let kept = pattern.trim_end_matches(' ').len();
    let spaces = pattern.len() - kept;
    pattern.truncate(kept);
    pattern + &"\\ ".repeat(spaces)
}

/// `path NUL line NUL text LF`, as `grep -z -n` writes it.
fn parse_grep(mut output: &[u8]) -> Vec<Match> {
    let mut until = |end: u8| {
        let mut parts = output.splitn(2, |&byte| byte == end);
        let part = parts.next()?;
        output = parts.next()?;
        Some(part)
    };
    let mut matches = Vec::new();
    while matches.len() < MAX_MATCHES {
        let (Some(path), Some(line), Some(text)) = (until(0), until(0), until(b'\n')) else {
            break;
        };
        matches.push(Match {
            path: os_path(path),
            line: String::from_utf8_lossy(line).parse().unwrap_or_default(),
            // A minified file has lines of megabytes.
            text: String::from_utf8_lossy(text)
                .trim()
                .chars()
                .take(300)
                .collect(),
        });
    }
    matches
}
