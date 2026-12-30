//! What one does inside a single repository: look at changes, stage, commit,
//! push, and read file contents.

use crate::runner::LOCAL_TIMEOUT;
use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use crate::patch;
use crate::runner::{Git, GitOutput};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Untracked,
    Conflicted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: PathBuf,
    /// Set for renames and copies.
    pub original: Option<PathBuf>,
    pub staged: Option<Kind>,
    /// Untracked and conflicted files count as unstaged.
    pub unstaged: Option<Kind>,
    pub submodule: bool,
}

/// Which of the two differences of a changed file is meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Area {
    /// Index against HEAD.
    Staged,
    /// Working tree against index.
    Unstaged,
}

/// What to do with selected lines of a diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Apply {
    Stage,
    Unstage,
    Discard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Saved {
    Written,
    /// The file is no longer what was read; nothing was written.
    ChangedOnDisk,
}

/// Contents beyond this are not loaded.
// shortcut: whole file in memory; read in windows if larger files matter.
pub const MAX_CONTENT: usize = 64 * 1024 * 1024;

type Result<T> = std::result::Result<T, String>;

pub(crate) fn os_path(bytes: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(OsStr::from_bytes(bytes))
    }
    #[cfg(not(unix))]
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

fn kind(letter: u8) -> Option<Kind> {
    Some(match letter {
        b'A' => Kind::Added,
        b'M' => Kind::Modified,
        b'D' => Kind::Deleted,
        b'R' => Kind::Renamed,
        b'C' => Kind::Copied,
        b'T' => Kind::TypeChanged,
        _ => return None,
    })
}

/// `status --porcelain=v2 -z`.
pub(crate) fn parse_changes(output: &[u8]) -> Vec<Change> {
    let mut fields = output.split(|&byte| byte == 0);
    let mut changes = Vec::new();
    while let Some(field) = fields.next() {
        // Number of space separated columns before the path.
        let Some(&marker) = field.first() else {
            continue;
        };
        let columns = match marker {
            b'1' => 8,
            b'2' => 9,
            b'u' => 10,
            b'?' => 1,
            _ => continue,
        };
        let mut parts = field.splitn(columns + 1, |&byte| byte == b' ');
        let head: Vec<&[u8]> = parts.by_ref().take(columns).collect();
        let Some(path) = parts.next() else { continue };
        let mut change = Change {
            path: os_path(path),
            original: None,
            staged: None,
            unstaged: None,
            submodule: head.get(2).is_some_and(|sub| sub.first() == Some(&b'S')),
        };
        match marker {
            b'?' => change.unstaged = Some(Kind::Untracked),
            b'u' => change.unstaged = Some(Kind::Conflicted),
            _ => {
                let states = head.get(1).copied().unwrap_or_default();
                change.staged = states.first().copied().and_then(kind);
                change.unstaged = states.get(1).copied().and_then(kind);
                if marker == b'2' {
                    change.original = fields.next().map(os_path);
                }
            }
        }
        changes.push(change);
    }
    changes
}

/// `diff-tree --name-status -z`: a letter, then one or two paths.
pub(crate) fn parse_name_status(output: &[u8]) -> Vec<Change> {
    let mut fields = output.split(|&byte| byte == 0);
    let mut changes = Vec::new();
    while let (Some(status), Some(first)) = (fields.next(), fields.next()) {
        let kind = status.first().copied().and_then(kind);
        let (path, original) = match kind {
            Some(Kind::Renamed | Kind::Copied) => match fields.next() {
                Some(second) => (os_path(second), Some(os_path(first))),
                None => break,
            },
            _ => (os_path(first), None),
        };
        changes.push(Change {
            path,
            original,
            staged: kind,
            unstaged: None,
            submodule: false,
        });
    }
    changes
}

/// Arguments that make `diff` output independent of the user's settings.
pub(crate) const DIFF: [&str; 11] = [
    "-c",
    "core.quotepath=false",
    "-c",
    "core.fsmonitor=false",
    "diff",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    // `git apply` reads these patches: `diff.noprefix` and `diff.context` must
    // not reach them.
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "-U3",
];

