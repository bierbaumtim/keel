mod common;

use keel_git::SparseFile;
use std::fs;
use std::path::{Path, PathBuf};

use common::Fixture;

#[test]
fn reflog_keeps_what_a_reset_dropped() {
    let fx = Fixture::new("reflog");
    let (_, repo) = fx.origin_and_clone();
    fx.commit(&repo, "file", "two");
    let lost = fx.git(&repo, &["rev-parse", "HEAD"]);
    fx.git(&repo, &["reset", "-q", "--hard", "HEAD~1"]);

    let entries = fx.runner().reflog(&repo, 10).unwrap();
    assert!(entries[0].action.starts_with("reset:"), "{entries:?}");
    assert_eq!(entries[1].oid, lost);
    assert_eq!(entries[1].subject, "two");
    assert!(entries[1].time > 0);

    let unborn = fx.root.join("unborn");
    fs::create_dir(&unborn).unwrap();
    fx.git(&unborn, &["init", "-q"]);
    assert_eq!(fx.runner().reflog(&unborn, 10).unwrap(), []);
}

#[test]
fn finds_and_deletes_finished_branches() {
    let fx = Fixture::new("finished");
    let (origin, repo) = fx.origin_and_clone();
    let git = fx.runner();
    fx.git(&repo, &["branch", "merged"]);
    // Tracks a branch that is then deleted on the server, with work of its own.
    fx.git(&repo, &["switch", "-q", "-c", "gone"]);
    fx.commit(&repo, "other", "work");
    fx.git(&repo, &["push", "-q", "-u", "origin", "gone"]);
    fx.git(&origin, &["branch", "-q", "-D", "gone"]);
    fx.git(&repo, &["fetch", "-q", "--prune"]);
    // Unmerged and still wanted.
    fx.git(&repo, &["switch", "-q", "-c", "open", "main"]);
    fx.commit(&repo, "third", "open");
    fx.git(&repo, &["switch", "-q", "main"]);

    let found = git.finished_branches(&repo).unwrap();
    let listed: Vec<_> = found
        .iter()
        .map(|branch| (branch.name.as_str(), branch.merged, branch.gone))
        .collect();
    assert_eq!(listed, [("gone", false, true), ("merged", true, false)]);

    // Moved after it was listed.
    fx.git(&repo, &["branch", "-f", "merged", "open"]);
    assert!(git.delete_finished(&repo, &found[1]).is_err());
    git.delete_finished(&repo, &found[0]).unwrap();
    assert_eq!(fx.git(&repo, &["branch", "--list", "gone"]), "");
}

#[test]
fn searches_tracked_and_new_files() {
    let fx = Fixture::new("grep");
    let (_, repo) = fx.origin_and_clone();
    fx.commit(&repo, "a file", "x\n  IUserService a\n");
    fx.write(&repo, "new", "-e iuserservice");
    fx.git(&repo, &["config", "color.ui", "always"]);
    let git = fx.runner();

    let found = git.grep(&repo, "IUserService").unwrap();
    let listed: Vec<_> = found
        .iter()
        .map(|hit| (hit.path.as_path(), hit.line, hit.text.as_str()))
        .collect();
    assert_eq!(
        listed,
        [
            (Path::new("a file"), 2, "IUserService a"),
            (Path::new("new"), 1, "-e iuserservice"),
        ]
    );
    assert_eq!(git.grep(&repo, "-e nothing").unwrap(), []);
}

#[test]
fn lists_recent_commits() {
    let fx = Fixture::new("recent");
    let (_, repo) = fx.origin_and_clone();
    fx.commit(&repo, "file", "two");
    let subjects: Vec<_> = fx
        .runner()
        .recent(&repo, 1)
        .unwrap()
        .into_iter()
        .map(|commit| commit.subject)
        .collect();
    assert_eq!(subjects, ["two", "one"]);
}

#[test]
fn checks_out_only_some_folders() {
    let fx = Fixture::new("sparse");
    let (_, repo) = fx.origin_and_clone();
    for folder in ["api", "web"] {
        fs::create_dir(repo.join(folder)).unwrap();
        fx.commit(&repo, &format!("{folder}/file"), folder);
    }
    let git = fx.runner();
    assert_eq!(git.sparse_folders(&repo).unwrap(), None);
    let choose = |wanted: &[&str]| {
        let files: Vec<SparseFile> = git
            .sparse_files(&repo)
            .unwrap()
            .into_iter()
            .map(|SparseFile { path, .. }| {
                let wanted = wanted.iter().any(|name| path == Path::new(name));
                SparseFile { path, wanted }
            })
            .collect();
        git.set_sparse(&repo, &files).unwrap();
        assert_eq!(git.sparse_files(&repo).unwrap(), files);
    };

    // A whole folder beside the files at the root: cone mode.
    choose(&["api/file", "file"]);
    assert_eq!(
        git.sparse_folders(&repo).unwrap(),
        Some(vec!["api".to_owned()])
    );
    assert!(!repo.join("web").exists());
    // What is not checked out is not listed as a file either.
    let files = git.files(&repo).unwrap();
    assert_eq!(files, [PathBuf::from("api/file"), PathBuf::from("file")]);

    // Single files, without the one at the root, and names that look like
    // patterns.
    fx.git(&repo, &["sparse-checkout", "disable"]);
    // Windows allows no `*` or `?` in a name.
    let odd = if cfg!(windows) {
        "web/[a] !"
    } else {
        "web/[a] *?"
    };
    fx.commit(&repo, odd, "odd");
    choose(&[odd]);
    assert!(repo.join(odd).exists());
    assert!(!repo.join("web/file").exists());
    assert!(!repo.join("file").exists());

    choose(&["api/file", "file", "web/file", odd]);
    assert_eq!(git.sparse_folders(&repo).unwrap(), None);
    assert!(repo.join("web/file").exists());
    // Marked to be left alone is not the same as not checked out.
    fx.git(&repo, &["update-index", "--skip-worktree", "file"]);
    assert!(git.files(&repo).unwrap().contains(&PathBuf::from("file")));
}

#[test]
fn blame_looks_past_ignored_commits() {
    let fx = Fixture::new("ignore revs");
    let (_, repo) = fx.origin_and_clone();
    let first = fx.git(&repo, &["rev-parse", "HEAD"]);
    fx.commit(&repo, "file", "  one");
    let reformat = fx.git(&repo, &["rev-parse", "HEAD"]);
    let git = fx.runner();
    let blamed = || git.blame(&repo, Path::new("file"), None).unwrap();

    assert_eq!(blamed().0[0].oid.as_deref(), Some(reformat.as_str()));
    fx.write(&repo, ".git-blame-ignore-revs", &format!("{reformat}\n"));
    let (lines, ignoring) = blamed();
    assert!(ignoring);
    assert_eq!(lines[0].oid.as_deref(), Some(first.as_str()));
    // Also at a revision.
    let at = git.blame(&repo, Path::new("file"), Some("HEAD")).unwrap();
    assert!(at.1);

    fx.write(&repo, ".git-blame-ignore-revs", "not a commit\n");
    assert!(!blamed().1);
}
