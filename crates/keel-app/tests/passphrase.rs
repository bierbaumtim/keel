//! The whole way with real programs: git starts "ssh", which is `ssh-keygen`
//! here and needs the passphrase of a real key; it starts the built app as
//! askpass, which asks this test.
#![cfg(unix)]

use std::process::Command;
use std::sync::{Arc, Mutex};

use keel_git::{Action, Git, Outcome, Prompt, Question};

#[test]
fn ssh_gets_the_passphrase_from_the_app() {
    let dir = std::env::temp_dir().join(format!("keel passphrase {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = keel_git::normalize(&dir);
    let key = dir.join("key");
    let run = |command: &mut Command| assert!(command.status().unwrap().success());
    run(Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "correct horse", "-f"])
        .arg(&key));
    let repo = dir.join("repo");
    run(Command::new("git").args(["init", "-q"]).arg(&repo));
    run(Command::new("git").arg("-C").arg(&repo).args([
        "remote",
        "add",
        "origin",
        "ssh://git@example.invalid/x.git",
    ]));

    // `ssh-keygen -y` prints the public key only with the right passphrase.
    let ssh = format!("ssh-keygen -y -f '{}' >&2; exit 1;", key.display());
    let env = vec![
        ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ("GIT_SSH_COMMAND".into(), ssh.into()),
        // Without it git runs the command once more to find out what it is.
        ("GIT_SSH_VARIANT".into(), "simple".into()),
    ];
    let git = Git::new(env, Some(env!("CARGO_BIN_EXE_keel").into()));
    let fetch = |answer: Option<&'static str>| {
        let asked = Arc::new(Mutex::new(Vec::<Question>::new()));
        let log = asked.clone();
        let git = git.with_asker(Arc::new(move |question| {
            log.lock().unwrap().push(question);
            answer.map(str::to_owned)
        }));
        let outcome = git.perform(&repo, &Action::Fetch { prune: true });
        let Outcome::Failed(output) = outcome else {
            panic!("{outcome:?}");
        };
        let asked = asked.lock().unwrap().clone();
        (output, asked)
    };

    let (output, asked) = fetch(Some("correct horse"));
    assert!(output.contains("ssh-ed25519 "), "{output}");
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].repo, repo);
    assert!(asked[0].prompt.contains("key"), "{}", asked[0].prompt);
    assert!(!output.contains("correct horse"));

    let (output, asked) = fetch(None);
    assert!(!output.contains("ssh-ed25519 "), "{output}");
    assert_eq!(asked.len(), 1);
    assert_eq!(
        Prompt::refused_in(&output),
        Some(Prompt::Passphrase),
        "{output}"
    );

    std::fs::remove_dir_all(&dir).unwrap();
}

/// Signing a commit: git runs the app as gpg, which asks only while the agent
/// does not know the passphrase.
#[test]
fn gpg_gets_the_passphrase_from_the_app() {
    if Command::new("gpg").arg("--version").output().is_err() {
        eprintln!("gpg is not installed: nothing tested");
        return;
    }
    // Short: the agent's socket lives in here.
    let home = std::path::PathBuf::from(format!("/tmp/kg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let permissions = std::os::unix::fs::PermissionsExt::from_mode(0o700);
    std::fs::set_permissions(&home, permissions).unwrap();
    let run = |command: &mut Command| {
        assert!(command.env("GNUPGHOME", &home).status().unwrap().success());
    };
    let kill_agent = || run(Command::new("gpgconf").args(["--kill", "gpg-agent"]));
    run(Command::new("gpg").args([
        "--batch",
        "--quiet",
        "--pinentry-mode",
        "loopback",
        "--passphrase",
        "correct horse",
        "--quick-gen-key",
        "Keel <keel@example.invalid>",
        "ed25519",
        "sign",
        "never",
    ]));
    kill_agent();
    let repo = home.join("repo");
    run(Command::new("git").args(["init", "-q"]).arg(&repo));
    for (key, value) in [
        ("user.name", "Keel"),
        ("user.email", "keel@example.invalid"),
        ("commit.gpgsign", "true"),
    ] {
        run(Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["config", key, value]));
    }
    std::fs::write(repo.join("file"), "1").unwrap();
    run(Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["add", "file"]));

    let env = vec![
        ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ("GNUPGHOME".into(), home.clone().into()),
        // With it set, a terminal pinentry behaves as under the app.
        ("TERM".into(), "xterm-256color".into()),
    ];
    let git = Git::new(env, Some(env!("CARGO_BIN_EXE_keel").into()));
    let commit = |answer: Option<&'static str>, amend: bool| {
        let asked = Arc::new(Mutex::new(Vec::<Question>::new()));
        let log = asked.clone();
        let git = git.with_asker(Arc::new(move |question| {
            log.lock().unwrap().push(question);
            answer.map(str::to_owned)
        }));
        let result = git.commit(&repo, "signed", amend, false);
        let asked = asked.lock().unwrap().len();
        (result, asked)
    };

    let started = std::time::Instant::now();
    let (result, asked) = commit(None, false);
    // The terminal pinentry gives up at once instead of running into its limit.
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
    assert_eq!(asked, 1);
    let error = result.unwrap_err();
    assert_eq!(
        Prompt::refused_in(&error),
        Some(Prompt::Passphrase),
        "{error}"
    );

    // A mistyped one is asked for again.
    let answers = Mutex::new(vec!["correct horse", "wrong horse"]);
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let log = prompts.clone();
    let typing = git.with_asker(Arc::new(move |question| {
        log.lock().unwrap().push(question.prompt);
        answers.lock().unwrap().pop().map(str::to_owned)
    }));
    let said = typing.commit(&repo, "signed", false, false).unwrap();
    assert!(!said.contains("horse"), "{said}");
    let prompts = prompts.lock().unwrap();
    assert_eq!(prompts.len(), 2);
    assert!(prompts[1].starts_with("Enter passphrase again for GPG key "));
    run(Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["verify-commit", "HEAD"]));

    // The agent remembers it now.
    let (result, asked) = commit(None, true);
    assert_eq!(asked, 0);
    result.unwrap();

    // A pinentry with a window is left to do its job. This one only claims to
    // have a window and knows the passphrase.
    let pinentry = home.join("pinentry");
    let script = "#!/bin/sh\necho OK\nwhile read -r command rest; do\n\
        case $command in\n\
        GETPIN) echo 'D correct horse'; echo OK;;\n\
        BYE) echo OK; exit;;\n\
        *) echo OK;;\n\
        esac\ndone\n";
    std::fs::write(&pinentry, script).unwrap();
    let permissions = std::os::unix::fs::PermissionsExt::from_mode(0o700);
    std::fs::set_permissions(&pinentry, permissions).unwrap();
    let config = format!("pinentry-program {}\n", pinentry.display());
    std::fs::write(home.join("gpg-agent.conf"), config).unwrap();
    kill_agent();
    let (result, asked) = commit(None, true);
    assert_eq!(asked, 0);
    result.unwrap();

    kill_agent();
    std::fs::remove_dir_all(&home).unwrap();
}