impl Git {
    pub fn changes(&self, repo: &Path) -> Result<Vec<Change>> {
        let output = self
            .read_status(repo, &["--untracked-files=all"])
            .map_err(|error| error.to_string())??;
        Ok(parse_changes(&output))
    }

    /// Every file of the working tree that is tracked or not ignored.
    pub fn files(&self, repo: &Path) -> Result<Vec<PathBuf>> {
        let output = self.checked(
            repo,
            &args(&[
                "-c",
                "core.fsmonitor=false",
                "--no-optional-locks",
                "ls-files",
                "-z",
                // Tags each name, to leave out what a sparse checkout skips.
                "-t",
                "--cached",
                "--others",
                "--exclude-standard",
            ]),
        )?;
        let mut files: Vec<PathBuf> = output
            .stdout
            .split(|&byte| byte == 0)
            .filter_map(|name| {
                let (tag, path) = name.split_at_checked(2)?;
                let path = os_path(path);
                // `S`: left out by a sparse checkout, or only marked to be
                // left alone by git and then still there.
                (tag != b"S " || repo.join(&path).exists()).then_some(path)
            })
            .collect();
        // A conflicted file is listed once per side.
        files.sort();
        files.dedup();
        Ok(files)
    }

    /// The patch of one file, as git wrote it.
    pub fn diff(&self, repo: &Path, change: &Change, area: Area) -> Result<Vec<u8>> {
        let env = self.reading_env(repo).map_err(|error| error.to_string())?;
        self.diff_with(repo, change, area, &env)
    }

    /// [`Git::diff`] for a caller that has the filters switched off already.
    pub(crate) fn diff_with(
        &self,
        repo: &Path,
        change: &Change,
        area: Area,
        env: &[(String, String)],
    ) -> Result<Vec<u8>> {
        let mut command = args(&["--no-optional-locks"]);
        command.extend(args(&DIFF));
        let untracked = change.unstaged == Some(Kind::Untracked);
        match area {
            _ if untracked => command.extend(args(&["--no-index", "--", "/dev/null"])),
            Area::Staged => {
                command.extend(args(&["--cached", "-M", "--"]));
                command.extend(change.original.iter().map(|path| path.clone().into()));
            }
            Area::Unstaged => command.push("--".into()),
        }
        command.push(change.path.clone().into());
        let output = self
            .local_with(repo, &command, None, env, LOCAL_TIMEOUT)
            .map_err(|error| error.to_string())?;
        // `--no-index` reports "there are differences" with exit code 1.
        if output.success || (untracked && !output.stdout.is_empty()) {
            Ok(output.stdout)
        } else {
            Err(output.stderr)
        }
    }

    pub fn stage(&self, repo: &Path, changes: &[Change]) -> Result<()> {
        let _lock = self.lock(repo);
        self.with_paths(repo, &["add", "-A"], changes, false)
    }

    pub fn unstage(&self, repo: &Path, changes: &[Change]) -> Result<()> {
        let _lock = self.lock(repo);
        // Without a first commit there is nothing to restore from.
        let born = self
            .run(repo, &args(&["rev-parse", "--verify", "-q", "HEAD"]), None)?
            .success;
        let command: &[&str] = if born {
            &["restore", "--staged"]
        } else {
            &["rm", "--cached", "-r", "-f", "-q"]
        };
        self.with_paths(repo, command, changes, true)
    }

    /// Throws away the unstaged changes of the files. Cannot be undone.
    pub fn discard(&self, repo: &Path, changes: &[Change]) -> Result<()> {
        let _lock = self.lock(repo);
        let (untracked, tracked): (Vec<_>, Vec<_>) = changes
            .iter()
            .cloned()
            .partition(|change| change.unstaged == Some(Kind::Untracked));
        if !tracked.is_empty() {
            self.with_paths(repo, &["restore", "--worktree"], &tracked, false)?;
        }
        if !untracked.is_empty() {
            self.with_paths(repo, &["clean", "-f", "-q"], &untracked, false)?;
        }
        Ok(())
    }

