use std::path::PathBuf;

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

    let history = git
        .file_history(&repo, "new name".as_ref(), None, 50)
        .unwrap();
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
    let lines = git.blame(&repo, "new name".as_ref(), None).unwrap().0;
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
fn clones_a_tag_and_nothing_else() {
    let f = Fixture::new("clone tag");
    let (origin, _) = f.origin_and_clone();
    f.git(&origin, &["tag", "v1"]);
    f.commit(&origin, "file", "two");
    let (url, git) = (origin.to_str().unwrap(), f.runner());
    let cloned = git.clone_at_tag(url, "v1", &f.root, "old").unwrap();
    assert_eq!(std::fs::read_to_string(cloned.join("file")).unwrap(), "one");
    assert!(git.clone_at_tag(url, "main", &f.root, "branch").is_err());
    assert!(!f.root.join("branch").exists());
    assert!(
        git.clone_at_tag(url, "--upload-pack=x", &f.root, "x")
            .is_err()
    );
    assert!(git.clone_at_tag(url, "missing", &f.root, "none").is_err());
}

#[test]
fn finds_the_newest_tag_of_the_same_kind() {
    let f = Fixture::new("latest tag");
    let (origin, _) = f.origin_and_clone();
    let (url, git) = (origin.to_str().unwrap(), f.runner());
    for tag in [
        "v1.9.0",
        "v1.10.0",
        "protocol/v3.0.0",
        "plugin/dotnet/v0.9.0",
        "plugin/dotnet/v0.10.0",
        "plugin/other/v7.0.0",
    ] {
        f.git(&origin, &["tag", tag]);
    }
    let latest = |like: &str| git.latest_tag(url, like).unwrap();
    assert_eq!(latest("v1.0.0").as_deref(), Some("v1.10.0"));
    assert_eq!(
        latest("plugin/dotnet/v0.1.0").as_deref(),
        Some("plugin/dotnet/v0.10.0")
    );
    assert_eq!(latest("plugin/gone/v1.0.0"), None);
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

#[test]
fn tells_what_a_release_brought() {
    let f = Fixture::new("release");
    let (_, repo) = f.origin_and_clone();
    let git = f.runner();
    f.git(&repo, &["tag", "v1.0.0"]);
    f.write(&repo, "CHANGELOG.md", "## 1.1.0\n- new thing\n");
    f.git(&repo, &["add", "."]);
    f.git(&repo, &["commit", "-qm", "second"]);
    f.git(&repo, &["tag", "-am", "release", "v1.1.0"]);

    let commits = git.release_commits(&repo, "v1.1.0", 10).unwrap();
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].subject, "second");
    assert!(!git.release_commits(&repo, "v1.0.0", 10).unwrap().is_empty());
    let entry = git.changelog_entry(&repo, "v1.1.0").unwrap();
    assert_eq!(entry.text, "- new thing");
    assert!(git.changelog_entry(&repo, "v1.0.0").is_none());
    // A folder as origin names no server to ask.
    assert!(git.hosted_releases(&repo).unwrap().is_empty());
}

#[test]
fn lists_the_files_of_the_working_tree() {
    let f = Fixture::new("files");
    let (_, repo) = f.origin_and_clone();
    let git = f.runner();
    f.write(&repo, ".gitignore", "skipped\n");
    f.write(&repo, "skipped", "x");
    f.write(&repo, "new", "x");
    let files = git.files(&repo).unwrap();
    let has = |name: &str| files.iter().any(|path| path.as_os_str() == name);
    assert!(has("new") && has(".gitignore") && !has("skipped"));
}

#[test]
fn caches_a_remote_as_a_bare_clone_without_blobs() {
    let f = Fixture::new("barecache");
    let (origin, _) = f.origin_and_clone();
    f.git(&origin, &["config", "uploadpack.allowFilter", "true"]);
    let git = f.runner();
    let url = format!("file://{}", origin.display());
    let cache = f.root.join("cache").join("remote");
    git.clone_bare_cache(&url, &cache, false).unwrap();
    assert_eq!(
        f.git(&cache, &["rev-parse", "--is-bare-repository"]),
        "true"
    );
    assert_eq!(
        f.git(&cache, &["config", "remote.origin.partialclonefilter"]),
        "blob:none"
    );
    assert_eq!(f.git(&cache, &["log", "--format=%s", "-1"]), "one");
    assert!(
        git.clone_bare_cache(&url, &cache, false).is_err(),
        "existing target"
    );
    assert!(
        git.clone_bare_cache("--upload-pack=x", &f.root.join("x"), false)
            .is_err()
    );
    assert!(
        git.clone_bare_cache("file:///nowhere", &f.root.join("bad"), false)
            .is_err()
    );
    assert!(!f.root.join("bad").exists());
}

