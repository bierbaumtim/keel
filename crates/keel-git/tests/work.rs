#![allow(clippy::panic, reason = "test code")]

use keel_git::{Apply, Area, Change, Kind, Line, Saved, Source};
use std::path::Path;

mod common;
use common::Fixture;

fn find<'a>(changes: &'a [Change], path: &str) -> &'a Change {
    changes
        .iter()
        .find(|change| change.path.to_str() == Some(path))
        .unwrap_or_else(|| panic!("no {path} in {changes:?}"))
}

#[test]
fn stages_unstages_and_discards_single_lines() {
    let f = Fixture::new("lines");
    let (_, repo) = f.origin_and_clone();
    let original: String = (1..=20).map(|n| format!("line {n}\r\n")).collect();
    f.commit(&repo, "file", &original);
    let edited = original
        .replace("line 2\r\n", "two\r\n")
        .replace("line 3\r\n", "three\r\n")
        .replace("line 18\r\n", "line 18\r\nextra\r\n");
    f.write(&repo, "file", &edited);
    let git = f.runner();
    let change = find(&git.changes(&repo).unwrap(), "file").clone();

    let diff = git.diff(&repo, &change, Area::Unstaged).unwrap();
    let hunks = keel_git::hunks(&diff);
    assert_eq!(hunks.len(), 2);
    // Only the change of line 2, not of line 3.
    git.apply_lines(&repo, &diff, Apply::Stage, |line| {
        matches!(line, Line::Removed(2) | Line::Added(2))
    })
    .unwrap();
    let index = f.git(&repo, &["show", ":file"]);
    assert!(index.contains("two\r\nline 3\r") || index.contains("line 3\r"));
    assert!(index.contains("two") && !index.contains("three") && !index.contains("extra"));

    // The second hunk as a whole.
    let diff = git.diff(&repo, &change, Area::Unstaged).unwrap();
    let last = keel_git::hunks(&diff).pop().unwrap().lines;
    git.apply_lines(&repo, &diff, Apply::Stage, |line| last.contains(&line))
        .unwrap();
    assert!(f.git(&repo, &["show", ":file"]).contains("extra"));

    // Unstage the added line again.
    let staged = git.diff(&repo, &change, Area::Staged).unwrap();
    let added = keel_git::hunks(&staged).pop().unwrap().lines;
    git.apply_lines(&repo, &staged, Apply::Unstage, |line| added.contains(&line))
        .unwrap();
    let index = f.git(&repo, &["show", ":file"]);
    assert!(index.contains("two") && !index.contains("extra"));

    // Discard only the added line in the working tree; `three` stays.
    let diff = git.diff(&repo, &change, Area::Unstaged).unwrap();
    let added = keel_git::hunks(&diff).pop().unwrap().lines;
    git.apply_lines(&repo, &diff, Apply::Discard, |line| added.contains(&line))
        .unwrap();
    let now = std::fs::read_to_string(repo.join("file")).unwrap();
    assert_eq!(now, edited.replace("extra\r\n", ""));
}

#[test]
fn stages_lines_of_new_files_and_files_without_final_newline() {
    let f = Fixture::new("newline");
    let (_, repo) = f.origin_and_clone();
    f.write(&repo, "file", "one\ntwo");
    f.write(&repo, "new [1].txt", "a\nb\n");
    let git = f.runner();
    let changes = git.changes(&repo).unwrap();

    let change = find(&changes, "file");
    let diff = git.diff(&repo, change, Area::Unstaged).unwrap();
    git.apply_lines(&repo, &diff, Apply::Stage, |_| true)
        .unwrap();
    assert_eq!(f.git(&repo, &["show", ":file"]), "one\ntwo");

    let new = find(&changes, "new [1].txt");
    assert_eq!(new.unstaged, Some(Kind::Untracked));
    let diff = git.diff(&repo, new, Area::Unstaged).unwrap();
    assert!(String::from_utf8_lossy(&diff).contains("+a"));
    git.stage(&repo, std::slice::from_ref(new)).unwrap();
    assert_eq!(git.blob(&repo, "", &new.path).unwrap().unwrap(), b"a\nb\n");
    assert_eq!(git.blob(&repo, "HEAD", &new.path).unwrap(), None);
}