    fn with_paths(
        &self,
        repo: &Path,
        command: &[&str],
        changes: &[Change],
        originals: bool,
    ) -> Result<()> {
        let paths: Vec<&PathBuf> = changes
            .iter()
            .flat_map(|change| {
                let original = change.original.as_ref().filter(|_| originals);
                [Some(&change.path), original].into_iter().flatten()
            })
            .collect();
        if paths.is_empty() {
            return Ok(());
        }
        // Paths are taken literally, not as patterns.
        let mut full = args(&["--literal-pathspecs"]);
        full.extend(args(command));
        // A command line is too short for many files, on Windows after a few
        // hundred. `clean` cannot read them from stdin, so it gets them in turns.
        if command.first() == Some(&"clean") {
            full.push("--".into());
            for chunk in paths.chunks(100) {
                let mut full = full.clone();
                full.extend(chunk.iter().map(|path| path.as_os_str().to_owned()));
                self.filtering(repo, &full, None)?;
            }
            return Ok(());
        }
        full.extend(args(&["--pathspec-from-file=-", "--pathspec-file-nul"]));
        let mut input = Vec::new();
        for path in paths {
            input.extend_from_slice(path.as_os_str().as_encoded_bytes());
            input.push(0);
        }
        self.filtering(repo, &full, Some(input)).map(drop)
    }

    /// Like [`Git::checked`], for what runs the filters of the repository, such
    /// as git-lfs, which take long on large files.
    pub(crate) fn filtering(
        &self,
        repo: &Path,
        args: &[OsString],
        input: Option<Vec<u8>>,
    ) -> Result<GitOutput> {
        let output = self
            .local_with(repo, args, input, &[], self.network_timeout())
            .map_err(|error| error.to_string())?;
        if output.success {
            Ok(output)
        } else {
            Err(output.stderr)
        }
    }

    /// Stages, unstages or discards only the lines `selected` accepts.
    /// `diff` is what [`Git::diff`] returned for the matching area.
    pub fn apply_lines(
        &self,
        repo: &Path,
        diff: &[u8],
        action: Apply,
        selected: impl Fn(patch::Line) -> bool,
    ) -> Result<()> {
        let reverse = action != Apply::Stage;
        let Some(patch) = patch::select(diff, reverse, selected) else {
            return Ok(());
        };
        // The diff of such a file is unfiltered; its lines must not be applied.
        let numstat = self.run(
            repo,
            &args(&["apply", "--numstat", "-z", "-"]),
            Some(patch.clone()),
        )?;
        let numstat = String::from_utf8_lossy(&numstat.stdout);
        if let Some(path) = numstat.trim_end_matches('\0').splitn(3, '\t').nth(2)
            && self
                .filter_disabled(repo, path)
                .map_err(|error| error.to_string())?
        {
            return Err(
                "this file uses a filter that Keel does not run; only the whole file".into(),
            );
        }
        let _lock = self.lock(repo);
        let mut command = args(&["apply", "--recount", "--whitespace=nowarn"]);
        if action != Apply::Discard {
            command.push("--cached".into());
        }
        if reverse {
            command.push("--reverse".into());
        }
        command.push("-".into());
        let output = self.run(repo, &command, Some(patch))?;
        output.success.then_some(()).ok_or(output.stderr)
    }

    /// Hooks and signing run as in a terminal.
    pub fn commit(&self, repo: &Path, message: &str, amend: bool, signoff: bool) -> Result<String> {
        let _lock = self.lock(repo);
        // `strip` would drop every line starting with `#`, such as `#42`.
        let mut command = vec!["commit", "-F", "-", "--cleanup=whitespace"];
        if amend {
            command.push("--amend");
        }
        if signoff {
            command.push("--signoff");
        }
        let output = self
            .remote_with(
                repo,
                &command,
                Some(message.as_bytes().to_vec()),
                &[],
                self.network_timeout(),
            )
            .map_err(|error| error.to_string())?;
        said(output)
    }

    /// Message of the last commit, to start an amend with.
    pub fn last_message(&self, repo: &Path) -> Result<String> {
        self.message(repo, "HEAD")
    }