#[test]
fn reads_a_cache_and_never_changes_it() {
    let f = Fixture::new("readcache");
    let (origin, _) = f.origin_and_clone();
    f.git(&origin, &["config", "uploadpack.allowFilter", "true"]);
    std::fs::create_dir(origin.join("src")).unwrap();
    f.commit(&origin, "src/main.rs", "fn main() {}");
    let git = f.runner().cache();
    let url = format!("file://{}", origin.display());
    let cache = f.root.join("cache");
    git.clone_bare_cache(&url, &cache, false).unwrap();
    assert!(keel_git::is_cache(&cache) && !keel_git::is_cache(&origin));
    assert!(git.cache_is_partial(&cache));

    // The overview and the page read it like any repository.
    let snapshot = git.snapshot(&cache).unwrap();
    assert_eq!(snapshot.status.head, keel_git::Head::Branch("main".into()));
    assert_eq!(git.branch_names(&cache).unwrap(), ["main"]);
    assert!(snapshot.last_fetch.is_some());
    let now = git.inspect(&cache);
    assert!(now.snapshot.is_ok() && now.changes.unwrap().is_empty());
    assert!(now.references.unwrap().iter().any(|r| r.name == "main"));

    // Files come from the tree, their contents are fetched when asked for.
    let files = git.tree_files(&cache, "HEAD").unwrap();
    assert_eq!(files, [PathBuf::from("file"), PathBuf::from("src/main.rs")]);
    assert!(git.tree_files(&cache, "--all").is_err());
    let blob = git.blob(&cache, "HEAD", "src/main.rs".as_ref()).unwrap();
    assert_eq!(blob.as_deref(), Some(b"fn main() {}".as_slice()));

    // Blame and the changes of a commit need file contents, fetched on demand.
    let (lines, _) = git.blame(&cache, "src/main.rs".as_ref(), None).unwrap();
    assert_eq!(lines.len(), 1);
    let head = f.git(&cache, &["rev-parse", "HEAD"]);
    let changes = git.revision_changes(&cache, None, &head).unwrap();
    assert_eq!(changes.len(), 1);

    // New commits arrive with a fetch; writing is refused.
    f.commit(&origin, "later", "two");
    let outcome = git.perform(&cache, &Action::Fetch { prune: true });
    assert!(matches!(outcome, Outcome::Done(_)), "{outcome:?}");
    assert_eq!(f.git(&cache, &["log", "--format=%s", "-1"]), "two");
    assert_eq!(
        git.perform(&cache, &Action::Switch("main".into())),
        Outcome::Skipped(keel_git::Skip::ReadOnly)
    );
}

#[test]
fn a_lean_cache_fetches_trees_when_they_are_needed() {
    let f = Fixture::new("leancache");
    let (origin, _) = f.origin_and_clone();
    f.git(&origin, &["config", "uploadpack.allowFilter", "true"]);
    f.commit(&origin, "file", "two");
    let git = f.runner().cache();
    let cache = f.root.join("lean");
    git.clone_bare_cache(&format!("file://{}", origin.display()), &cache, true)
        .unwrap();
    assert!(git.cache_is_partial(&cache));
    assert_eq!(
        f.git(&cache, &["config", "remote.origin.partialclonefilter"]),
        "tree:0"
    );
    let files = git.tree_files(&cache, "HEAD").unwrap();
    assert_eq!(files, [std::path::PathBuf::from("file")]);
    let history = git.file_history(&cache, "file".as_ref(), None, 10).unwrap();
    assert_eq!(history.len(), 2);
    // From an older commit, only what led to it.
    let first = f.git(&cache, &["rev-list", "--max-parents=0", "HEAD"]);
    let history = git
        .file_history(&cache, "file".as_ref(), Some(&first), 10)
        .unwrap();
    assert_eq!(history.len(), 1);
    assert!(
        git.file_history(&cache, "file".as_ref(), Some("--all"), 10)
            .is_err()
    );
}
