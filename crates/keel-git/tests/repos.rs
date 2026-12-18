use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use keel_git::{Action, Head, Outcome, PullMode, Skip};

mod common;
use common::Fixture;

const FETCH: Action = Action::Fetch { prune: true };

fn done(outcome: Outcome) {
    assert!(matches!(outcome, Outcome::Done(_)), "{outcome:?}");
}

#[test]
fn fetch_brings_in_new_commits_and_reports_failures() {
    let f = Fixture::new("fetch");
    let (origin, clone) = f.origin_and_clone();
    f.commit(&origin, "file", "two");

    let runner = f.runner();
    assert!(runner.version().unwrap().unwrap() >= keel_git::MIN_VERSION);
    done(runner.perform(&clone, &FETCH));
    let snapshot = runner.snapshot(&clone).unwrap();
    assert_eq!(snapshot.status.ahead_behind, Some((0, 1)));
    assert!(snapshot.last_fetch.is_some());

    std::fs::remove_dir_all(&origin).unwrap();
    assert!(matches!(runner.perform(&clone, &FETCH), Outcome::Failed(_)));
}

#[test]
fn a_cancelled_runner_does_nothing() {
    let f = Fixture::new("cancel");
    let (_, clone) = f.origin_and_clone();
    let runner = f.runner().cancellable(Arc::new(AtomicBool::new(true)));
    assert_eq!(runner.perform(&clone, &FETCH), Outcome::Cancelled);
}

#[test]
fn pull_ignores_the_users_pull_settings_and_never_stashes() {
    let f = Fixture::new("pull");
    let (origin, clone) = f.origin_and_clone();
    for (key, value) in [
        ("pull.rebase", "true"),
        ("rebase.autoStash", "true"),
        ("merge.autoStash", "true"),
        ("submodule.recurse", "true"),
    ] {
        f.git(&clone, &["config", key, value]);
    }
    let runner = f.runner();
    let ff = Action::Pull(PullMode::FfOnly);

    f.commit(&origin, "file", "two");
    f.write(&clone, "file", "local edit");
    assert_eq!(
        runner.perform(&clone, &ff),
        Outcome::Skipped(Skip::LocalChanges)
    );
    assert_eq!(f.git(&clone, &["stash", "list"]), "");
    f.git(&clone, &["checkout", "-q", "--", "file"]);

    // Untracked files do not block.
    f.write(&clone, "scratch", "x");
    done(runner.perform(&clone, &ff));

    // Diverged: fast-forward only fails, although pull.rebase is set.
    f.commit(&origin, "file", "theirs");
    f.commit(&clone, "file", "ours");
    let head = f.git(&clone, &["rev-parse", "HEAD"]);
    assert!(matches!(runner.perform(&clone, &ff), Outcome::Failed(_)));
    assert_eq!(f.git(&clone, &["rev-parse", "HEAD"]), head);

    // Conflicting merge and rebase pulls are aborted again.
    for mode in [PullMode::Merge, PullMode::Rebase] {
        let outcome = runner.perform(&clone, &Action::Pull(mode));
        assert!(matches!(outcome, Outcome::Conflict(_)), "{outcome:?}");
        assert_eq!(f.git(&clone, &["rev-parse", "HEAD"]), head);
        assert_eq!(runner.snapshot(&clone).unwrap().operation, None);
    }

    f.git(&clone, &["checkout", "-q", "--detach"]);
    assert_eq!(
        runner.perform(&clone, &ff),
        Outcome::Skipped(Skip::Detached)
    );
    f.git(&clone, &["switch", "-q", "-c", "alone"]);
    assert_eq!(
        runner.perform(&clone, &ff),
        Outcome::Skipped(Skip::NoUpstream)
    );
}

#[test]
fn aborting_a_conflicting_pull_leaves_submodules_where_they_are() {
    let f = Fixture::new("sub pull");
    let (origin, clone) = f.origin_and_clone();
    let library = f.root.join("library");
    std::fs::create_dir(&library).unwrap();
    f.git(&library, &["init", "-q", "-b", "main"]);
    f.commit(&library, "lib", "one");
    let add = ["-c", "protocol.file.allow=always", "submodule", "add", "-q"];
    f.git(&origin, &[add.as_slice(), &["../library", "sub"]].concat());
    f.git(&origin, &["commit", "-q", "-m", "submodule"]);
    let runner = f.runner();
    done(runner.perform(&clone, &Action::Pull(PullMode::FfOnly)));
    f.git(
        &clone,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "update",
            "--init",
            "-q",
        ],
    );
    f.git(&clone, &["config", "submodule.recurse", "true"]);

    let sub = clone.join("sub");
    f.commit(&sub, "lib", "unrecorded work");
    let head = f.git(&sub, &["rev-parse", "HEAD"]);
    f.commit(&origin, "file", "theirs");
    f.commit(&clone, "file", "ours");
    for mode in [PullMode::Merge, PullMode::Rebase] {
        let outcome = runner.perform(&clone, &Action::Pull(mode));
        assert!(matches!(outcome, Outcome::Conflict(_)), "{outcome:?}");
        assert_eq!(f.git(&sub, &["rev-parse", "HEAD"]), head, "{mode:?}");
    }
}

