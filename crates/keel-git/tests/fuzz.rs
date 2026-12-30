//! Random input against real repositories. A failing case is shrunk and its
//! seed kept in `proptest-regressions`.

#![allow(clippy::unwrap_used, reason = "test code")]

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use keel_git::{Apply, Area, Git, Line, MergeMode, Proceed, Reset, hunks};
use proptest::prelude::*;
use proptest::sample::select;

mod common;
use common::Fixture;

// Each case starts many git processes. For a longer run set PROPTEST_CASES.
fn config(cases: u32) -> ProptestConfig {
    let longer = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|n| n.parse().ok());
    ProptestConfig {
        cases: longer.unwrap_or(cases),
        max_shrink_iters: 64,
        ..ProptestConfig::default()
    }
}

/// Lines that look like parts of a patch, both line ends, maybe none at the end.
fn content() -> impl Strategy<Value = String> {
    let line = select(vec!["a", "b", "c", "-x", "+y", "@@ -1 +1 @@", "\\ z", ""]);
    (
        proptest::collection::vec(line, 0..7),
        select(vec!["\n", "\r\n"]),
        any::<bool>(),
    )
        .prop_map(|(lines, end, last)| {
            let mut text = format!("k1\nk2\nk3\nk4\nk5\n{}", lines.join(end));
            if last {
                text.push_str(end);
            }
            text
        })
}

fn lines_of(git: &Git, repo: &Path, area: Area) -> Option<(Vec<u8>, Vec<Line>)> {
    let change = git
        .changes(repo)
        .unwrap()
        .into_iter()
        .find(|change| match area {
            Area::Staged => change.staged.is_some(),
            Area::Unstaged => change.unstaged.is_some(),
        })?;
    let diff = git.diff(repo, &change, area).unwrap();
    let lines: Vec<Line> = hunks(&diff).into_iter().flat_map(|h| h.lines).collect();
    Some((diff, lines))
}

/// Selected lines and then the rest must give what the whole file gives, and
/// leave the other side alone.
#[test]
fn any_line_selection_loses_nothing() {
    let f = Fixture::new("fuzz lines");
    let (_, repo) = f.origin_and_clone();
    let git = f.runner();
    let strategy = (
        content(),
        content(),
        select(vec![Apply::Stage, Apply::Unstage, Apply::Discard]),
        any::<bool>(),
        any::<u64>(),
    );
    proptest!(config(32), |((old, new, action, rename, mask) in strategy)| {
        prop_assume!(old != new);
        // Only a staged change can carry a rename.
        let rename = rename && action == Apply::Unstage;
        f.git(&repo, &["reset", "-q", "--hard"]);
        f.git(&repo, &["clean", "-qfd"]);
        f.write(&repo, "f", &old);
        f.git(&repo, &["add", "f"]);
        f.git(&repo, &["commit", "-q", "--allow-empty", "-m", "base"]);
        let name = if rename { "g" } else { "f" };
        if rename {
            f.git(&repo, &["mv", "f", "g"]);
        }
        f.write(&repo, name, &new);
        if action == Apply::Unstage {
            f.git(&repo, &["add", name]);
        }
        let area = if action == Apply::Unstage { Area::Staged } else { Area::Unstaged };
        let index = || git.blob(&repo, "", name.as_ref()).unwrap().unwrap();
        let work = || fs::read(repo.join(name)).unwrap();

        let (diff, lines) = lines_of(&git, &repo, area).unwrap();
        // Git sees too little in common: an added and a deleted file instead.
        prop_assume!(!rename || String::from_utf8_lossy(&diff).contains("rename from"));
        let picked: BTreeSet<usize> = (0..lines.len()).filter(|i| mask >> (i % 64) & 1 == 1).collect();
        let picked: Vec<Line> = picked.into_iter().map(|i| lines[i]).collect();
        git.apply_lines(&repo, &diff, action, |line| picked.contains(&line))
            .map_err(TestCaseError::fail)?;
        if action == Apply::Discard {
            prop_assert_eq!(index(), old.as_bytes());
        } else {
            prop_assert_eq!(work(), new.as_bytes());
        }

        if let Some((diff, _)) = lines_of(&git, &repo, area) {
            // Too little may be left in common: git then reports the two files
            // on their own, and "the rest" is no longer one diff.
            if rename && !String::from_utf8_lossy(&diff).contains("rename from") {
                return Ok(());
            }
            git.apply_lines(&repo, &diff, action, |_| true)
                .map_err(TestCaseError::fail)?;
        }
        let got = if action == Apply::Discard { work() } else { index() };
        let want = if action == Apply::Stage { &new } else { &old };
        prop_assert_eq!(String::from_utf8_lossy(&got), want.as_str());
    });
}

