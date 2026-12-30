#![allow(clippy::string_slice, reason = "test code")]

use keel_git::{Kind, RefKind, Reset, Search};

mod common;
use common::Fixture;

#[test]
fn reads_history_with_merges_searches_and_commit_contents() {
    let f = Fixture::new("history");
    let (_, repo) = f.origin_and_clone();
    let git = f.runner();
    f.git(&repo, &["switch", "-q", "-c", "side"]);
    f.commit(&repo, "other", "side work");
    f.git(&repo, &["switch", "-q", "main"]);
    f.commit(&repo, "file", "main work");
    f.git(&repo, &["merge", "-q", "--no-ff", "--no-edit", "side"]);
    f.git(&repo, &["tag", "-a", "-m", "release", "v1"]);

    let log = git.log(&repo, &[], &Search::None, 100).unwrap();
    assert_eq!(log.len(), 4);
    assert_eq!(log[0].parents.len(), 2);
    let find = |search: Search| git.log(&repo, &[], &search, 100).unwrap().len();
    assert_eq!(find(Search::Message("SIDE".into())), 2);
    assert_eq!(find(Search::Author("nobody".into())), 0);
    assert_eq!(find(Search::Path("other".into())), 1);
    assert_eq!(find(Search::Hash(log[0].oid[..8].into())), 1);
    assert_eq!(find(Search::Hash("zzzz".into())), 0);
    for search in [
        Search::None,
        Search::Message("SIDE".into()),
        Search::Author("nobody".into()),
        Search::Path("other".into()),
        Search::Hash(log[0].oid[..8].into()),
        Search::Hash("zzzz".into()),
    ] {
        let listed = git.log(&repo, &[], &search, 100).unwrap().len();
        assert_eq!(git.count_commits(&repo, &[], &search).unwrap(), listed);
    }
    assert_eq!(
        git.log(&repo, &["refs/heads/side".into()], &Search::None, 100)
            .unwrap()
            .len(),
        2
    );

    let refs = git.references(&repo).unwrap();
    let tag = refs.iter().find(|r| r.name == "v1").unwrap();
    assert_eq!((tag.kind, &tag.oid), (RefKind::Tag, &log[0].oid));
    let main = refs.iter().find(|r| r.name == "main").unwrap();
    assert!(main.head && main.upstream.as_deref() == Some("origin/main"));
    assert_eq!(main.track, ">");
    assert!(!refs.iter().any(|r| r.name == "origin/HEAD"));

    // A merge is shown against its first parent; the first commit is all new.
    let merge = &log[0];
    let changes = git
        .revision_changes(&repo, Some(&merge.parents[0]), &merge.oid)
        .unwrap();
    assert_eq!(changes[0].path.to_str(), Some("other"));
    assert_eq!(changes[0].staged, Some(Kind::Added));
    let root = log.last().unwrap();
    let changes = git.revision_changes(&repo, None, &root.oid).unwrap();
    assert_eq!(changes[0].staged, Some(Kind::Added));
    let diff = git
        .revision_diff(&repo, None, &root.oid, &changes[0])
        .unwrap();
    assert!(String::from_utf8_lossy(&diff).contains("@@"));
    assert_eq!(git.message(&repo, &root.oid).unwrap(), root.subject);
}

#[test]
fn a_repository_without_commits_is_empty_not_an_error() {
    let f = Fixture::new("unborn");
    let (_, clone) = f.origin_and_clone();
    let repo = clone.with_file_name("fresh");
    f.git(&clone, &["init", "-q", "-b", "main", "../fresh"]);
    let git = f.runner();
    assert_eq!(git.references(&repo).unwrap(), []);
    assert_eq!(git.stashes(&repo).unwrap(), []);
    assert_eq!(git.log(&repo, &[], &Search::None, 10).unwrap(), []);
}