#[test]
fn stages_commits_amends_renames_and_discards_files() {
    let f = Fixture::new("commit");
    let (_, repo) = f.origin_and_clone();
    let git = f.runner();
    f.git(&repo, &["mv", "file", "moved"]);
    f.write(&repo, "scratch", "x");
    let changes = git.changes(&repo).unwrap();
    let moved = find(&changes, "moved");
    assert_eq!(moved.staged, Some(Kind::Renamed));
    git.unstage(&repo, std::slice::from_ref(moved)).unwrap();
    let changes = git.changes(&repo).unwrap();
    assert_eq!(find(&changes, "file").unstaged, Some(Kind::Deleted));
    git.stage(&repo, &changes).unwrap();

    git.commit(&repo, "subject\n\nbody", false, true).unwrap();
    let message = git.last_message(&repo).unwrap();
    assert!(
        message.starts_with("subject\n\nbody\n\nSigned-off-by: t "),
        "{message}"
    );
    git.commit(&repo, "better", true, false).unwrap();
    assert_eq!(git.last_message(&repo).unwrap(), "better");
    assert!(git.commit(&repo, "nothing staged", false, false).is_err());

    f.write(&repo, "moved", "changed");
    f.write(&repo, "junk", "x");
    git.discard(&repo, &git.changes(&repo).unwrap()).unwrap();
    assert_eq!(git.changes(&repo).unwrap(), []);
    assert!(!repo.join("junk").exists());
}

#[test]
fn pushes_with_upstream_and_only_forces_with_lease() {
    let f = Fixture::new("push");
    let (origin, repo) = f.origin_and_clone();
    let git = f.runner();
    f.git(&repo, &["switch", "-q", "-c", "topic"]);
    f.commit(&repo, "file", "two");
    git.push(&repo, false).unwrap();
    assert_eq!(
        f.git(&origin, &["log", "-1", "--format=%s", "topic"]),
        "two"
    );

    git.commit(&repo, "rewritten", true, false).unwrap();
    assert!(git.push(&repo, false).is_err());
    git.push(&repo, true).unwrap();
    assert_eq!(
        f.git(&origin, &["log", "-1", "--format=%s", "topic"]),
        "rewritten"
    );

    // Someone else pushed in between: the lease protects their commit.
    f.git(&origin, &["switch", "-q", "topic"]);
    f.commit(&origin, "other", "theirs");
    f.git(&origin, &["switch", "-q", "main"]);
    git.commit(&repo, "again", true, false).unwrap();
    assert!(git.push(&repo, true).is_err());
}

#[test]
fn saves_a_file_unless_it_changed_underneath() {
    let f = Fixture::new("save");
    let (_, repo) = f.origin_and_clone();
    let git = f.runner();
    let path = std::path::Path::new("file");
    let read = std::fs::read(repo.join(path)).unwrap();
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        let permissions = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(repo.join(path), permissions).unwrap();
        || {
            std::fs::metadata(repo.join(path))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        }
    };
    let entries = std::fs::read_dir(&repo).unwrap().count();

    let saved = git.save_file(&repo, path, &read, b"mine\r\n", false);
    assert_eq!(saved.unwrap(), Saved::Written);
    #[cfg(unix)]
    assert_eq!(mode(), 0o755);
    f.write(&repo, "file", "theirs");
    let saved = git.save_file(&repo, path, b"mine\r\n", b"again", false);
    assert_eq!(saved.unwrap(), Saved::ChangedOnDisk);
    assert_eq!(std::fs::read(repo.join(path)).unwrap(), b"theirs");
    git.save_file(&repo, path, b"mine\r\n", b"again", true)
        .unwrap();
    assert_eq!(std::fs::read(repo.join(path)).unwrap(), b"again");
    assert_eq!(
        std::fs::read_dir(&repo).unwrap().count(),
        entries,
        "no leftovers"
    );

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/etc/hosts", repo.join("link")).unwrap();
        let link = std::path::Path::new("link");
        assert!(git.save_file(&repo, link, b"", b"x", true).is_err());
    }
}

#[test]
fn stages_lines_added_after_a_missing_line_break() {
    let f = Fixture::new("no-newline");
    let (_, repo) = f.origin_and_clone();
    f.commit(&repo, "file", "a\nb");
    f.write(&repo, "file", "a\nb\nc\nd\n");
    let git = f.runner();
    let change = find(&git.changes(&repo).unwrap(), "file").clone();
    let diff = git.diff(&repo, &change, Area::Unstaged).unwrap();
    git.apply_lines(&repo, &diff, Apply::Stage, |line| {
        matches!(line, Line::Added(3 | 4))
    })
    .unwrap();
    assert_eq!(f.git(&repo, &["show", ":file"]), "a\nb\nc\nd");

    // Unstaging all of it gives the committed bytes again.
    let staged = git.diff(&repo, &change, Area::Staged).unwrap();
    git.apply_lines(&repo, &staged, Apply::Unstage, |_| true)
        .unwrap();
    assert_eq!(
        f.git(&repo, &["rev-parse", ":file"]),
        f.git(&repo, &["rev-parse", "HEAD:file"])
    );

    // Discarding the added lines leaves `b` with the break it got.
    let diff = git.diff(&repo, &change, Area::Unstaged).unwrap();
    git.apply_lines(&repo, &diff, Apply::Discard, |line| {
        matches!(line, Line::Added(3 | 4))
    })
    .unwrap();
    assert_eq!(std::fs::read(repo.join("file")).unwrap(), b"a\nb\n");
}

