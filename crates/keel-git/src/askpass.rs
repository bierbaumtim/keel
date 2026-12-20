//! Passing a key passphrase from the app to ssh, or to gpg (see `gpg.rs`).
//!
//! ssh starts the askpass program; that program asks the app over a loopback
//! connection that exists only while one git command runs. Only passphrases are
//! passed on. Nothing is stored or logged.

use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use crate::gpg;
use crate::runner::{PROMPT_MARKER, Prompt};

const ADDRESS: &str = "KEEL_ASKPASS_ADDR";
const TOKEN: &str = "KEEL_ASKPASS_TOKEN";

/// A passphrase ssh or gpg needs for a command on `repo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub repo: PathBuf,
    /// ssh's own text, or ours for gpg; it names the key.
    pub prompt: String,
}

/// Returns the passphrase, or `None` to skip. Called on a background thread and
/// may take as long as the user does.
pub type Asker = Arc<dyn Fn(Question) -> Option<String> + Send + Sync>;

/// Answers the askpass program for the duration of one git command.
pub(crate) struct Server {
    address: SocketAddr,
    token: String,
    /// Number of questions waiting for the user; the timeout rests meanwhile.
    pub waiting: Arc<AtomicUsize>,
    stopped: Arc<AtomicBool>,
}

impl Server {
    pub fn start(asker: Asker, repo: &Path) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|error| io::Error::other(error.to_string()))?;
        let server = Self {
            address: listener.local_addr()?,
            token: random.iter().map(|byte| format!("{byte:02x}")).collect(),
            waiting: Arc::default(),
            stopped: Arc::default(),
        };
        let (token, waiting, stopped) = (
            server.token.clone(),
            server.waiting.clone(),
            server.stopped.clone(),
        );
        let repo = repo.to_owned();
        thread::spawn(move || {
            // After one skip ssh would go on to ask for its next key.
            let mut skipped = false;
            for stream in listener.incoming() {
                if stopped.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(mut stream) = stream else { continue };
                let Some(prompt) = request(&stream, &token) else {
                    continue;
                };
                let mut answer = None;
                if !skipped && Prompt::of(&prompt) == Prompt::Passphrase {
                    waiting.fetch_add(1, Ordering::SeqCst);
                    answer = asker(Question {
                        repo: repo.clone(),
                        prompt,
                    });
                    waiting.fetch_sub(1, Ordering::SeqCst);
                    skipped = answer.is_none();
                }
                let _ = match answer {
                    Some(secret) => write!(stream, "ok\n{secret}\n"),
                    None => stream.write_all(b"no\n"),
                };
            }
        });
        Ok(server)
    }

    pub fn environment(&self) -> [(&'static str, String); 2] {
        [
            (ADDRESS, self.address.to_string()),
            (TOKEN, self.token.clone()),
        ]
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        // Wakes `incoming` so that the thread ends.
        let _ = TcpStream::connect(self.address);
    }
}

/// Reads the token and the prompt; `None` for anyone who does not know the token.
fn request(stream: &TcpStream, token: &str) -> Option<String> {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut lines = BufReader::new(stream.take(8192)).lines();
    (lines.next()?.ok()? == token).then_some(())?;
    lines.next()?.ok()
}

fn ask(address: &str, token: &str, prompt: &str) -> Option<String> {
    let mut stream = TcpStream::connect(address).ok()?;
    write!(stream, "{token}\n{prompt}\n").ok()?;
    let mut lines = BufReader::new(stream).lines();
    (lines.next()?.ok()? == "ok").then_some(())?;
    lines.next()?.ok()
}

/// What the app answers to `prompt`, when it listens.
fn ask_app(prompt: &str) -> Option<String> {
    let address = std::env::var(ADDRESS).ok()?;
    ask(&address, &std::env::var(TOKEN).ok()?, prompt)
}

/// The program git and ssh start to have something asked. As askpass it prints
/// the answer, or reports the refused prompt on stderr and fails; with gpg's
/// arguments it signs. Returns the exit code.
pub fn askpass_program(args: &[OsString]) -> i32 {
    if gpg::is_call(args) {
        return gpg::program(args, ask_app);
    }
    let prompt = args.first().map(|arg| arg.to_string_lossy());
    let prompt = prompt.unwrap_or_default().replace(['\r', '\n'], " ");
    match ask_app(&prompt) {
        Some(secret) if writeln!(io::stdout(), "{secret}").is_ok() => 0,
        _ => {
            eprintln!("{PROMPT_MARKER}{prompt}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[test]
    fn passes_passphrases_only_and_stops_after_a_skip() {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        let asker: Asker = Arc::new(move |question: Question| {
            log.lock().unwrap().push(question.prompt.clone());
            (!question.prompt.contains("skip")).then(|| "s3cret pass".to_owned())
        });
        let server = Server::start(asker, Path::new("/repo")).unwrap();
        let [(_, address), (_, token)] = server.environment();
        let get = |prompt| ask(&address, &token, prompt);

        assert_eq!(
            get("Enter passphrase for key '/k': ").as_deref(),
            Some("s3cret pass")
        );
        // A user name chosen to look like a passphrase prompt is still a password.
        assert_eq!(get("Password for 'https://Enter passphrase@h': "), None);
        assert_eq!(get("Are you sure you want to continue (yes/no)? "), None);
        assert_eq!(ask(&address, "wrong", "Enter passphrase: "), None);
        assert_eq!(get("Enter passphrase for key '/skip': "), None);
        assert_eq!(get("Enter passphrase for key '/next': "), None);
        assert_eq!(asked.lock().unwrap().len(), 2);
    }
}
