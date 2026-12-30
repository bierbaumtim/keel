//! Reading a repository must not run the programs its own config names. `git
//! status`, `diff`, `blame` and `cat-file --filters` run content filters, so
//! those the repository defines itself are switched off for reads.

use crate::runner::LOCAL_TIMEOUT;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use crate::runner::{Git, GitError, GitOutput};
use crate::work::args;

/// What git-lfs writes with `install --local`; anything else from a repository
/// is not run.
const LFS: [&str; 5] = [
    "git-lfs clean -- %f",
    "git-lfs smudge -- %f",
    "git-lfs smudge --skip -- %f",
    "git-lfs filter-process",
    "git-lfs filter-process --skip",
];

type Stamp = (SystemTime, u64);

/// The submodules of each checkout, with the index they were read from.
pub(crate) type Gitlinks = Mutex<HashMap<PathBuf, (Stamp, Vec<PathBuf>)>>;

#[derive(Default)]
pub(crate) struct Guard {
    /// Config keys and the values they get instead.
    overrides: BTreeMap<String, String>,
    /// Names of the filters that are switched off.
    pub(crate) disabled: BTreeSet<String>,
}

impl Git {
    /// Looks at `repo` and its checked out submodules, which `status` enters.
    pub(crate) fn guard(&self, repo: &Path) -> Result<Guard, GitError> {
        let mut guard = Guard::default();
        let mut pending = vec![repo.to_owned()];
        while let Some(dir) = pending.pop() {
            let config = self.local(
                &dir,
                &[
                    "config",
                    "--includes",
                    "--show-scope",
                    "-z",
                    "--get-regexp",
                    r"^(filter\..*\.(clean|smudge|process)|lfs\.extension\..*)$",
                ],
            )?;
            guard.read(&config.stdout);
            let submodules = self.gitlinks(&dir)?;
            pending.extend(
                submodules
                    .iter()
                    .map(|path| dir.join(path))
                    .filter(|path| path.join(".git").exists()),
            );
        }
        Ok(guard)
    }

    /// The submodules in the index of `dir`. Listing a large index takes long,
    /// so it is done again only once the index file has changed.
    fn gitlinks(&self, dir: &Path) -> Result<Vec<PathBuf>, GitError> {
        // Taken before reading: a change meanwhile is then read the next time.
        let stamp = index_stamp(dir);
        if let Some(stamp) = &stamp
            && let Some((read, paths)) = self
                .gitlinks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(dir)
            && read == stamp
        {
            return Ok(paths.clone());
        }
        let index = self.local(dir, &["-c", "core.fsmonitor=false", "ls-files", "-s", "-z"])?;
        let paths: Vec<PathBuf> = index
            .stdout
            .split(|&byte| byte == 0)
            .filter_map(|entry| {
                let entry = String::from_utf8_lossy(entry);
                let (info, path) = entry.split_once('\t')?;
                info.starts_with("160000 ").then(|| PathBuf::from(path))
            })
            .collect();
        if let Some(stamp) = stamp
            && index.success
        {
            let mut known = self.gitlinks.lock().unwrap_or_else(PoisonError::into_inner);
            known.insert(dir.to_owned(), (stamp, paths.clone()));
        }
        Ok(paths)
    }

    /// A read with the repository's own filters switched off.
    pub(crate) fn guarded(
        &self,
        repo: &Path,
        arguments: &[OsString],
        input: Option<Vec<u8>>,
    ) -> Result<GitOutput, GitError> {
        let env = self.reading_env(repo)?;
        self.local_with(repo, arguments, input, &env, LOCAL_TIMEOUT)
    }

    /// The variables that switch those filters off, for several reads at once.
    pub(crate) fn reading_env(&self, repo: &Path) -> Result<Vec<(String, String)>, GitError> {
        Ok(self.guard(repo)?.env(self.config_count()))
    }

    /// Whether `path` goes through a filter that reads leave out.
    pub(crate) fn filter_disabled(&self, repo: &Path, path: &str) -> Result<bool, GitError> {
        let guard = self.guard(repo)?;
        let mut command = args(&["check-attr", "-z", "filter", "--"]);
        command.push(path.into());
        let output = self.local_with(repo, &command, None, &[], LOCAL_TIMEOUT)?;
        // `<path>\0filter\0<name>\0`
        Ok(output
            .stdout
            .split(|&byte| byte == 0)
            .nth(2)
            .is_some_and(|name| guard.disabled.contains(&*String::from_utf8_lossy(name))))
    }
}

/// When the index of the checkout in `dir` was written, and how long it is.
fn index_stamp(dir: &Path) -> Option<Stamp> {
    let own = dir.join(".git");
    // Submodules and linked worktrees have a file that names the directory.
    let git_dir = match fs::read_to_string(&own) {
        Ok(link) => dir.join(link.strip_prefix("gitdir:")?.trim()),
        Err(_) => own,
    };
    let index = fs::metadata(git_dir.join("index")).ok()?;
    Some((index.modified().ok()?, index.len()))
}