#[test]
fn keeps_lines_starting_with_a_hash_in_messages() {
    let f = Fixture::new("hash");
    let (_, repo) = f.origin_and_clone();
    f.write(&repo, "file", "x");
    let git = f.runner();
    let changes = git.changes(&repo).unwrap();
    git.stage(&repo, &changes).unwrap();
    git.commit(&repo, "#42 Fix\n\n# Heading\n", false, false)
        .unwrap();
    assert_eq!(git.last_message(&repo).unwrap(), "#42 Fix\n\n# Heading");
}

#[test]
fn does_not_force_over_commits_that_were_only_fetched() {
    let f = Fixture::new("force-fetched");
    let (origin, repo) = f.origin_and_clone();
    let other = origin.with_file_name("other");
    f.git(
        origin.parent().unwrap(),
        &["clone", "-q", origin.to_str().unwrap(), "other"],
    );
    f.git(&origin, &["config", "receive.denyCurrentBranch", "ignore"]);
    f.commit(&repo, "mine", "1");
    f.commit(&other, "theirs", "2");
    f.git(&other, &["push", "-q"]);
    f.git(&repo, &["fetch", "-q"]);
    let git = f.runner();
    assert!(git.push(&repo, true).is_err());
}

#[test]
fn stages_lines_whatever_the_diff_settings_say() {
    let f = Fixture::new("diff-config");
    let (_, repo) = f.origin_and_clone();
    std::fs::create_dir(repo.join("sub")).unwrap();
    // One of the same name above: where a patch without prefixes would land.
    f.commit(&repo, "file", "x\nsame\ny\n");
    f.commit(&repo, "sub/file", "x\nsame\ny\n");
    f.git(&repo, &["config", "diff.noprefix", "true"]);
    f.git(&repo, &["config", "diff.context", "0"]);
    f.write(&repo, "sub/file", "x\nnew\ny\n");
    let git = f.runner();
    let change = find(&git.changes(&repo).unwrap(), "sub/file").clone();
    let diff = git.diff(&repo, &change, Area::Unstaged).unwrap();
    git.apply_lines(&repo, &diff, Apply::Stage, |_| true)
        .unwrap();
    assert_eq!(f.git(&repo, &["show", ":sub/file"]), "x\nnew\ny");
    assert_eq!(f.git(&repo, &["show", ":file"]), "x\nsame\ny");
}

#[test]
fn stages_unstages_and_discards_more_files_than_one_turn_takes() {
    let f = Fixture::new("many");
    let (_, repo) = f.origin_and_clone();
    let git = f.runner();
    for n in 0..250 {
        f.write(&repo, &format!("new [{n}]"), "x");
    }
    f.write(&repo, "file", "two");
    git.stage(&repo, &git.changes(&repo).unwrap()).unwrap();
    assert!(
        git.changes(&repo)
            .unwrap()
            .iter()
            .all(|c| c.unstaged.is_none())
    );
    git.unstage(&repo, &git.changes(&repo).unwrap()).unwrap();
    assert!(
        git.changes(&repo)
            .unwrap()
            .iter()
            .all(|c| c.staged.is_none())
    );
    git.discard(&repo, &git.changes(&repo).unwrap()).unwrap();
    assert_eq!(git.changes(&repo).unwrap(), []);
}

#[test]
fn unstages_before_the_first_commit() {
    let f = Fixture::new("unborn");
    f.git(&f.root, &["init", "-q", "new"]);
    let repo = f.root.join("new");
    f.write(&repo, "a [1]", "x");
    f.write(&repo, "with space", "x");
    let git = f.runner();
    git.stage(&repo, &git.changes(&repo).unwrap()).unwrap();
    git.unstage(&repo, &git.changes(&repo).unwrap()).unwrap();
    let changes = git.changes(&repo).unwrap();
    assert_eq!(changes.len(), 2);
    assert!(changes.iter().all(|c| c.staged.is_none()));
}

