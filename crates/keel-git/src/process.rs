use std::io::{self, Read, Write};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

pub(crate) struct Finished {
    /// `None` if the process was killed (timeout or cancel).
    pub status: Option<ExitStatus>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Runs a command with `input` on stdin (closed otherwise), draining both pipes, and kills its whole
/// process tree after `timeout` or once `cancel` is set. While `waiting` is not
/// zero the user is being asked something and the time does not count.
pub(crate) fn run(
    mut command: Command,
    input: Option<Vec<u8>>,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    waiting: Option<&AtomicUsize>,
) -> io::Result<Finished> {
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    keel_process::isolate(&mut command);

    let mut child = command.spawn()?;
    if let (Some(mut stdin), Some(input)) = (child.stdin.take(), input) {
        // On its own thread: git may write before it has read everything.
        thread::spawn(move || stdin.write_all(&input));
    }
    let (done, finished) = mpsc::channel();
    let stdout = drain(child.stdout.take(), done.clone());
    let stderr = drain(child.stderr.take(), done);

    let started = Instant::now();
    let mut deadline = started + timeout;
    let mut checked = started;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if waiting.is_some_and(|count| count.load(Ordering::SeqCst) > 0) {
            deadline += checked.elapsed();
        }
        checked = Instant::now();
        if Instant::now() >= deadline || cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            keel_process::stop(&mut child, Duration::from_secs(2))?;
            break None;
        }
        // Most calls take a few milliseconds: look often at first, then less.
        let pause = started.elapsed() / 8;
        thread::sleep(pause.clamp(Duration::from_micros(200), Duration::from_millis(10)));
    };

    // A daemonized grandchild (ssh ControlPersist, a credential cache) may keep
    // the pipes open forever, so do not wait for EOF without a limit.
    let grace = Instant::now() + Duration::from_secs(1);
    for _ in 0..2 {
        let _ = finished.recv_timeout(grace.saturating_duration_since(Instant::now()));
    }

    let take = |buffer: Arc<Mutex<Vec<u8>>>| {
        std::mem::take(&mut *buffer.lock().unwrap_or_else(PoisonError::into_inner))
    };
    Ok(Finished {
        status,
        stdout: take(stdout),
        stderr: take(stderr),
    })
}

fn drain(pipe: Option<impl Read + Send + 'static>, done: mpsc::Sender<()>) -> Arc<Mutex<Vec<u8>>> {
    let buffer = Arc::new(Mutex::new(Vec::new()));
    let sink = buffer.clone();
    thread::spawn(move || {
        if let Some(mut pipe) = pipe {
            let mut chunk = [0; 8192];
            while let Ok(read @ 1..) = pipe.read(&mut chunk) {
                sink.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .extend(chunk.iter().take(read));
            }
        }
        let _ = done.send(());
    });
    buffer
}