impl Guard {
    /// `<scope>\0<key>\n<value>\0`, repeated, later entries winning.
    fn read(&mut self, output: &[u8]) {
        let fields: Vec<_> = output
            .split(|&byte| byte == 0)
            .map(String::from_utf8_lossy)
            .collect();
        let mut trusted = BTreeMap::new();
        let mut own = BTreeMap::new();
        let mut extensions = false;
        for pair in fields.as_chunks::<2>().0 {
            let (key, value) = pair[1].split_once('\n').unwrap_or((&pair[1], ""));
            let repository = matches!(&*pair[0], "local" | "worktree");
            if key.starts_with("lfs.") {
                extensions |= repository;
            } else if repository {
                own.insert(key.to_owned(), value.to_owned());
            } else {
                trusted.insert(key.to_owned(), value.to_owned());
            }
        }
        // git-lfs runs the extensions the repository names.
        let runs_lfs = |value: &String| value.starts_with("git-lfs");
        let keys: BTreeSet<&String> = own.keys().chain(trusted.keys()).collect();
        for key in keys {
            let replacement = match own.get(key) {
                Some(value) if !LFS.contains(&value.as_str()) || extensions => {
                    trusted.get(key).cloned().unwrap_or_default()
                }
                Some(value) => value.clone(),
                None => match trusted.get(key) {
                    Some(value) => value.clone(),
                    None => continue,
                },
            };
            let replacement = if extensions && runs_lfs(&replacement) {
                String::new()
            } else {
                replacement
            };
            let effective = own.get(key).or_else(|| trusted.get(key));
            if effective == Some(&replacement) {
                continue;
            }
            if let Some(name) = key
                .strip_prefix("filter.")
                .and_then(|rest| rest.rsplit_once('.'))
                .map(|(name, _)| name)
            {
                if replacement.is_empty() {
                    self.disabled.insert(name.to_owned());
                    // A required filter without a command is an error.
                    self.overrides
                        .insert(format!("filter.{name}.required"), "false".into());
                }
                self.overrides.insert(key.clone(), replacement);
            }
        }
    }

    /// As environment variables: `-c` cannot name a filter containing `=`.
    fn env(&self, first: usize) -> Vec<(String, String)> {
        let mut env = Vec::new();
        for (index, (key, value)) in self.overrides.iter().enumerate() {
            env.push((format!("GIT_CONFIG_KEY_{}", first + index), key.clone()));
            env.push((format!("GIT_CONFIG_VALUE_{}", first + index), value.clone()));
        }
        if !env.is_empty() {
            let count = first + self.overrides.len();
            env.push(("GIT_CONFIG_COUNT".into(), count.to_string()));
        }
        env
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    fn guard(entries: &[(&str, &str, &str)]) -> Guard {
        let output: String = entries
            .iter()
            .map(|(scope, key, value)| format!("{scope}\0{key}\n{value}\0"))
            .collect();
        let mut guard = Guard::default();
        guard.read(output.as_bytes());
        guard
    }

    #[test]
    fn keeps_git_lfs_and_the_users_filters() {
        let lfs = ("local", "filter.lfs.clean", "git-lfs clean -- %f");
        assert!(guard(&[lfs]).overrides.is_empty());

        let users = ("global", "filter.x.clean", "mine");
        let evil = ("local", "filter.x.clean", "evil");
        assert!(guard(&[users]).overrides.is_empty());
        assert_eq!(guard(&[users, evil]).overrides["filter.x.clean"], "mine");

        // An extension makes git-lfs itself run what the repository names.
        let extension = ("local", "lfs.extension.x.clean", "evil");
        let global = ("global", "filter.lfs.clean", "git-lfs clean -- %f");
        for entries in [[lfs, extension], [global, extension]] {
            assert!(guard(&entries).disabled.contains("lfs"));
        }
    }

    #[test]
    fn lists_submodules_again_once_the_index_changes() {
        let repo = std::env::temp_dir().join(format!("keel-gitlinks-{}", std::process::id()));
        fs::create_dir_all(&repo).unwrap();
        let run = |args: &[&str]| {
            let done = Command::new("git").current_dir(&repo).args(args).status();
            assert!(done.unwrap().success(), "git {args:?}");
        };
        run(&["init", "-q"]);
        fs::write(repo.join("file"), "content").unwrap();
        run(&["add", "file"]);
        let git = Git::default();
        assert_eq!(git.gitlinks(&repo).unwrap(), Vec::<PathBuf>::new());

        let entry = format!("160000,{},sub", "1".repeat(40));
        run(&["update-index", "--add", "--cacheinfo", &entry]);
        assert_eq!(git.gitlinks(&repo).unwrap(), [PathBuf::from("sub")]);
        assert_eq!(git.gitlinks(&repo).unwrap(), [PathBuf::from("sub")]);

        fs::remove_dir_all(&repo).unwrap();
    }
}
