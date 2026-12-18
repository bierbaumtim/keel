//! Starting and stopping process trees, shared by the crates that run programs.

#[cfg(windows)]
mod job;
#[cfg(windows)]
pub use job::Job;

use std::io;
use std::process::{Child, Command};
use std::time::Duration;
#[cfg(unix)]
use std::{thread, time::Instant};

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

/// Stops the process tree. On unix all of it first gets SIGTERM (git removes its
/// lock files then, a server shuts down) and what is left after `grace` is killed.
///
/// Only for a child that was started after [`isolate`].
pub fn stop(child: &mut Child, grace: Duration) -> io::Result<()> {
    #[cfg(unix)]
    {
        // The group, not only the child: `dotnet run` may exit before its app has.
        let group = -(child.id() as libc::pid_t);
        // SAFETY: kill only sends a signal; 0 asks whether anyone is left.
        let signal = |signal| unsafe { libc::kill(group, signal) == 0 };
        signal(libc::SIGTERM);
        let deadline = Instant::now() + grace;
        // Reaped first, or the child counts as a member as long as it is a zombie.
        while (child.try_wait()?.is_none() || signal(0)) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        signal(libc::SIGKILL);
    }
    #[cfg(windows)]
    {
        // No gentle way without a console, so there is nothing to wait for.
        let _ = grace;
        let mut taskkill = Command::new("taskkill");
        taskkill.args(["/T", "/F", "/PID", &child.id().to_string()]);
        std::os::windows::process::CommandExt::creation_flags(&mut taskkill, 0x0800_0000);
        let _ = taskkill.status();
    }
    let _ = child.kill();
    child.wait()?;
    Ok(())
}