/// Cancels a merge pull while the given hook holds it open.
#[cfg(unix)]
fn cancel_pull_in(hook: &str) -> (Outcome, keel_git::Snapshot) {
    use std::os::unix::fs::PermissionsExt;

    let f = Fixture::new(hook);
    let (origin, clone) = f.origin_and_clone();
    f.commit(&origin, "other", "theirs");
    f.commit(&clone, "file", "ours");
    let started = f.root.join("hook-started");
    let script = clone.join(".git/hooks").join(hook);
    let body = format!("#!/bin/sh\ntouch '{}'\nsleep 30\n", started.display());
    std::fs::write(&script, body).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let cancel = Arc::new(AtomicBool::new(false));
    let runner = f.runner().cancellable(cancel.clone());
    let canceller = std::thread::spawn(move || {
        for _ in 0..1000 {
            if started.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    let outcome = runner.perform(&clone, &Action::Pull(PullMode::Merge));
    canceller.join().unwrap();
    (outcome, f.runner().snapshot(&clone).unwrap())
}

#[cfg(unix)]
#[test]
fn a_cancelled_pull_is_aborted() {
    let (outcome, after) = cancel_pull_in("commit-msg");
    assert_eq!(outcome, Outcome::Cancelled);
    assert_eq!(after.operation, None);
    assert_eq!(after.status.blocking, 0);
}

/// Before git records the merge there is nothing to abort; say so.
#[cfg(unix)]
#[test]
fn a_pull_cancelled_too_early_to_abort_reports_what_it_left() {
    let (outcome, after) = cancel_pull_in("pre-merge-commit");
    assert_eq!(outcome, Outcome::Interrupted);
    assert!(after.status.blocking > 0);
}

#[test]
fn switch_tracks_remote_branches_and_skips_the_rest() {
    let f = Fixture::new("switch");
    let (origin, clone) = f.origin_and_clone();
    f.git(&origin, &["branch", "feature/x"]);
    let runner = f.runner();
    done(runner.perform(&clone, &FETCH));
    let snapshot = runner.snapshot(&clone).unwrap();
    assert_eq!(snapshot.branches, ["feature/x", "main"]);

    let switch = |branch: &str| runner.perform(&clone, &Action::Switch(branch.into()));
    assert_eq!(switch("main"), Outcome::Skipped(Skip::AlreadyThere));
    assert_eq!(switch("nope"), Outcome::Skipped(Skip::NoSuchBranch));
    for bad in ["-f", "a..b", "@{-1}", ""] {
        assert_eq!(
            switch(bad),
            Outcome::Skipped(Skip::InvalidBranchName),
            "{bad}"
        );
    }
    done(switch("feature/x"));
    let status = runner.snapshot(&clone).unwrap().status;
    assert_eq!(status.head, Head::Branch("feature/x".into()));
    assert_eq!(status.upstream.as_deref(), Some("origin/feature/x"));
    done(switch("main"));
}

#[test]
fn scan_finds_repositories_and_worktrees_but_not_submodules() {
    let f = Fixture::new("scan");
    let (origin, clone) = f.origin_and_clone();
    let root = &f.root;
    f.git(&clone, &["worktree", "add", "-q", "../wt", "-b", "wt"]);
    f.git(
        &clone,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            "../origin",
            "sub",
        ],
    );
    f.git(root, &["init", "-q", "--bare", "bare.git"]);
    f.git(root, &["init", "-q", "node_modules/dep"]);
    f.git(root, &["init", "-q", "a/b/c/d/e/deep"]);
    #[cfg(unix)]
    std::os::unix::fs::symlink(root, root.join("loop")).unwrap();

    let found = keel_git::scan(root, keel_git::MAX_DEPTH);
    let paths: Vec<_> = found.iter().map(|r| r.path.clone()).collect();
    assert_eq!(paths, [clone.clone(), origin, root.join("wt")]);
    assert_eq!(found[2].main, Some(clone));
}

#[test]
fn pool_runs_every_job_once() {
    let sum = std::sync::atomic::AtomicUsize::new(0);
    keel_git::run_pool((1..=100).collect(), 8, |n| {
        sum.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
    });
    assert_eq!(sum.into_inner(), 5050);
}
