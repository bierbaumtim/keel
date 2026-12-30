#![allow(clippy::unwrap_used, reason = "test code")]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use keel_git::{Action, Head, MergeMode, Outcome, Proceed, PullMode, Skip};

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
    let outcome = runner.perform(&clone, &ff);
    assert!(
        matches!(outcome, Outcome::NeedsStash(_, ref paths) if paths == &[PathBuf::from("file")]),
        "{outcome:?}"
    );
    assert_eq!(read(&clone, "file"), "local edit");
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
fn a_bulk_pull_goes_through_beside_local_changes() {
    let f = Fixture::new("pull beside");
    let (origin, clone) = f.origin_and_clone();
    f.commit(&origin, "other", "one");
    f.write(&clone, "file", "local edit");
    done(f.runner().perform(&clone, &Action::Pull(PullMode::FfOnly)));
    assert_eq!(read(&clone, "file"), "local edit");
    assert_eq!(read(&clone, "other"), "one");
}

#[test]
fn a_conflicting_bulk_pull_is_aborted_beside_local_changes() {
    for mode in [PullMode::Merge, PullMode::Rebase] {
        let f = Fixture::new(&format!("pull aborted beside {mode:?}"));
        let (origin, clone) = f.origin_and_clone();
        f.commit(&origin, "other", "one");
        let runner = f.runner();
        done(runner.perform(&clone, &Action::Pull(PullMode::FfOnly)));
        f.commit(&origin, "file", "theirs");
        f.commit(&clone, "file", "ours");
        f.write(&clone, "other", "local");
        let head = f.git(&clone, &["rev-parse", "HEAD"]);

        let outcome = runner.perform(&clone, &Action::Pull(mode));
        match mode {
            // Git refuses to rebase a changed tree before it starts.
            PullMode::Rebase => {
                assert!(matches!(outcome, Outcome::NeedsStash(..)), "{outcome:?}")
            }
            _ => assert!(matches!(outcome, Outcome::Conflict(_)), "{outcome:?}"),
        }
        assert_eq!(f.git(&clone, &["rev-parse", "HEAD"]), head);
        assert_eq!(read(&clone, "other"), "local");
        assert_eq!(runner.snapshot(&clone).unwrap().operation, None);

        // Unresolved files with nothing under way are left alone.
        f.git(&clone, &["checkout", "-q", "--", "other"]);
        f.git(&clone, &["fetch", "-q"]);
        assert!(
            runner
                .merge(&clone, "origin/main", MergeMode::NoFf)
                .is_err()
        );
        f.git(&clone, &["merge", "--quit"]);
        assert_eq!(
            runner.perform(&clone, &Action::Pull(mode)),
            Outcome::Skipped(Skip::LocalChanges)
        );
    }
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
    cancel(hook, &Action::Pull(PullMode::Merge), false)
}

#[cfg(unix)]
fn cancel(hook: &str, action: &Action, dirty: bool) -> (Outcome, keel_git::Snapshot) {
    let (outcome, snapshot, ..) = cancel_in(hook, action, dirty);
    (outcome, snapshot)
}

/// As `cancel` with a local change, also reporting that file and the stashes.
#[cfg(unix)]
fn cancel_keeping(hook: &str, action: &Action) -> (Outcome, keel_git::Snapshot, String, usize) {
    cancel_in(hook, action, true)
}

#[cfg(unix)]
fn cancel_in(
    hook: &str,
    action: &Action,
    dirty: bool,
) -> (Outcome, keel_git::Snapshot, String, usize) {
    use std::os::unix::fs::PermissionsExt;

    let f = Fixture::new(&format!("{hook} {dirty}"));
    let (origin, clone) = f.origin_and_clone();
    f.commit(&clone, "kept", "one");
    if dirty {
        f.write(&clone, "kept", "local");
    }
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
    let outcome = runner.perform(&clone, action);
    canceller.join().unwrap();
    let runner = f.runner();
    let stashes = runner.stashes(&clone).unwrap().len();
    let after = runner.snapshot(&clone).unwrap();
    (outcome, after, read(&clone, "kept"), stashes)
}

#[cfg(unix)]
#[test]
fn a_cancelled_pull_is_aborted() {
    let (outcome, after) = cancel_pull_in("commit-msg");
    assert_eq!(outcome, Outcome::Cancelled);
    assert_eq!(after.operation, None);
    assert_eq!(after.status.blocking, 0);
}

