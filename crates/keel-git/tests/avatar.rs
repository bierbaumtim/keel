//! Which service is asked about a repository, and with what. The
//! CLIs are stand-ins that write down how they were called.

#![allow(clippy::unwrap_used, reason = "test code")]
#![cfg(unix)]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use common::Fixture;
use keel_git::{Commit, Git};

/// `gh` and `glab` that answer with `json`.
fn runner(f: &Fixture, json: &str) -> Git {
    let bin = f.root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(f.root.join("answer"), json).unwrap();
    for name in ["gh", "glab"] {
        let script = format!(
            "#!/bin/sh\necho \"{name} $* token=$GH_ENTERPRISE_TOKEN$GITLAB_TOKEN\" >> '{0}/calls'\ncat '{0}/answer'\n",
            f.root.display()
        );
        let program = bin.join(name);
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let env = [
        ("PATH", path.as_str()),
        ("GH_ENTERPRISE_TOKEN", "hub"),
        ("GITLAB_TOKEN", "lab"),
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
    ];
    Git::new(
        env.map(|(name, value)| (name.into(), value.into())).into(),
        None,
    )
}

fn calls(f: &Fixture) -> Vec<String> {
    let calls = fs::read_to_string(f.root.join("calls")).unwrap_or_default();
    let _ = fs::remove_file(f.root.join("calls"));
    calls.lines().map(str::to_owned).collect()
}

fn repo_at(f: &Fixture, url: &str) -> (std::path::PathBuf, Commit) {
    let repo = f.root.join("clone");
    if !repo.exists() {
        f.origin_and_clone();
    }
    f.git(&repo, &["remote", "set-url", "origin", url]);
    let commit = newest(&f.runner(), &repo);
    (repo, commit)
}

fn newest(git: &Git, repo: &Path) -> Commit {
    let log = git.log(repo, &["HEAD".into()], &keel_git::Search::None, 1);
    log.unwrap().remove(0)
}

const NO_ACCOUNT: &str = r#"{"data":{"repository":{"object":{"author":{"user":null}}}}}"#;

#[test]
fn asks_the_service_of_the_repository_once_per_author() {
    let f = Fixture::new("avatar hub");
    let git = runner(&f, NO_ACCOUNT);
    let (repo, commit) = repo_at(&f, "git@github.com:o/r.git");
    assert_eq!(git.avatar(&repo, &commit), None);
    let asked = calls(&f);
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(asked[0].starts_with("gh api --hostname github.com graphql "));
    let fields = format!("-f owner=o -f name=r -f oid={} ", commit.oid);
    assert!(asked[0].contains(&fields), "{asked:?}");
    // No account is an answer: another runner of the same app knows it, too.
    assert_eq!(git.clone().avatar(&repo, &commit), None);
    assert!(calls(&f).is_empty());
}

#[test]
fn asks_again_about_a_commit_that_was_not_pushed_yet() {
    let f = Fixture::new("avatar lab");
    let git = runner(
        &f,
        r#"{"data":{"project":{"repository":{"tree":{"lastCommit":null}}}}}"#,
    );
    let (repo, commit) = repo_at(&f, "https://gitlab.com/group/sub/r.git");
    for _ in 0..2 {
        assert_eq!(git.avatar(&repo, &commit), None);
        let asked = calls(&f);
        assert_eq!(asked.len(), 1, "{asked:?}");
        assert!(asked[0].starts_with("glab api --hostname gitlab.com graphql "));
        assert!(
            asked[0].contains("-f path=group/sub/r -f oid="),
            "{asked:?}"
        );
    }
}

#[test]
fn an_own_server_gets_no_login_from_the_environment() {
    let f = Fixture::new("avatar own");
    let git = runner(&f, "{}");
    let (repo, commit) = repo_at(&f, "https://git.example.invalid/o/r");
    assert_eq!(git.avatar(&repo, &commit), None);
    let mut asked = calls(&f);
    // The same for the release notes, here of a GitHub server.
    let (repo, _) = repo_at(&f, "https://github.example.invalid/o/r");
    assert!(git.hosted_releases(&repo).is_err());
    asked.extend(calls(&f));
    let programs: Vec<_> = asked
        .iter()
        .filter_map(|call| call.split(' ').next())
        .collect();
    assert_eq!(programs, ["glab", "gh", "gh"]);
    assert!(
        asked.iter().all(|call| call.ends_with(" token=")),
        "{asked:?}"
    );
}

#[test]
fn asks_nobody_without_a_server() {
    let f = Fixture::new("avatar none");
    let git = runner(&f, NO_ACCOUNT);
    let origin = f.root.join("origin").display().to_string();
    let (repo, commit) = repo_at(&f, &origin);
    assert_eq!(git.avatar(&repo, &commit), None);
    assert!(calls(&f).is_empty());
}
