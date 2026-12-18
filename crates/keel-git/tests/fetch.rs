use std::path::Path;
use std::process::Command;

use keel_git::Git;

/// Setup commands ignore the user's git configuration (signing, hooks, templates).
fn git(dir: &Path, args: &[&str]) {
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", null)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

#[test]
fn fetch_brings_in_new_commits_and_reports_failures() {
    let root = std::env::temp_dir().join(format!("keel fetch test {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (origin, clone) = (root.join("origin"), root.join("clone"));
    std::fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "-q", "-b", "main"]);
    git(&origin, &["commit", "-q", "--allow-empty", "-m", "one"]);
    git(&root, &["clone", "-q", "origin", "clone"]);
    git(&origin, &["commit", "-q", "--allow-empty", "-m", "two"]);

    let runner = Git::default();
    assert!(runner.version().unwrap().unwrap() >= keel_git::MIN_VERSION);
    let output = runner.fetch(&clone).unwrap();
    assert!(output.success, "{}", output.stderr);
    git(
        &clone,
        &["merge-base", "--is-ancestor", "HEAD", "origin/main"],
    );
    git(&clone, &["rev-parse", "--verify", "-q", "origin/main~1"]);

    std::fs::remove_dir_all(&origin).unwrap();
    assert!(!runner.fetch(&clone).unwrap().success);
    std::fs::remove_dir_all(&root).unwrap();
}