#[cfg(unix)]
#[test]
fn a_cancelled_pull_with_local_changes_is_not_reported_as_interrupted() {
    for stash in [false, true] {
        let action = here(PullMode::Merge, stash);
        let (outcome, after) = cancel("commit-msg", &action, true);
        assert_eq!(outcome, Outcome::Cancelled, "stash {stash}");
        assert_eq!(after.status.blocking, 1);
    }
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
    let names = runner.branch_names(&clone).unwrap();
    assert_eq!(names, ["feature/x", "main"]);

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

    let found = keel_git::scan(root, keel_git::MAX_DEPTH, &[]);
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

fn here(mode: PullMode, stash: bool) -> Action {
    Action::PullHere { mode, stash }
}

fn read(repo: &std::path::Path, file: &str) -> String {
    std::fs::read_to_string(repo.join(file)).unwrap()
}

#[test]
fn a_single_pull_leaves_local_changes_to_git_and_offers_to_stash() {
    let f = Fixture::new("pull here");
    let (origin, clone) = f.origin_and_clone();
    f.commit(&origin, "other", "one");
    let runner = f.runner();
    done(runner.perform(&clone, &here(PullMode::FfOnly, false)));

    // An unrelated change stays where it is.
    f.commit(&origin, "file", "two");
    f.write(&clone, "other", "local");
    done(runner.perform(&clone, &here(PullMode::FfOnly, false)));
    assert_eq!(read(&clone, "other"), "local");
    assert_eq!(f.git(&clone, &["stash", "list"]), "");

    // One in the way is named and left alone; a rebase refuses any.
    f.commit(&origin, "file", "three");
    f.write(&clone, "file", "mine");
    for mode in [PullMode::FfOnly, PullMode::Merge, PullMode::Rebase] {
        let outcome = runner.perform(&clone, &here(mode, false));
        let Outcome::NeedsStash(_, paths) = outcome else {
            panic!("{mode:?}: {outcome:?}");
        };
        assert_eq!(paths.len(), 2, "{paths:?}");
        assert_eq!(read(&clone, "file"), "mine");
        assert_eq!(f.git(&clone, &["stash", "list"]), "");
    }

    // Restoring what was stashed conflicts: git succeeds, the stash is kept.
    let outcome = runner.perform(&clone, &here(PullMode::FfOnly, true));
    assert!(matches!(outcome, Outcome::Unresolved(_)), "{outcome:?}");
    let stashes = runner.stashes(&clone).unwrap();
    assert_eq!(stashes[0].message, "autostash");
}

#[test]
fn a_single_pull_keeps_conflicts_and_restores_the_stash_afterwards() {
    for mode in [PullMode::Merge, PullMode::Rebase] {
        let f = Fixture::new(&format!("pull kept {mode:?}"));
        let (origin, clone) = f.origin_and_clone();
        f.commit(&origin, "other", "one");
        let runner = f.runner();
        done(runner.perform(&clone, &here(PullMode::FfOnly, false)));
        f.commit(&origin, "file", "theirs");
        f.commit(&clone, "file", "ours");
        f.write(&clone, "other", "local");

        // A diverged branch cannot fast-forward, with or without a stash.
        let outcome = runner.perform(&clone, &here(PullMode::FfOnly, false));
        assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");

        let stash = mode == PullMode::Rebase;
        let outcome = runner.perform(&clone, &here(mode, stash));
        assert!(matches!(outcome, Outcome::Unresolved(_)), "{outcome:?}");
        let operation = runner.snapshot(&clone).unwrap().operation.unwrap();
        runner.proceed(&clone, operation, Proceed::Abort).unwrap();
        assert_eq!(read(&clone, "other"), "local");
        assert_eq!(read(&clone, "file"), "ours");
        assert_eq!(f.git(&clone, &["stash", "list"]), "");
    }
}

/// Cut off before git records the merge: the changes must stay in reach.
#[cfg(unix)]
#[test]
fn a_stash_pull_cancelled_early_does_not_hide_the_changes() {
    let action = here(PullMode::Merge, true);
    let (outcome, after, kept, stashes) = cancel_keeping("pre-merge-commit", &action);
    assert_eq!(outcome, Outcome::Interrupted);
    assert!(
        kept == "local" || stashes == 1,
        "{kept} {stashes} {after:?}"
    );
}

/// A formatter hook stages what it finds; aborting the merge would throw the
/// local change away with it.
#[cfg(unix)]
#[test]
fn a_bulk_pull_stopped_by_a_hook_keeps_what_the_hook_staged() {
    use std::os::unix::fs::PermissionsExt as _;
    let f = Fixture::new("pull hook");
    let (origin, clone) = f.origin_and_clone();
    f.commit(&origin, "other", "one");
    let runner = f.runner();
    done(runner.perform(&clone, &Action::Pull(PullMode::FfOnly)));
    f.commit(&origin, "theirs", "x");
    f.commit(&clone, "ours", "y");
    f.write(&clone, "other", "local");
    let hook = clone.join(".git/hooks/pre-merge-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\ngit add -u\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

    let outcome = runner.perform(&clone, &Action::Pull(PullMode::Merge));
    assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");
    assert_eq!(read(&clone, "other"), "local");
}

#[test]
fn a_pull_that_cannot_reach_the_remote_does_not_blame_local_changes() {
    for mode in [PullMode::FfOnly, PullMode::Merge, PullMode::Rebase] {
        let f = Fixture::new(&format!("pull offline {mode:?}"));
        let (origin, clone) = f.origin_and_clone();
        f.commit(&origin, "file", "two");
        let runner = f.runner();
        done(runner.perform(&clone, &FETCH));
        std::fs::remove_dir_all(&origin).unwrap();
        f.write(&clone, "file", "local");
        let outcome = runner.perform(&clone, &Action::Pull(mode));
        assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");
    }
}

/// A clone on `main` whose branch `other` differs in `file`.
fn switchable(f: &Fixture) -> std::path::PathBuf {
    let (_, clone) = f.origin_and_clone();
    f.git(&clone, &["config", "core.autocrlf", "false"]);
    f.commit(&clone, "file", "1\n2\n3\n4\n5\n6\n7\n8\n9\n");
    f.git(&clone, &["switch", "-q", "-c", "other"]);
    f.commit(&clone, "file", "theirs\n2\n3\n4\n5\n6\n7\n8\n9\n");
    f.git(&clone, &["switch", "-q", "main"]);
    clone
}

#[test]
fn switch_carries_changes_and_asks_only_when_they_are_in_the_way() {
    let f = Fixture::new("switch changes");
    let clone = switchable(&f);
    let git = f.runner();
    let other = Action::Switch("other".into());

    f.write(&clone, "new", "untracked and staged");
    f.git(&clone, &["add", "new"]);
    done(git.perform(&clone, &other));
    assert_eq!(f.git(&clone, &["status", "--porcelain"]), "A  new");
    done(git.perform(&clone, &Action::Switch("main".into())));

    f.write(&clone, "file", "1\n2\n3\n4\n5\n6\n7\n8\nmine\n");
    let outcome = git.perform(&clone, &other);
    let Outcome::NeedsStash(_, files) = &outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(files, &[std::path::PathBuf::from("file")]);
    assert_eq!(f.git(&clone, &["branch", "--show-current"]), "main");
}

#[test]
fn a_stash_switch_restores_what_was_staged() {
    let f = Fixture::new("stash switch");
    let clone = switchable(&f);
    let git = f.runner();
    f.write(&clone, "file", "1\n2\n3\n4\n5\n6\n7\n8\nstaged\n");
    f.git(&clone, &["add", "file"]);
    f.write(&clone, "file", "1\n2\n3\n4\n5\n6\n7\n8\nunstaged\n");

    done(git.perform(&clone, &Action::StashSwitch("other".into())));
    assert_eq!(f.git(&clone, &["branch", "--show-current"]), "other");
    assert_eq!(
        read(&clone, "file"),
        "theirs\n2\n3\n4\n5\n6\n7\n8\nunstaged\n"
    );
    assert!(f.git(&clone, &["show", ":file"]).ends_with("staged"));
    assert!(!f.git(&clone, &["show", ":file"]).ends_with("unstaged"));
    assert_eq!(f.git(&clone, &["stash", "list"]), "");
}

#[test]
fn a_stash_switch_that_cannot_restore_keeps_the_stash() {
    let f = Fixture::new("stash switch conflict");
    let clone = switchable(&f);
    let git = f.runner();
    f.write(&clone, "file", "mine\n2\n3\n4\n5\n6\n7\n8\n9\n");
    let outcome = git.perform(&clone, &Action::StashSwitch("other".into()));
    assert!(matches!(outcome, Outcome::Unresolved(_)), "{outcome:?}");
    assert_eq!(f.git(&clone, &["branch", "--show-current"]), "other");
    assert_eq!(f.git(&clone, &["stash", "list"]).lines().count(), 1);
}

#[test]
fn a_switch_that_fails_leaves_the_changes_in_place() {
    let f = Fixture::new("stash switch refused");
    let clone = switchable(&f);
    let git = f.runner();
    // Untracked here, tracked over there: a stash does not move it away.
    f.git(&clone, &["switch", "-q", "other"]);
    f.commit(&clone, "added", "theirs");
    f.git(&clone, &["switch", "-q", "main"]);
    f.write(&clone, "added", "mine");
    f.write(&clone, "file", "1\n2\n3\n4\n5\n6\n7\n8\nmine\n");

    let outcome = git.perform(&clone, &Action::StashSwitch("other".into()));
    assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");
    assert_eq!(f.git(&clone, &["branch", "--show-current"]), "main");
    assert_eq!(read(&clone, "file"), "1\n2\n3\n4\n5\n6\n7\n8\nmine\n");
    assert_eq!(read(&clone, "added"), "mine");
    assert_eq!(f.git(&clone, &["stash", "list"]), "");
}

#[test]
fn a_refused_push_is_told_apart_by_being_behind() {
    let f = Fixture::new("push behind");
    let (origin, clone) = f.origin_and_clone();
    f.git(&origin, &["config", "receive.denyCurrentBranch", "ignore"]);
    let git = f.runner();
    f.commit(&clone, "mine", "x");
    assert!(!git.is_behind(&clone));
    f.commit(&origin, "theirs", "y");
    assert!(git.push(&clone, false).is_err());
    assert!(git.is_behind(&clone));
}