    /// Pushes the current branch, setting the upstream if it has none.
    pub fn push(&self, repo: &Path, force: bool) -> Result<String> {
        let _lock = self.lock(repo);
        let status = self.status(repo).map_err(|error| error.to_string())??;
        let mut command = vec!["push"];
        if force {
            // Never a plain `--force`.
            // The second flag also refuses what was fetched but never taken in.
            command.extend(["--force-with-lease", "--force-if-includes"]);
        }
        let remote;
        if status.upstream.is_none() {
            let crate::Head::Branch(_) = status.head else {
                return Err("detached HEAD".into());
            };
            remote = self.default_remote(repo)?;
            command.extend(["-u", &remote, "HEAD"]);
        }
        let output = self
            .remote(repo, &command)
            .map_err(|error| error.to_string())?;
        said(output)
    }

    /// Whether the remote has commits the current branch does not, asked
    /// after a push was refused. `false` if that cannot be found out.
    pub fn is_behind(&self, repo: &Path) -> bool {
        let _lock = self.lock(repo);
        let fetch = ["fetch", "--no-recurse-submodules"];
        self.remote(repo, &fetch).is_ok_and(|output| output.success)
            && self.status(repo).is_ok_and(|status| {
                status.is_ok_and(|status| status.ahead_behind.is_some_and(|(_, n)| n > 0))
            })
    }

    /// The only remote, or `origin`.
    pub(crate) fn default_remote(&self, repo: &Path) -> Result<String> {
        let output = self.checked(repo, &args(&["remote"]))?;
        let remotes = String::from_utf8_lossy(&output.stdout).into_owned();
        let remotes: Vec<&str> = remotes.lines().collect();
        match remotes.as_slice() {
            [only] => Ok((*only).to_owned()),
            many if many.contains(&"origin") => Ok("origin".to_owned()),
            _ => Err("no remote to push to, or several without `origin`".into()),
        }
    }

    /// Contents of `path` at `revision` (`HEAD`, or empty for the index), with
    /// line endings and filters as in the working tree. `None` if it is not there.
    pub fn blob(&self, repo: &Path, revision: &str, path: &Path) -> Result<Option<Vec<u8>>> {
        let env = self.reading_env(repo).map_err(|error| error.to_string())?;
        self.blob_with(repo, revision, path, &env)
    }

    /// [`Git::blob`] for a caller that has the filters switched off already.
    pub(crate) fn blob_with(
        &self,
        repo: &Path,
        revision: &str,
        path: &Path,
        env: &[(String, String)],
    ) -> Result<Option<Vec<u8>>> {
        let object = Self::blob_object(revision, path);
        let size = self.run(
            repo,
            &[args(&["cat-file", "-s"]), vec![object.clone()]].concat(),
            None,
        )?;
        if !size.success {
            return Ok(None);
        }
        let size: usize = String::from_utf8_lossy(&size.stdout)
            .trim()
            .parse()
            .unwrap_or(usize::MAX);
        if size > MAX_CONTENT {
            return Err(format!("file is too large to show ({size} bytes)"));
        }
        let command = [args(&["cat-file", "--filters"]), vec![object]].concat();
        let output = self
            .local_with(repo, &command, None, env, LOCAL_TIMEOUT)
            .map_err(|error| error.to_string())?;
        Ok(Some(succeeded(output)?.stdout))
    }

    /// Contents of a file in the working tree. `None` if it does not exist.
    pub fn working_file(&self, repo: &Path, path: &Path) -> Result<Option<Vec<u8>>> {
        match stays_inside(repo, path) {
            None => return Ok(None),
            Some(false) => return Err("the file is outside the repository".into()),
            Some(true) => {}
        }
        let full = repo.join(path);
        let Ok(meta) = fs::symlink_metadata(&full) else {
            return Ok(None);
        };
        // A link is shown as its target, never followed out of the repository.
        if meta.is_symlink() {
            let target = fs::read_link(&full).map_err(|error| error.to_string())?;
            return Ok(Some(target.to_string_lossy().into_owned().into_bytes()));
        }
        if !meta.is_file() {
            return Ok(None);
        }
        if meta.len() > MAX_CONTENT as u64 {
            return Err(format!("file is too large to show ({} bytes)", meta.len()));
        }
        fs::read(full).map(Some).map_err(|error| error.to_string())
    }

