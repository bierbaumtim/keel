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
