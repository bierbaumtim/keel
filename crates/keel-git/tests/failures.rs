//! What must survive when an operation cannot go through.

#![allow(clippy::unwrap_used, reason = "test code")]

use std::fs;
use std::path::Path;

use keel_git::{
    Action, Apply, Area, Change, MergeMode, Operation, Outcome, Proceed, PullMode, RebaseAction,
    Reset,
};

mod common;
use common::Fixture;

fn read(repo: &Path, file: &str) -> String {
    fs::read_to_string(repo.join(file)).unwrap()
}

#[test]
fn a_leftover_index_lock_stops_every_write_and_stays() {
    let f = Fixture::new("index lock");
    let (origin, repo) = f.origin_and_clone();
    f.git(&repo, &["branch", "other"]);
    f.commit(&origin, "incoming", "x");
    f.write(&repo, "file", "staged\n");
    f.git(&repo, &["add", "file"]);
    f.write(&repo, "file", "unstaged\n");
    f.write(&repo, "untracked", "x");
    let git = f.runner();
    let changes: Vec<Change> = git.changes(&repo).unwrap();
    let diff = git.diff(&repo, &changes[0], Area::Unstaged).unwrap();
    let head = f.git(&repo, &["rev-parse", "HEAD"]);
    let index = f.git(&repo, &["ls-files", "-s"]);
    let lock = repo.join(".git/index.lock");
    fs::write(&lock, "").unwrap();

    assert!(git.stage(&repo, &changes).is_err());
    assert!(git.unstage(&repo, &changes).is_err());
    assert!(git.discard(&repo, &changes).is_err());
    assert!(
        git.apply_lines(&repo, &diff, Apply::Stage, |_| true)
            .is_err()
    );
    assert!(git.commit(&repo, "no", false, false).is_err());
    assert!(git.stash_save(&repo, "", true).is_err());
    assert!(git.reset(&repo, "HEAD", Reset::Hard).is_err());
    let pull = Action::PullHere {
        mode: PullMode::FfOnly,
        stash: true,
    };
    assert!(!matches!(git.perform(&repo, &pull), Outcome::Done(_)));
    assert!(!matches!(
        git.perform(&repo, &Action::Switch("other".into())),
        Outcome::Done(_)
    ));

    assert!(lock.exists(), "a lock of someone else is not removed");
    assert_eq!(f.git(&repo, &["rev-parse", "HEAD"]), head);
    assert_eq!(f.git(&repo, &["ls-files", "-s"]), index);
    assert_eq!(f.git(&repo, &["branch", "--show-current"]), "main");
    assert_eq!(read(&repo, "file"), "unstaged\n");
    assert_eq!(read(&repo, "untracked"), "x");
}

