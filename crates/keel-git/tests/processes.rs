//! How many git processes the frequent reads start. A process costs tens of
//! milliseconds on Windows, so a change that adds one must be a decision.

#![allow(clippy::unwrap_used, reason = "test code")]

mod common;

use std::path::Path;

use common::Fixture;
use keel_git::{Git, Search};

/// The processes `work` starts on a runner that has read `repo` once before.
fn started(git: &Git, repo: &Path, work: impl Fn(&Git)) -> usize {
    git.snapshot(repo).unwrap();
    let before = git.processes_started();
    work(git);
    git.processes_started() - before
}

#[test]
fn reading_a_repository_starts_few_processes() {
    let f = Fixture::new("processes");
    let (_, repo) = f.origin_and_clone();
    let git = f.runner();

    // Filter config, status.
    let snapshot = |git: &Git| {
        git.snapshot(&repo).unwrap();
    };
    assert_eq!(started(&git, &repo, snapshot), 2);

    // Filter config, references, status.
    let inspect = |git: &Git| {
        assert!(git.inspect(&repo).snapshot.is_ok());
    };
    assert_eq!(started(&git, &repo, inspect), 3);

    // Whether there is a commit, then the log.
    let history = |git: &Git| {
        git.log(&repo, &[], &Search::None, 500).unwrap();
    };
    assert_eq!(started(&git, &repo, history), 2);

    let count = |git: &Git| {
        git.count_commits(&repo, &[], &Search::None).unwrap();
    };
    assert_eq!(started(&git, &repo, count), 2);

    f.write(&repo, "file", "two");
    let changes = git.changes(&repo).unwrap();
    // The repository's lock, then the change.
    let stage = |git: &Git| git.stage(&repo, &changes).unwrap();
    assert_eq!(started(&git, &repo, stage), 2);
}

#[test]
fn submodules_are_listed_again_only_after_the_index_changed() {
    let f = Fixture::new("processes index");
    let (_, repo) = f.origin_and_clone();
    let git = f.runner();
    let snapshot = |git: &Git| {
        let before = git.processes_started();
        git.snapshot(&repo).unwrap();
        git.processes_started() - before
    };

    assert_eq!(snapshot(&git), 3);
    assert_eq!(snapshot(&git), 2);
    f.commit(&repo, "another", "content");
    assert_eq!(snapshot(&git), 3);
}
