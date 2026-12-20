//! Signing with a GPG key whose passphrase the app asks for.
//!
//! Git runs the app as its `gpg.program`. gpg first signs the way the user set
//! it up, but without a terminal: what the agent knows and a pinentry with a
//! window work as before. Only where a passphrase would have to be typed into a
//! terminal does the app ask for it and hand it to gpg on stdin. The agent
//! caches it as usual; nothing is stored or logged.

use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

/// The gpg the user would be running.
pub(crate) const PROGRAM: &str = "KEEL_GPG";

/// gpg's error codes: it would have had to ask, or was told the wrong one.
const NO_PINENTRY: u32 = 85;
const BAD_PASSPHRASE: u32 = 11;
/// As often as pinentry asks.
const TRIES: usize = 3;

/// Whether these are git's arguments for gpg rather than a prompt for askpass.
pub(crate) fn is_call(args: &[OsString]) -> bool {
    args.first()
        .is_some_and(|arg| arg.as_encoded_bytes().starts_with(b"-"))
}

fn failed_with(status: &[u8], wanted: u32) -> bool {
    String::from_utf8_lossy(status).lines().any(|line| {
        line.strip_prefix("[GNUPG:] FAILURE sign ")
            .and_then(|code| code.trim().parse::<u32>().ok())
            // The upper bits say which part of GnuPG reports it.
            .is_some_and(|code| code & 0xffff == wanted)
    })
}

/// Whether only the app can ask: there is no pinentry, or it is one for the
/// terminal, which git does not have here. A pinentry with a window that was
/// closed stays refused.
fn needs_app(status: &[u8]) -> bool {
    // `PINENTRY_LAUNCHED <pid> <flavor> …`, such as `curses` or `gtk2:curses`.
    let in_terminal = String::from_utf8_lossy(status).lines().any(|line| {
        line.strip_prefix("[GNUPG:] PINENTRY_LAUNCHED ")
            .and_then(|rest| rest.split(' ').nth(1))
            .and_then(|flavor| flavor.rsplit(':').next())
            .is_some_and(|kind| matches!(kind, "curses" | "tty"))
    });
    failed_with(status, NO_PINENTRY) || (in_terminal && status_says(status, "FAILURE sign "))
}

fn status_says(status: &[u8], start: &str) -> bool {
    String::from_utf8_lossy(status).lines().any(|line| {
        line.strip_prefix("[GNUPG:] ")
            .is_some_and(|said| said.starts_with(start))
    })
}

fn gpg(program: &OsStr, args: &[OsString], input: &[u8]) -> io::Result<Output> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // A terminal pinentry must fail, not wait in a terminal left open somewhere.
    // The path cannot exist: on `/dev/null` it spins until the agent ends it.
    #[cfg(unix)]
    command.env("GPG_TTY", "/dev/null/no-terminal");
    let mut child = command.spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        // A gpg that gave up early says why itself.
        let _ = stdin.write_all(input);
    }
    child.wait_with_output()
}

/// What is to be signed, in a file, as stdin takes the passphrase.
fn write_data(data: &[u8]) -> io::Result<PathBuf> {
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|error| io::Error::other(error.to_string()))?;
    let name: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let path = std::env::temp_dir().join(format!("keel-sign-{name}"));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&path)?.write_all(data)?;
    Ok(path)
}

/// Signs what is on stdin. `ask` gets the prompt and returns the passphrase.
fn sign(
    program: &OsStr,
    args: &[OsString],
    mut ask: impl FnMut(&str) -> Option<String>,
) -> io::Result<Output> {
    let mut data = Vec::new();
    io::stdin().read_to_end(&mut data)?;
    let with = |options: &[&str]| -> Vec<OsString> {
        let options = options.iter().map(OsString::from);
        options.chain(args.iter().cloned()).collect()
    };
    let mut output = gpg(program, args, &data)?;
    if output.status.success() || !needs_app(&output.stderr) {
        return Ok(output);
    }
    // Git ends its arguments with the key.
    let key = args.last().map(|key| key.to_string_lossy().into_owned());
    let key = key.unwrap_or_default().replace(['\r', '\n'], " ");
    let file = write_data(&data)?;
    let mut loud = with(&[
        "--batch",
        "--pinentry-mode",
        "loopback",
        "--passphrase-fd",
        "0",
        "-o",
        "-",
    ]);
    loud.push(file.clone().into());
    let mut again = "";
    for _ in 0..TRIES {
        // The app knows these words and shows its own.
        let prompt = format!("Enter passphrase{again} for GPG key {key}: ");
        let Some(secret) = ask(&prompt) else {
            eprintln!("{}{prompt}", crate::runner::PROMPT_MARKER);
            break;
        };
        match gpg(program, &loud, format!("{secret}\n").as_bytes()) {
            Ok(signed) => output = signed,
            Err(error) => {
                let _ = fs::remove_file(&file);
                return Err(error);
            }
        }
        if !failed_with(&output.stderr, BAD_PASSPHRASE) {
            break;
        }
        again = " again";
    }
    let _ = fs::remove_file(&file);
    Ok(output)
}

/// Stands in for gpg. Returns the exit code.
pub(crate) fn program(args: &[OsString], ask: impl FnMut(&str) -> Option<String>) -> i32 {
    let program = std::env::var_os(PROGRAM).unwrap_or_else(|| "gpg".into());
    let signs = args
        .iter()
        .any(|arg| arg.as_encoded_bytes().starts_with(b"-bs"));
    let result = if signs {
        sign(&program, args, ask).and_then(|output| {
            io::stderr().write_all(&output.stderr)?;
            io::stdout().write_all(&output.stdout)?;
            Ok(output.status)
        })
    } else {
        // Verifying needs no passphrase: hand everything through.
        Command::new(&program).args(args).status()
    };
    match result {
        Ok(status) => status.code().unwrap_or(1),
        Err(error) => {
            eprintln!("{}: {error}", program.to_string_lossy());
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BAD_PASSPHRASE, failed_with, needs_app};

    #[test]
    fn asks_only_where_nobody_else_can() {
        let failed = |pinentry: &str, code: u32| {
            let launched = match pinentry {
                "" => String::new(),
                flavor => format!("[GNUPG:] PINENTRY_LAUNCHED 1 {flavor} 1.3.3 /dev/null\n"),
            };
            format!("{launched}[GNUPG:] FAILURE sign {code}\n").into_bytes()
        };
        assert!(needs_app(&failed("curses", 83886381)));
        assert!(needs_app(&failed("tty", 83886179)));
        assert!(needs_app(&failed("gtk2:curses", 83886381)));
        assert!(needs_app(&failed("", 67108949)));
        // Cancelled in a window, and a key that is not there.
        assert!(!needs_app(&failed("qt", 83886179)));
        assert!(!needs_app(&failed("", 17)));
        assert!(!needs_app(
            b"[GNUPG:] PINENTRY_LAUNCHED 1 curses\n[GNUPG:] SIG_CREATED D\n"
        ));
        assert!(failed_with(&failed("", 67108875), BAD_PASSPHRASE));
    }
}
