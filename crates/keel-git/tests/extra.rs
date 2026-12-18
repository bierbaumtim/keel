use keel_git::{Action, Outcome, SubmoduleState};

mod common;
use common::Fixture;

#[test]
fn adds_locks_and_removes_worktrees() {
    let f = Fixture::new("worktrees");
    let (_, repo) = f.origin_and_clone();
    let git = f.runner();
    let other = f.root.join("other tree");
    git.add_worktree(&repo, other.to_str().unwrap(), "feature", true)
        .unwrap();
    let list = git.worktrees(&repo).unwrap();
    assert_eq!(list.len(), 2);
    assert!(list[0].main);
    assert_eq!(list[1].path, keel_git::normalize(&other));
    assert_eq!(list[1].branch.as_deref(), Some("feature"));

    git.lock_worktree(&repo, &other, true).unwrap();
    assert!(git.worktrees(&repo).unwrap()[1].locked.is_some());
    git.lock_worktree(&repo, &other, false).unwrap();

    f.write(&other, "new", "x");
    assert!(git.remove_worktree(&repo, &other, false).is_err());
    assert!(other.exists(), "changes are not thrown away unasked");
    git.remove_worktree(&repo, &other, true).unwrap();
    assert!(!other.exists());

    git.add_worktree(&repo, other.to_str().unwrap(), "feature", false)
        .unwrap();
    std::fs::remove_dir_all(&other).unwrap();
    assert!(git.worktrees(&repo).unwrap()[1].prunable);
    git.prune_worktrees(&repo).unwrap();
    assert_eq!(git.worktrees(&repo).unwrap().len(), 1);
}

#[test]
fn tells_the_state_of_submodules_and_updates_them() {
    let f = Fixture::new("submodules");
    let (origin, repo) = f.origin_and_clone();
    let library = f.root.join("library");
    std::fs::create_dir(&library).unwrap();
    f.git(&library, &["init", "-q", "-b", "main"]);
    f.commit(&library, "lib", "1");
    // Local paths are refused by default; only the test allows them.
    let allow = "protocol.file.allow=always";
    let url = library.to_str().unwrap();
    f.git(
        &origin,
        &["-c", allow, "submodule", "add", "-q", url, "dep"],
    );
    f.git(&origin, &["commit", "-q", "-m", "dep"]);
    f.git(&repo, &["pull", "-q", "--no-recurse-submodules"]);

    let git = f.runner();
    let states = || -> Vec<SubmoduleState> {
        let list = git.submodules(&repo).unwrap();
        list.into_iter().map(|one| one.state).collect()
    };
    assert_eq!(states(), [SubmoduleState::Missing]);
    assert_eq!(git.snapshot(&repo).unwrap().submodules_missing, 1);

    // The app keeps git's refusal of local paths, so this is done by hand.
    f.git(&repo, &["-c", allow, "submodule", "update", "-q", "--init"]);
    assert_eq!(states(), [SubmoduleState::Clean]);
    assert!(matches!(
        git.perform(&repo, &Action::UpdateSubmodules),
        Outcome::Done(_)
    ));
    f.write(&repo.join("dep"), "lib", "2");
    assert_eq!(states(), [SubmoduleState::Changed]);
    assert_eq!(git.snapshot(&repo).unwrap().submodules_changed, 1);
}

#[test]
fn follows_a_renamed_file_and_blames_its_lines() {
    let f = Fixture::new("filehistory");
    let (_, repo) = f.origin_and_clone();
    let git = f.runner();
    f.commit(&repo, "old", "1\n2\n3\n4\n");
    f.git(&repo, &["mv", "old", "new name"]);
    f.git(&repo, &["commit", "-q", "-m", "rename"]);
    f.commit(&repo, "new name", "1\n2\n3\nfour\n");

    let history = git.file_history(&repo, "new name".as_ref(), 50).unwrap();
    let subjects: Vec<&str> = history.iter().map(|(c, _)| c.subject.as_str()).collect();
    assert_eq!(subjects.len(), 3, "{subjects:?}");
    assert_eq!(history[1].1.original.as_deref(), Some("old".as_ref()));
    let (commit, change) = &history[2];
    assert_eq!(change.path.to_str(), Some("old"));
    let parent = commit.parents.first().map(String::as_str);
    assert!(
        !git.revision_diff(&repo, parent, &commit.oid, change)
            .unwrap()
            .is_empty()
    );

    f.write(&repo, "new name", "1\n2\n3\nfour\nfive\n");
    let lines = git.blame(&repo, "new name".as_ref(), None).unwrap();
    assert_eq!(lines.len(), 5);
    assert_eq!(lines[3].summary, "1\n2\n3\nfour".lines().next().unwrap());
    assert!(lines[4].oid.is_none());
}

#[test]
fn clones_and_leaves_nothing_behind_on_failure() {
    let f = Fixture::new("clone");
    let (origin, _) = f.origin_and_clone();
    let git = f.runner();
    let cloned = git
        .clone_repository(origin.to_str().unwrap(), &f.root, "copy")
        .unwrap();
    assert!(cloned.join("file").exists());
    assert!(git.clone_repository("nowhere", &f.root, "copy").is_err());
    assert!(cloned.exists(), "an existing folder is left alone");
    assert!(git.clone_repository("nowhere", &f.root, "none").is_err());
    assert!(!f.root.join("none").exists());
}

#[test]
fn makes_a_folder_a_repository_and_keeps_its_files() {
    let f = Fixture::new("init");
    let git = f.runner();
    let folder = f.root.join("plain folder");
    std::fs::create_dir(&folder).unwrap();
    f.write(&folder, "kept", "x");
    let repo = git.init_repository(&folder).unwrap();
    assert_eq!(git.changes(&repo).unwrap().len(), 1);
    assert!(git.snapshot(&repo).is_ok());
    assert!(git.init_repository(&f.root.join("missing")).is_err());
}
