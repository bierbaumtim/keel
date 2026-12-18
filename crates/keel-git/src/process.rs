use std::io::{self, Read};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

pub(crate) struct Finished {
    /// `None` if the process was killed because it ran out of time.
    pub status: Option<ExitStatus>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Runs a command with closed stdin, draining both pipes, and kills its whole
/// process tree after `timeout`.
pub(crate) fn run(mut command: Command, timeout: Duration) -> io::Result<Finished> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // A new session, not just a new process group: without a controlling terminal
    // the interactive shell is not stopped by job control, and ssh cannot prompt
    // on the terminal behind the app's back.
    #[cfg(unix)]
    // SAFETY: setsid is async-signal-safe and touches no memory.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut command, || {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NO_WINDOW);
    }

    let mut child = command.spawn()?;
    let (done, finished) = mpsc::channel();
    let stdout = drain(child.stdout.take().expect("piped"), done.clone());
    let stderr = drain(child.stderr.take().expect("piped"), done);

    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if Instant::now() >= deadline {
            kill_tree(child.id());
            let _ = child.kill();
            child.wait()?;
            break None;
        }
        thread::sleep(Duration::from_millis(10));
    };

    // A daemonized grandchild (ssh ControlPersist, a credential cache) may keep
    // the pipes open forever, so do not wait for EOF without a limit.
    let grace = Instant::now() + Duration::from_secs(1);
    for _ in 0..2 {
        let _ = finished.recv_timeout(grace.saturating_duration_since(Instant::now()));
    }

    let take = |buffer: Arc<Mutex<Vec<u8>>>| std::mem::take(&mut *buffer.lock().unwrap());
    Ok(Finished {
        status,
        stdout: take(stdout),
        stderr: take(stderr),
    })
}

fn drain(mut pipe: impl Read + Send + 'static, done: mpsc::Sender<()>) -> Arc<Mutex<Vec<u8>>> {
    let buffer = Arc::new(Mutex::new(Vec::new()));
    let sink = buffer.clone();
    thread::spawn(move || {
        let mut chunk = [0; 8192];
        while let Ok(read @ 1..) = pipe.read(&mut chunk) {
            sink.lock().unwrap().extend_from_slice(&chunk[..read]);
        }
        let _ = done.send(());
    });
    buffer
}

fn kill_tree(pid: u32) {
    #[cfg(unix)]
    let _ = Command::new("/bin/kill")
        .args(["-KILL", "--", &format!("-{pid}")])
        .status();
    #[cfg(windows)]
    {
        let mut taskkill = Command::new("taskkill");
        taskkill.args(["/T", "/F", "/PID", &pid.to_string()]);
        std::os::windows::process::CommandExt::creation_flags(&mut taskkill, 0x0800_0000);
        let _ = taskkill.status();
    }
}
