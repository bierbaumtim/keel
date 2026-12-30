//! Reading a repository does not run what its config names.

#![allow(clippy::unwrap_used, reason = "test code")]

use std::fs;
use std::path::{Path, PathBuf};

use keel_git::{Apply, Area, Git, Source};

mod common;
use common::Fixture;

/// Defines a filter that leaves a marker when run, for all files of `repo`.
fn trap(f: &Fixture, repo: &Path, name: &str, kinds: &[&str]) -> PathBuf {
    let marker = f.root.join("ran");
    let command = format!("touch '{}'; cat", marker.display());
    for kind in kinds {
        f.git(
            repo,
            &["config", &format!("filter.{name}.{kind}"), &command],
        );
    }
    f.git(
        repo,
        &["config", &format!("filter.{name}.required"), "true"],
    );
    let info = f.git(repo, &["rev-parse", "--absolute-git-dir"]);
    fs::create_dir_all(Path::new(&info).join("info")).unwrap();
    fs::write(
        Path::new(&info).join("info/attributes"),
        format!("* filter={name}\n"),
    )
    .unwrap();
    marker
}

fn read_everything(git: &Git, repo: &Path) {
    git.snapshot(repo).unwrap();
    let change = git.changes(repo).unwrap().remove(0);
    git.diff(repo, &change, Area::Unstaged).unwrap();
    git.blob(repo, "HEAD", "file".as_ref()).unwrap();
    git.blame(repo, "file".as_ref(), None).unwrap();
    git.compare(repo, &change, &Source::Work(Area::Unstaged), true)
        .unwrap();
}

#[test]
fn filters_of_the_repository_do_not_run() {
    // A `=` in the name must not get around the override.
    for (name, kind) in [
        ("x", "clean"),
        ("x", "smudge"),
        ("x", "process"),
        ("a=b", "clean"),
    ] {
        let f = Fixture::new(&format!("guard {name} {kind}"));
        let (_, repo) = f.origin_and_clone();
        let marker = trap(&f, &repo, name, &[kind]);
        f.write(&repo, "file", "two\n");
        read_everything(&f.runner(), &repo);
        assert!(!marker.exists(), "{name} {kind}");
    }
}

#[test]
fn filters_of_a_submodule_do_not_run() {
    let f = Fixture::new("guard submodule");
    let (_, repo) = f.origin_and_clone();
    let sub = repo.join("sub");
    f.git(&repo, &["init", "-q", "-b", "main", "sub"]);
    f.commit(&sub, "inner", "one");
    f.git(&repo, &["add", "sub"]);
    let marker = trap(&f, &sub, "x", &["clean"]);
    f.write(&sub, "inner", "two");
    let git = f.runner();
    git.snapshot(&repo).unwrap();
    git.changes(&repo).unwrap();
    assert!(!marker.exists());
}

#[test]
fn a_blame_does_not_start_the_fsmonitor() {
    let f = Fixture::new("guard fsmonitor");
    let (_, repo) = f.origin_and_clone();
    let marker = f.root.join("ran");
    let command = format!("touch '{}'", marker.display());
    f.git(&repo, &["config", "core.fsmonitor", &command]);
    f.runner().blame(&repo, "file".as_ref(), None).unwrap();
    assert!(!marker.exists());
}

#[test]
fn lines_of_a_file_with_a_disabled_filter_are_not_staged() {
    let f = Fixture::new("guard lines");
    let (_, repo) = f.origin_and_clone();
    trap(&f, &repo, "x", &["clean"]);
    f.write(&repo, "file", "two\n");
    let git = f.runner();
    let change = git.changes(&repo).unwrap().remove(0);
    let diff = git.diff(&repo, &change, Area::Unstaged).unwrap();
    assert!(
        git.apply_lines(&repo, &diff, Apply::Stage, |_| true)
            .is_err()
    );
}

#[test]
fn asking_for_the_sides_of_a_conflict_does_not_start_the_fsmonitor() {
    let f = Fixture::new("guard sides");
    let (_, repo) = f.origin_and_clone();
    let marker = f.root.join("ran");
    let command = format!("touch '{}'", marker.display());
    f.git(&repo, &["config", "core.fsmonitor", &command]);
    f.runner().conflict_sides(&repo, "file".as_ref()).unwrap();
    assert!(!marker.exists());
}
