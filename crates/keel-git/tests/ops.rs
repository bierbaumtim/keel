#![allow(clippy::unwrap_used, reason = "test code")]

use keel_git::{
    Choice, MergeMode, Operation, Part, Proceed, RebaseAction, RebaseStep, parse_conflicts, resolve,
};

mod common;
use common::Fixture;

fn read(repo: &std::path::Path, file: &str) -> String {
    std::fs::read_to_string(repo.join(file)).unwrap()
}

/// `main` and `side` both changed `file`.
fn diverged(f: &Fixture) -> std::path::PathBuf {
    let (_, repo) = f.origin_and_clone();
    f.git(&repo, &["switch", "-q", "-c", "side"]);
    f.commit(&repo, "file", "theirs\n");
    f.commit(&repo, "extra", "x");
    f.git(&repo, &["switch", "-q", "main"]);
    f.commit(&repo, "file", "mine\n");
    repo
}

#[test]
fn previews_a_merge_and_gets_through_its_conflict() {
    let f = Fixture::new("merge");
    let repo = diverged(&f);
    let git = f.runner();
    let head = f.git(&repo, &["rev-parse", "HEAD"]);

    let preview = git.merge_preview(&repo, "side").unwrap();
    assert_eq!(preview.commits.len(), 2);
    assert_eq!(preview.files.len(), 2);
    assert_eq!(preview.conflicts, [std::path::PathBuf::from("file")]);
    assert!(!preview.fast_forward);
    assert_eq!(git.changes(&repo).unwrap(), [], "nothing was touched");

    assert!(git.merge(&repo, "side", MergeMode::Ff).is_err());
    let (current, incoming) = git.conflict_labels(&repo).unwrap();
    assert_eq!(current, "main");
    assert!(incoming.ends_with(" x"), "{incoming}");

    let now = git.inspect(&repo);
    assert_eq!(now.snapshot, git.snapshot(&repo));
    assert_eq!(now.changes, git.changes(&repo));
    assert_eq!(now.sides, Some((current, incoming)));
    assert_eq!(now.pending, git.pending_message(&repo));
    assert_eq!(now.references, git.references(&repo));
    assert!(!now.squash);

    let parts = parse_conflicts(read(&repo, "file").as_bytes()).unwrap();
    std::fs::write(repo.join("file"), resolve(&parts, &[Some(Choice::Both)])).unwrap();
    git.stage(&repo, &git.changes(&repo).unwrap()).unwrap();
    git.proceed(&repo, Operation::Merge, Proceed::Continue)
        .unwrap();
    assert_eq!(read(&repo, "file"), "mine\ntheirs\n");
    assert_ne!(f.git(&repo, &["rev-parse", "HEAD"]), head);
    assert!(git.merge_preview(&repo, "side").unwrap().commits.is_empty());
}

#[test]
fn squashes_takes_a_whole_side_and_aborts() {
    let f = Fixture::new("sides");
    let repo = diverged(&f);
    let git = f.runner();
    assert!(git.merge(&repo, "side", MergeMode::Squash).is_err());
    assert!(git.pending_message(&repo).unwrap().contains("theirs"));
    git.take_side(&repo, "file".as_ref(), true).unwrap();
    assert_eq!(read(&repo, "file"), "theirs\n");
    f.git(&repo, &["reset", "-q", "--hard"]);

    // Deleted on one side, changed on the other.
    f.git(&repo, &["switch", "-q", "-c", "gone", "HEAD~1"]);
    f.git(&repo, &["rm", "-q", "file"]);
    f.git(&repo, &["commit", "-q", "-m", "gone"]);
    f.git(&repo, &["switch", "-q", "main"]);
    assert!(git.merge(&repo, "gone", MergeMode::NoFf).is_err());
    git.take_side(&repo, "file".as_ref(), true).unwrap();
    assert!(!repo.join("file").exists());
    git.proceed(&repo, Operation::Merge, Proceed::Abort)
        .unwrap();
    assert_eq!(read(&repo, "file"), "mine\n");
}

#[test]
fn rebases_and_cherry_picks_with_the_sides_named() {
    let f = Fixture::new("pick");
    let repo = diverged(&f);
    let git = f.runner();
    let side = f.git(&repo, &["rev-parse", "side~1"]);

    assert!(git.cherry_pick(&repo, &side, false).is_err());
    assert!(git.conflict_labels(&repo).unwrap().1.ends_with("theirs"));
    git.proceed(&repo, Operation::CherryPick, Proceed::Abort)
        .unwrap();

    // Replaying main onto side: "current" is side, "incoming" the own commit.
    assert!(git.rebase(&repo, "side").is_err());
    let (current, incoming) = git.conflict_labels(&repo).unwrap();
    assert!(current.ends_with(" x"), "{current}");
    assert!(incoming.ends_with("mine"), "{incoming}");
    git.proceed(&repo, Operation::Rebase, Proceed::Skip)
        .unwrap();
    assert_eq!(read(&repo, "file"), "theirs\n");
}