    /// Replaces a file in the working tree. `read` is what it held when it was
    /// loaded; if it holds something else now, only `overwrite` writes.
    pub fn save_file(
        &self,
        repo: &Path,
        path: &Path,
        read: &[u8],
        content: &[u8],
        overwrite: bool,
    ) -> Result<Saved> {
        if stays_inside(repo, path) != Some(true) {
            return Err("the file is outside the repository".into());
        }
        let full = repo.join(path);
        let meta = fs::symlink_metadata(&full).ok();
        // Writing would follow the link, possibly out of the repository.
        if meta.as_ref().is_some_and(|meta| !meta.is_file()) {
            return Err("not a regular file".into());
        }
        if !overwrite && fs::read(&full).ok().as_deref() != Some(read) {
            return Ok(Saved::ChangedOnDisk);
        }
        // Written beside the file and moved over it: never a half written file.
        let name = full.file_name().ok_or("not a file")?.to_string_lossy();
        let temporary = full.with_file_name(format!(".{name}.keel-{}", std::process::id()));
        let write = || -> std::io::Result<()> {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)?;
            file.write_all(content)?;
            file.sync_all()?;
            if let Some(meta) = &meta {
                fs::set_permissions(&temporary, meta.permissions())?;
            }
            fs::rename(&temporary, &full)
        };
        write().map_err(|error| {
            let _ = fs::remove_file(&temporary);
            error.to_string()
        })?;
        Ok(Saved::Written)
    }

    pub(crate) fn run(
        &self,
        repo: &Path,
        args: &[OsString],
        input: Option<Vec<u8>>,
    ) -> Result<GitOutput> {
        self.local_with(repo, args, input, &[], LOCAL_TIMEOUT)
            .map_err(|error| error.to_string())
    }

    pub(crate) fn checked(&self, repo: &Path, args: &[OsString]) -> Result<GitOutput> {
        succeeded(self.run(repo, args, None)?)
    }
}

fn succeeded(output: GitOutput) -> Result<GitOutput> {
    if output.success {
        Ok(output)
    } else {
        Err(output.stderr)
    }
}

/// Whether the folders above `path` stay in the repository once links are
/// followed. `None` if they do not exist.
fn stays_inside(repo: &Path, path: &Path) -> Option<bool> {
    let parent = repo.join(path).parent()?.canonicalize().ok()?;
    Some(parent.starts_with(repo.canonicalize().ok()?))
}

pub(crate) fn args(list: &[&str]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

/// Git's output as one text, for showing it.
pub(crate) fn said(output: GitOutput) -> Result<String> {
    let text = output.text();
    if output.success { Ok(text) } else { Err(text) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_changes() {
        let output = b"2 RM N... 100644 100644 100644 a b R100 new name\0old name\0\
1 .M S.C. 160000 160000 160000 a a sub\0u UU N... 1 2 3 4 a b c both\0? a b\0";
        let changes = parse_changes(output);
        assert_eq!(changes[0].path, Path::new("new name"));
        assert_eq!(changes[0].original.as_deref(), Some(Path::new("old name")));
        assert_eq!(
            (changes[0].staged, changes[0].unstaged),
            (Some(Kind::Renamed), Some(Kind::Modified))
        );
        assert!(changes[1].submodule);
        assert_eq!(changes[2].unstaged, Some(Kind::Conflicted));
        assert_eq!(changes[3].path, Path::new("a b"));
        assert_eq!(changes[3].unstaged, Some(Kind::Untracked));
    }
}

#[cfg(test)]
mod fuzz {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn status_output_never_panics(output in proptest::collection::vec(proptest::sample::select(vec!["1 ", "2 ", "u ", "? ", "A", ".", "M", " ", "\0", "é", "S"]), 0..40).prop_map(|p: Vec<&str>| p.concat().into_bytes())) {
            parse_changes(&output);
            parse_name_status(&output);
        }
    }
}