/// Operations that are not meant to throw anything away.
#[derive(Debug, Clone, Copy)]
enum Step {
    Write(u8),
    Stage,
    Unstage,
    Commit,
    Amend,
    Stash,
    Pop,
    Branch,
    Switch,
    Merge,
    Rebase,
    CherryPick,
    Revert,
    Abort,
    ResetSoft,
    ResetMixed,
}

fn step() -> impl Strategy<Value = Step> {
    use Step::*;
    prop_oneof![
        10 => (0..3u8).prop_map(Write),
        8 => select(vec![Stage, Unstage, Commit, Amend, Stash, Pop, Branch, Switch]),
        4 => select(vec![Merge, Rebase, CherryPick, Revert, Abort, ResetSoft, ResetMixed]),
    ]
}

/// Every `tok<n>` line in the working tree, the index or any commit.
fn tokens(f: &Fixture, repo: &Path) -> BTreeSet<String> {
    let mut found = String::new();
    for entry in fs::read_dir(repo).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            found.push_str(&fs::read_to_string(path).unwrap());
            found.push('\n');
        }
    }
    let commits = f.git(repo, &["rev-list", "--all", "--reflog"]);
    let mut command = vec!["grep", "-h", "-E", "tok[0-9]+"];
    command.extend(commits.lines());
    found.push_str(&f.git(repo, &command));
    found
        .lines()
        .filter(|line| line.starts_with("tok"))
        .map(str::to_owned)
        .collect()
}

#[test]
fn no_sequence_of_safe_operations_loses_work() {
    let f = Fixture::new("fuzz steps");
    let repo = f.root.join("repo");
    proptest!(config(24), |(steps in proptest::collection::vec(step(), 1..25))| {
        let _ = fs::remove_dir_all(&repo);
        fs::create_dir(&repo).unwrap();
        f.git(&repo, &["init", "-q", "-b", "main"]);
        f.commit(&repo, "f0", "tok0\n");
        f.git(&repo, &["branch", "b0"]);
        // Something to reset to.
        f.commit(&repo, "f1", "seed\n");
        let git = f.runner();
        let mut written = BTreeSet::from(["tok0".to_owned()]);

        for (number, step) in steps.iter().enumerate() {
            let operation = git.snapshot(&repo).unwrap().operation;
            let branch = git.snapshot(&repo).unwrap().status.head;
            let other = if matches!(&branch, keel_git::Head::Branch(name) if name == "main") {
                "b0"
            } else {
                "main"
            };
            let changes = git.changes(&repo).unwrap();
            // Git refusing is fine; losing something is not.
            match *step {
                // What is written while resolving goes with an abort, as asked.
                Step::Write(file) if operation.is_none() => {
                    let token = format!("tok{}", number + 1);
                    let path = repo.join(format!("f{file}"));
                    let old = fs::read_to_string(&path).unwrap_or_default();
                    fs::write(path, format!("{old}{token}\n")).unwrap();
                    written.insert(token);
                }
                Step::Write(_) => {}
                Step::Stage => drop(git.stage(&repo, &changes)),
                Step::Unstage => drop(git.unstage(&repo, &changes)),
                Step::Commit => drop(git.commit(&repo, "c", false, false)),
                Step::Amend => drop(git.commit(&repo, "a", true, false)),
                Step::Stash => drop(git.stash_save(&repo, "", true)),
                Step::Pop => {
                    if let Some(stash) = git.stashes(&repo).unwrap().first() {
                        drop(git.stash(&repo, "pop", stash));
                    }
                }
                Step::Branch => drop(git.create_branch(&repo, &format!("b{}", number + 1), "HEAD", true)),
                Step::Switch => drop(git.perform(&repo, &keel_git::Action::Switch(other.into()))),
                Step::Merge => drop(git.merge(&repo, other, MergeMode::NoFf)),
                Step::Rebase => drop(git.rebase(&repo, other)),
                Step::CherryPick => drop(git.cherry_pick(&repo, other, false)),
                Step::Revert => drop(git.revert(&repo, "HEAD", false)),
                Step::Abort => {
                    // A resolved file is work an abort is meant to drop; there
                    // is none here, conflicts are never edited.
                    if let Some(operation) = operation {
                        drop(git.proceed(&repo, operation, Proceed::Abort));
                    }
                }
                Step::ResetSoft => drop(git.reset(&repo, "HEAD~1", Reset::Soft)),
                Step::ResetMixed => drop(git.reset(&repo, "HEAD~1", Reset::Mixed)),
            }
            let lost: Vec<String> = written.difference(&tokens(&f, &repo)).cloned().collect();
            prop_assert!(lost.is_empty(), "{lost:?} gone after step {number} {step:?}");
        }
    });
}