#[test]
fn rebases_interactively() {
    let f = Fixture::new("interactive");
    let (_, repo) = f.origin_and_clone();
    let git = f.runner();
    for name in ["a", "b", "c", "d", "e"] {
        f.write(&repo, name, name);
        f.git(&repo, &["add", name]);
        f.git(&repo, &["commit", "-q", "-m", name]);
    }
    let subjects = || f.git(&repo, &["log", "--reverse", "--format=%s", "-n", "4"]);
    let from = f.git(&repo, &["rev-parse", "HEAD~4"]);
    let (base, mut steps) = git.rebase_steps(&repo, &from).unwrap();
    assert_eq!(steps.len(), 5);
    let set = |step: &mut RebaseStep, action, message: Option<&str>| {
        step.action = action;
        step.message = message.map(Into::into);
    };
    // b, then a reworded; c squashed into it; d dropped; e stops for edit.
    steps.swap(0, 1);
    set(&mut steps[1], RebaseAction::Reword, Some("A new \"name\""));
    set(&mut steps[2], RebaseAction::Squash, Some("A and C"));
    set(&mut steps[3], RebaseAction::Drop, None);
    set(&mut steps[4], RebaseAction::Edit, None);
    git.rebase_interactive(&repo, base.as_deref(), &steps)
        .unwrap();
    assert!(f.git(&repo, &["status"]).contains("rebas"));
    git.proceed(&repo, Operation::Rebase, Proceed::Continue)
        .unwrap();
    assert_eq!(subjects(), "one\nb\nA and C\ne");
    assert!(repo.join("c").exists() && !repo.join("d").exists());

    // A list made before the history moved is refused.
    assert!(
        git.rebase_interactive(&repo, base.as_deref(), &steps)
            .is_err()
    );
}

#[test]
fn a_tag_of_the_same_name_does_not_divert_a_merge() {
    let f = Fixture::new("ambiguous");
    let repo = diverged(&f);
    let git = f.runner();
    f.git(&repo, &["reset", "-q", "--hard", "HEAD~1"]);
    f.git(&repo, &["tag", "side", "HEAD"]);
    git.merge(&repo, "refs/heads/side", MergeMode::NoFf)
        .unwrap();
    assert!(repo.join("extra").exists());
}

#[test]
fn settles_a_conflicting_stash_pop_and_backs_out_of_a_squash() {
    let f = Fixture::new("stash");
    let repo = diverged(&f);
    let git = f.runner();
    f.write(&repo, "file", "stashed\n");
    git.stash_save(&repo, "wip", false).unwrap();
    f.commit(&repo, "file", "moved on\n");
    let stash = git.stashes(&repo).unwrap().remove(0);
    assert!(git.stash(&repo, "pop", &stash).is_err());
    assert_eq!(git.conflict_labels(&repo).unwrap().1, "Stash");
    git.take_side(&repo, "file".as_ref(), true).unwrap();
    assert_eq!(read(&repo, "file"), "stashed\n");
    assert_eq!(
        git.stashes(&repo).unwrap().len(),
        1,
        "kept after a conflict"
    );

    f.git(&repo, &["reset", "-q", "--hard"]);
    assert!(git.merge(&repo, "side", MergeMode::Squash).is_err());
    assert!(git.squash_pending(&repo));
    git.abort_squash(&repo).unwrap();
    assert!(!git.squash_pending(&repo));
    assert_eq!(git.changes(&repo).unwrap(), []);
}

#[test]
fn tells_which_side_deleted_a_file() {
    let f = Fixture::new("which side");
    let repo = diverged(&f);
    let git = f.runner();
    let sides = || git.conflict_sides(&repo, "file".as_ref()).unwrap();

    assert!(git.merge(&repo, "side", MergeMode::NoFf).is_err());
    assert_eq!(sides(), (true, true));
    git.proceed(&repo, Operation::Merge, Proceed::Abort)
        .unwrap();

    f.git(&repo, &["switch", "-q", "-c", "gone", "HEAD~1"]);
    f.git(&repo, &["rm", "-q", "file"]);
    f.git(&repo, &["commit", "-q", "-m", "gone"]);
    f.git(&repo, &["switch", "-q", "main"]);
    assert!(git.merge(&repo, "gone", MergeMode::NoFf).is_err());
    assert_eq!(sides(), (true, false));
    git.proceed(&repo, Operation::Merge, Proceed::Abort)
        .unwrap();

    f.git(&repo, &["switch", "-q", "gone"]);
    assert!(git.merge(&repo, "main", MergeMode::NoFf).is_err());
    assert_eq!(sides(), (false, true));
}

#[test]
fn reads_the_three_sides_of_a_conflicted_file() {
    let f = Fixture::new("three way");
    let repo = diverged(&f);
    let git = f.runner();
    assert!(git.merge(&repo, "side", MergeMode::NoFf).is_err());

    let three = git.three_way(&repo, "file".as_ref()).unwrap();
    let sides = three.parts.iter().find_map(|part| match part {
        Part::Conflict {
            current,
            base,
            incoming,
            ..
        } => Some((current.as_slice(), base.as_slice(), incoming.as_slice())),
        Part::Text(_) => None,
    });
    let (current, base, incoming) = sides.unwrap();
    assert_eq!((current, incoming), (&b"mine\n"[..], &b"theirs\n"[..]));
    assert!(base != current && base != incoming);

    let disk = std::fs::read(repo.join("file")).unwrap();
    assert!(three.untouched(&disk));
    let mut edited = disk;
    edited.extend_from_slice(b"by hand\n");
    assert!(!three.untouched(&edited));
    assert!(!repo.join(".git").read_dir().unwrap().any(|entry| {
        let name = entry.unwrap().file_name();
        name.to_string_lossy().starts_with("keel-merge")
    }));
}

#[test]
fn a_file_both_sides_added_has_no_base() {
    let f = Fixture::new("three added");
    let (_, repo) = f.origin_and_clone();
    f.git(&repo, &["switch", "-q", "-c", "side"]);
    f.commit(&repo, "new", "theirs\n");
    f.git(&repo, &["switch", "-q", "main"]);
    f.commit(&repo, "new", "mine\n");
    let git = f.runner();
    assert!(git.merge(&repo, "side", MergeMode::NoFf).is_err());
    let three = git.three_way(&repo, "new".as_ref()).unwrap();
    assert!(three.parts.iter().any(|part| matches!(
        part,
        Part::Conflict { base, .. } if base.is_empty()
    )));
}