#[test]
fn manages_branches_tags_and_stashes() {
    let f = Fixture::new("manage");
    let (origin, repo) = f.origin_and_clone();
    let git = f.runner();
    let names = || -> Vec<String> {
        git.references(&repo)
            .unwrap()
            .into_iter()
            .map(|r| r.full)
            .collect()
    };

    assert!(git.create_branch(&repo, "-x", "HEAD", false).is_err());
    assert!(git.create_branch(&repo, "a..b", "HEAD", false).is_err());
    git.create_branch(&repo, "topic", "HEAD", true).unwrap();
    f.commit(&repo, "file", "unmerged");
    f.git(&repo, &["switch", "-q", "main"]);
    git.rename_branch(&repo, "topic", "feature").unwrap();
    git.set_upstream(&repo, "feature", "origin/main").unwrap();
    assert!(git.delete_branch(&repo, "feature", false).is_err());
    git.delete_branch(&repo, "feature", true).unwrap();
    assert!(!names().contains(&"refs/heads/feature".to_owned()));

    git.create_tag(&repo, "v2", "HEAD", "").unwrap();
    git.push_tag(&repo, "v2").unwrap();
    assert_eq!(f.git(&origin, &["tag"]), "v2");
    git.delete_tag(&repo, "v2").unwrap();
    assert!(!names().contains(&"refs/tags/v2".to_owned()));

    f.write(&repo, "file", "changed");
    f.write(&repo, "new", "x");
    git.stash_save(&repo, "wip", true).unwrap();
    assert_eq!(git.changes(&repo).unwrap(), []);
    let stash = git.stashes(&repo).unwrap().remove(0);
    assert!(stash.message.ends_with("wip"), "{}", stash.message);
    assert_eq!(stash.parents.len(), 3);
    let untracked = git
        .revision_changes(&repo, None, &stash.parents[2])
        .unwrap();
    assert_eq!(untracked[0].path.to_str(), Some("new"));

    // A stale entry must not drop another stash.
    f.write(&repo, "file", "later");
    git.stash_save(&repo, "", false).unwrap();
    assert!(git.stash(&repo, "drop", &stash).is_err());
    assert_eq!(git.stashes(&repo).unwrap().len(), 2);
    let older = git.stashes(&repo).unwrap().remove(1);
    git.stash(&repo, "pop", &older).unwrap();
    assert_eq!(git.changes(&repo).unwrap().len(), 2);
}

#[test]
fn resets_and_reverts() {
    let f = Fixture::new("undo");
    let (_, repo) = f.origin_and_clone();
    let git = f.runner();
    let head = || f.git(&repo, &["rev-parse", "HEAD"]);
    f.commit(&repo, "file", "two");
    let two = head();
    f.commit(&repo, "file", "three");

    // Reverting `two` under `three` conflicts and waits to be resolved.
    let three = head();
    assert!(git.revert(&repo, &two, false).is_err());
    assert_eq!(head(), three);
    git.proceed(&repo, keel_git::Operation::Revert, keel_git::Proceed::Abort)
        .unwrap();
    assert_eq!(git.changes(&repo).unwrap(), []);

    git.revert(&repo, &three, false).unwrap();
    assert_eq!(std::fs::read_to_string(repo.join("file")).unwrap(), "two");

    git.reset(&repo, &two, Reset::Soft).unwrap();
    assert_eq!(head(), two);
    git.reset(&repo, &two, Reset::Hard).unwrap();
    assert_eq!(git.changes(&repo).unwrap(), []);
    git.reset(&repo, "HEAD~1", Reset::Mixed).unwrap();
    assert_eq!(
        git.changes(&repo).unwrap()[0].unstaged,
        Some(Kind::Modified)
    );

    // A merge is undone against its first parent.
    git.reset(&repo, "HEAD", Reset::Hard).unwrap();
    f.git(&repo, &["switch", "-q", "-c", "side"]);
    f.commit(&repo, "extra", "x");
    f.git(&repo, &["switch", "-q", "main"]);
    f.git(&repo, &["merge", "-q", "--no-ff", "--no-edit", "side"]);
    git.revert(&repo, "HEAD", true).unwrap();
    assert!(!repo.join("extra").exists());
}

#[test]
fn manages_remotes_without_showing_credentials() {
    let f = Fixture::new("remotes");
    let (_, repo) = f.origin_and_clone();
    let git = f.runner();
    let secret = "https://user:hunter2@example.invalid/x.git";
    assert!(git.add_remote(&repo, "-x", secret).is_err());
    assert!(git.add_remote(&repo, "ok", "--upload-pack=x").is_err());
    git.add_remote(&repo, "other", secret).unwrap();
    git.rename_remote(&repo, "other", "mirror").unwrap();
    let remotes = git.remotes(&repo).unwrap();
    let mirror = remotes.iter().find(|r| r.name == "mirror").unwrap();
    assert!(!mirror.url.contains("hunter2"), "{}", mirror.url);
    assert!(mirror.url.contains("example.invalid"));
    git.set_remote_url(&repo, "mirror", "../origin").unwrap();
    assert_eq!(f.git(&repo, &["remote", "get-url", "mirror"]), "../origin");
    git.remove_remote(&repo, "mirror").unwrap();
    assert_eq!(git.remotes(&repo).unwrap().len(), 1);
}

#[test]
fn tells_when_and_by_whom_a_ref_was_made() {
    let f = Fixture::new("refdates");
    let (_, repo) = f.origin_and_clone();
    let git = f.runner();
    f.git(&repo, &["tag", "light"]);
    git.create_tag(&repo, "annotated", "HEAD", "notes").unwrap();
    let refs = git.references(&repo).unwrap();
    let find = |name: &str| refs.iter().find(|r| r.name == name).unwrap();
    for name in ["light", "annotated", "main", "origin/main"] {
        assert!(find(name).time > 0, "{name}");
        assert_eq!(find(name).author, "t", "{name}");
    }
    assert_eq!(find("annotated").subject, "notes");
}