#[cfg(unix)]
#[test]
fn a_cancelled_commit_keeps_the_staged_changes_and_no_lock() {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let f = Fixture::new("cancel commit");
    let (_, repo) = f.origin_and_clone();
    f.write(&repo, "file", "two");
    f.git(&repo, &["add", "file"]);
    let head = f.git(&repo, &["rev-parse", "HEAD"]);
    let started = f.root.join("started");
    let hook = repo.join(".git/hooks/pre-commit");
    let body = format!("#!/bin/sh\ntouch '{}'\nsleep 30\n", started.display());
    fs::write(&hook, body).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();

    let cancel = Arc::new(AtomicBool::new(false));
    let git = f.runner().cancellable(cancel.clone());
    let canceller = std::thread::spawn(move || {
        for _ in 0..1000 {
            if started.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        cancel.store(true, Ordering::Relaxed);
    });
    assert!(git.commit(&repo, "never", false, false).is_err());
    canceller.join().unwrap();
    assert_eq!(f.git(&repo, &["rev-parse", "HEAD"]), head);
    assert_eq!(f.git(&repo, &["show", ":file"]), "two");
    assert!(!repo.join(".git/index.lock").exists());
}

#[test]
fn operations_at_the_same_time_take_turns() {
    let f = Fixture::new("parallel");
    let (_, repo) = f.origin_and_clone();
    let other = f.root.join("tree");
    f.git(&repo, &["worktree", "add", "-q", "../tree", "-b", "tree"]);
    for n in 0..8 {
        f.write(&repo, &format!("main{n}"), "x");
        f.write(&other, &format!("tree{n}"), "x");
    }
    let git = f.runner();
    std::thread::scope(|scope| {
        for dir in [&repo, &other] {
            for change in git.changes(dir).unwrap() {
                let git = git.clone();
                scope.spawn(move || git.stage(dir, &[change]).unwrap());
            }
        }
    });
    for dir in [&repo, &other] {
        let changes = git.changes(dir).unwrap();
        assert_eq!(changes.len(), 8);
        assert!(changes.iter().all(|change| change.staged.is_some()));
    }
}

#[test]
fn a_conflicting_interactive_rebase_can_be_undone() {
    let f = Fixture::new("rebase fails");
    let (_, repo) = f.origin_and_clone();
    f.commit(&repo, "file", "two");
    f.commit(&repo, "file", "three");
    let head = f.git(&repo, &["rev-parse", "HEAD"]);
    let git = f.runner();
    let from = f.git(&repo, &["rev-parse", "HEAD~1"]);
    let (base, mut steps) = git.rebase_steps(&repo, &from).unwrap();
    steps.swap(0, 1);

    // Local changes: refused, and nothing is stashed away.
    f.write(&repo, "file", "local");
    assert!(
        git.rebase_interactive(&repo, base.as_deref(), &steps)
            .is_err()
    );
    assert_eq!(read(&repo, "file"), "local");
    assert_eq!(f.git(&repo, &["stash", "list"]), "");
    f.git(&repo, &["checkout", "-q", "--", "file"]);

    assert!(
        git.rebase_interactive(&repo, base.as_deref(), &steps)
            .is_err()
    );
    // A second one does not start on top of it.
    assert!(
        git.rebase_interactive(&repo, base.as_deref(), &steps)
            .is_err()
    );
    git.proceed(&repo, Operation::Rebase, Proceed::Abort)
        .unwrap();
    assert_eq!(f.git(&repo, &["rev-parse", "HEAD"]), head);
    assert_eq!(f.git(&repo, &["branch", "--show-current"]), "main");

    // Dropping everything is the one way commits go, and only as asked.
    let (base, mut steps) = git.rebase_steps(&repo, &from).unwrap();
    steps[1].action = RebaseAction::Drop;
    git.rebase_interactive(&repo, base.as_deref(), &steps)
        .unwrap();
    assert_eq!(read(&repo, "file"), "two");
}

#[test]
fn checking_out_a_commit_detaches_and_keeps_local_changes() {
    let f = Fixture::new("checkout commit");
    let (_, repo) = f.origin_and_clone();
    f.commit(&repo, "file", "two");
    let first = f.git(&repo, &["rev-parse", "HEAD~1"]);
    let main = f.git(&repo, &["rev-parse", "main"]);
    let git = f.runner();

    f.write(&repo, "file", "local");
    assert!(git.checkout_commit(&repo, &first).is_err());
    assert_eq!(read(&repo, "file"), "local");
    assert_eq!(f.git(&repo, &["branch", "--show-current"]), "main");

    f.git(&repo, &["checkout", "-q", "--", "file"]);
    assert!(git.checkout_commit(&repo, "--orphan").is_err());
    git.checkout_commit(&repo, &first).unwrap();
    assert_eq!(f.git(&repo, &["rev-parse", "HEAD"]), first);
    assert_eq!(f.git(&repo, &["branch", "--show-current"]), "");
    assert_eq!(f.git(&repo, &["rev-parse", "main"]), main);
}

#[test]
fn an_empty_cherry_pick_or_revert_ends_and_keeps_the_changes() {
    let f = Fixture::new("empty pick");
    let (_, repo) = f.origin_and_clone();
    f.commit(&repo, "file", "two");
    f.git(&repo, &["revert", "--no-edit", "HEAD"]);
    let reverted = f.git(&repo, &["rev-parse", "HEAD~1"]);
    let head = f.git(&repo, &["rev-parse", "HEAD"]);
    f.write(&repo, "file", "local");
    let git = f.runner();
    let ended = || {
        assert_eq!(git.snapshot(&repo).unwrap().operation, None);
        assert_eq!(f.git(&repo, &["rev-parse", "HEAD"]), head);
        assert_eq!(read(&repo, "file"), "local");
    };

    // Picking what the branch already has, and reverting what is reverted.
    assert!(git.cherry_pick(&repo, &head, false).is_err());
    ended();
    assert!(git.revert(&repo, &reverted, false).is_err());
    ended();
}

/// Settling every conflict with what is there leaves nothing to commit.
#[test]
fn a_cherry_pick_resolved_to_nothing_ends_on_continue() {
    let f = Fixture::new("resolved away");
    let (_, repo) = f.origin_and_clone();
    f.git(&repo, &["switch", "-q", "-c", "side"]);
    f.commit(&repo, "file", "theirs");
    f.git(&repo, &["switch", "-q", "main"]);
    f.commit(&repo, "file", "ours");
    let head = f.git(&repo, &["rev-parse", "HEAD"]);
    let git = f.runner();
    assert!(git.cherry_pick(&repo, "side", false).is_err());
    git.take_side(&repo, "file".as_ref(), false).unwrap();
    assert!(
        git.proceed(&repo, Operation::CherryPick, Proceed::Continue)
            .is_err()
    );
    assert_eq!(git.snapshot(&repo).unwrap().operation, None);
    assert_eq!(f.git(&repo, &["rev-parse", "HEAD"]), head);
    assert_eq!(read(&repo, "file"), "ours");
}

/// Giving up keeps what the operation never touched, also when it was staged.
#[test]
fn abort_and_skip_keep_staged_changes_of_other_files() {
    #[derive(Debug, Clone, Copy)]
    enum Way {
        Merge,
        CherryPick,
        Revert,
        Skip,
        Squash,
    }
    use Way::*;
    for way in [Merge, CherryPick, Revert, Skip, Squash] {
        let f = Fixture::new(&format!("keep {way:?}"));
        let (_, repo) = f.origin_and_clone();
        let body: String = (1..=20).map(|n| format!("line {n}\n")).collect();
        for name in ["mine", "gone", "moved"] {
            f.commit(&repo, name, &format!("{name}\n"));
        }
        f.commit(&repo, "renamed here", &body);
        f.commit(&repo, "file", "base");
        // The other side changes `file` and the file this side renames.
        f.git(&repo, &["switch", "-q", "-c", "side"]);
        f.write(&repo, "file", "theirs");
        f.write(&repo, "renamed here", &body.replace("line 2\n", "two\n"));
        f.write(&repo, "added", "theirs");
        f.git(&repo, &["add", "."]);
        f.git(&repo, &["commit", "-q", "-m", "side"]);
        f.git(&repo, &["switch", "-q", "main"]);
        f.git(&repo, &["mv", "renamed here", "new name"]);
        f.git(&repo, &["commit", "-q", "-m", "rename"]);
        f.commit(&repo, "file", "ours");
        if matches!(way, Revert) {
            f.commit(&repo, "file", "later");
        }
        let head = f.git(&repo, &["rev-parse", "HEAD"]);

        // Uncommitted before the operation starts.
        f.write(&repo, "mine", "my work\n");
        fs::remove_file(repo.join("gone")).unwrap();
        fs::rename(repo.join("moved"), repo.join("moved on")).unwrap();
        f.write(&repo, "brand new", "new");

        let git = f.runner();
        let operation = match way {
            Merge => {
                assert!(git.merge(&repo, "side", MergeMode::Ff).is_err());
                Some(Operation::Merge)
            }
            CherryPick | Skip => {
                assert!(git.cherry_pick(&repo, "side", false).is_err());
                Some(Operation::CherryPick)
            }
            Revert => {
                assert!(git.revert(&repo, "HEAD~1", false).is_err());
                Some(Operation::Revert)
            }
            Squash => {
                assert!(git.merge(&repo, "side", MergeMode::Squash).is_err());
                None
            }
        };
        // Everything staged, conflicts included.
        f.git(&repo, &["add", "-A"]);
        match operation {
            Some(operation) => {
                let how = if matches!(way, Skip) {
                    Proceed::Skip
                } else {
                    Proceed::Abort
                };
                git.proceed(&repo, operation, how).unwrap();
            }
            None => drop(git.abort_squash(&repo).unwrap()),
        }

        assert_eq!(f.git(&repo, &["rev-parse", "HEAD"]), head, "{way:?}");
        assert_eq!(read(&repo, "mine"), "my work\n", "{way:?}");
        assert!(!repo.join("gone").exists(), "{way:?}");
        assert_eq!(read(&repo, "moved on"), "moved\n", "{way:?}");
        assert!(!repo.join("moved").exists(), "{way:?}");
        assert_eq!(read(&repo, "brand new"), "new", "{way:?}");
        // What the operation did is gone, leaving nothing of it behind.
        assert!(!repo.join("added").exists(), "{way:?}");
        let mut left: Vec<String> = git
            .changes(&repo)
            .unwrap()
            .iter()
            .map(|change| change.path.display().to_string())
            .collect();
        left.sort();
        assert_eq!(
            left,
            ["brand new", "gone", "mine", "moved", "moved on"],
            "{way:?}"
        );
    }
}

#[test]
fn aborting_needs_no_configured_identity() {
    let f = Fixture::new("no identity");
    let (_, repo) = f.origin_and_clone();
    f.git(&repo, &["switch", "-q", "-c", "side"]);
    f.commit(&repo, "file", "theirs");
    f.git(&repo, &["switch", "-q", "main"]);
    f.commit(&repo, "file", "ours");
    assert!(f.runner().cherry_pick(&repo, "side", false).is_err());
    f.git(&repo, &["config", "user.useConfigOnly", "true"]);
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let anonymous = [("GIT_CONFIG_GLOBAL", null), ("GIT_CONFIG_NOSYSTEM", "1")]
        .map(|(name, value)| (name.into(), value.into()));
    keel_git::Git::new(anonymous.to_vec(), None)
        .proceed(&repo, Operation::CherryPick, Proceed::Abort)
        .unwrap();
    assert_eq!(read(&repo, "file"), "ours");
}
