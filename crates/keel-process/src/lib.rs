//! Starting and stopping process trees, shared by the crates that run programs.

use std::io;
use std::process::{Child, Command};
#[cfg(unix)]
use std::{
    process::Stdio,
    thread,
    time::{Duration, Instant},
};

/// Sets `command` up to start its own process tree, without a terminal or
/// console window.
pub fn isolate(command: &mut Command) {
    // A new session, not just a new process group: without a controlling terminal
    // the interactive shell is not stopped by job control, and ssh cannot prompt
    // on the terminal behind the app's back.
    #[cfg(unix)]
    // SAFETY: setsid is async-signal-safe and touches no memory.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(command, || {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(command, CREATE_NO_WINDOW);
    }
}

/// Stops the process tree. On unix the processes first get SIGTERM (git removes its
/// lock files then) and are killed after a grace period.
///
/// Only for a child that was started after [`isolate`].
pub fn stop(child: &mut Child) -> io::Result<()> {
    #[cfg(unix)]
    {
        signal_group(child.id(), "-TERM");
        let grace = Instant::now() + Duration::from_secs(2);
        while child.try_wait()?.is_none() && Instant::now() < grace {
            thread::sleep(Duration::from_millis(10));
        }
        signal_group(child.id(), "-KILL");
    }
    #[cfg(windows)]
    {
        let mut taskkill = Command::new("taskkill");
        taskkill.args(["/T", "/F", "/PID", &child.id().to_string()]);
        std::os::windows::process::CommandExt::creation_flags(&mut taskkill, 0x0800_0000);
        let _ = taskkill.status();
    }
    let _ = child.kill();
    child.wait()?;
    Ok(())
}

#[cfg(unix)]
fn signal_group(pid: u32, signal: &str) {
    let _ = Command::new("/bin/kill")
        .args([signal, "--", &format!("-{pid}")])
        .stderr(Stdio::null())
        .status();
}