#[test]
fn unstaging_lines_of_a_renamed_file_keeps_the_rename() {
    let f = Fixture::new("rename lines");
    let (_, repo) = f.origin_and_clone();
    let old: String = (1..=20).map(|n| format!("line {n}\n")).collect();
    f.commit(&repo, "old name", &old);
    f.git(&repo, &["mv", "old name", "new name"]);
    let new = old
        .replace("line 2\n", "two\n")
        .replace("line 18\n", "eighteen\n");
    f.write(&repo, "new name", &new);
    f.git(&repo, &["add", "new name"]);
    let git = f.runner();
    let change = find(&git.changes(&repo).unwrap(), "new name").clone();
    assert_eq!(change.staged, Some(Kind::Renamed));

    let diff = git.diff(&repo, &change, Area::Staged).unwrap();
    git.apply_lines(&repo, &diff, Apply::Unstage, |line| {
        matches!(line, Line::Removed(2) | Line::Added(2))
    })
    .unwrap();
    let staged = f.git(&repo, &["show", ":new name"]);
    assert!(staged.contains("line 2\n") && staged.contains("eighteen"));
    assert_eq!(f.git(&repo, &["ls-files", "old name"]), "");

    // All lines: the old content, still under the new name.
    let change = find(&git.changes(&repo).unwrap(), "new name").clone();
    let diff = git.diff(&repo, &change, Area::Staged).unwrap();
    git.apply_lines(&repo, &diff, Apply::Unstage, |_| true)
        .unwrap();
    assert_eq!(f.git(&repo, &["show", ":new name"]), old.trim_end());
    assert_eq!(std::fs::read_to_string(repo.join("new name")).unwrap(), new);
}

#[cfg(unix)]
#[test]
fn does_not_follow_a_linked_folder_out_of_the_repository() {
    let f = Fixture::new("linked folder");
    let (_, repo) = f.origin_and_clone();
    let outside = f.root.join("outside");
    std::fs::create_dir(&outside).unwrap();
    f.write(&outside, "x", "a");
    std::os::unix::fs::symlink(&outside, repo.join("dir")).unwrap();
    let git = f.runner();
    let path = std::path::Path::new("dir/x");
    assert!(git.working_file(&repo, path).is_err());
    assert!(git.save_file(&repo, path, b"a", b"b", true).is_err());
    assert_eq!(std::fs::read(outside.join("x")).unwrap(), b"a");
}

/// Reading side by side must give what the single reads give.
#[test]
fn compares_like_the_single_reads() {
    let f = Fixture::new("compare");
    let (_, repo) = f.origin_and_clone();
    let git = f.runner();
    f.commit(&repo, "kept", "one\ntwo\n");
    f.commit(&repo, "moved", "a\nb\nc\n");
    f.write(&repo, "kept", "staged\ntwo\n");
    f.git(&repo, &["add", "kept"]);
    f.write(&repo, "kept", "unstaged\ntwo\n");
    f.git(&repo, &["mv", "moved", "renamed"]);
    f.write(&repo, "new", "untracked\n");
    let changes = git.changes(&repo).unwrap();
    let blob = |revision: &str, path: &str| git.blob(&repo, revision, Path::new(path)).unwrap();
    let file = |path: &str| git.working_file(&repo, Path::new(path)).unwrap();

    for (path, area, old, new) in [
        ("kept", Area::Staged, blob("HEAD", "kept"), blob("", "kept")),
        ("kept", Area::Unstaged, blob("", "kept"), file("kept")),
        (
            "renamed",
            Area::Staged,
            blob("HEAD", "moved"),
            blob("", "renamed"),
        ),
        ("new", Area::Unstaged, None, file("new")),
    ] {
        let change = find(&changes, path);
        let compared = git
            .compare(&repo, change, &Source::Work(area), true)
            .unwrap();
        assert_eq!(
            (&compared.old, &compared.new),
            (&old, &new),
            "{path} {area:?}"
        );
        assert_eq!(
            compared.patch,
            Some(git.diff(&repo, change, area)),
            "{path} {area:?}"
        );
        let without = git
            .compare(&repo, change, &Source::Work(area), false)
            .unwrap();
        assert_eq!(without.patch, None);
    }

    let first = Source::Revision {
        base: None,
        rev: "HEAD".into(),
    };
    let compared = git
        .compare(&repo, find(&changes, "kept"), &first, true)
        .unwrap();
    assert_eq!((compared.old, compared.new), (None, blob("HEAD", "kept")));
}
