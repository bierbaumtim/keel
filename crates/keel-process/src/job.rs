//! A Windows job object: the processes of one tree, which are killed together,
//! also when this app dies.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::Child;
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    SetInformationJobObject, TerminateJobObject,
};

/// Processes of one job that are listed.
const MAX_PROCESSES: usize = 1024;

#[derive(Debug)]
pub struct Job(OwnedHandle);

fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

impl Job {
    /// Puts `child` and everything it starts from now on into a new job.
    // shortcut: assigned after the start, so a grandchild started in between
    // escapes; start suspended if that ever happens.
    pub fn new(child: &Child) -> io::Result<Self> {
        // SAFETY: no attributes and no name; the handle is checked and owned.
        let job = unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            Self(OwnedHandle::from_raw_handle(handle))
        };
        // SAFETY: a plain struct of numbers, valid when zeroed.
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: both handles are open and `limits` has the size passed.
        unsafe {
            check(SetInformationJobObject(
                job.handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            ))?;
            check(AssignProcessToJobObject(
                job.handle(),
                child.as_raw_handle(),
            ))?;
        }
        Ok(job)
    }

    fn handle(&self) -> *mut core::ffi::c_void {
        self.0.as_raw_handle()
    }

    /// The processes that are still running.
    pub fn pids(&self) -> io::Result<Vec<u32>> {
        // `usize` elements for the alignment of the list, which has two `u32`
        // counts and then the IDs.
        let mut buffer = vec![0usize; MAX_PROCESSES + 2];
        // SAFETY: the buffer is as large as said and aligned for the list, and
        // no more IDs are read than fit into it.
        unsafe {
            check(QueryInformationJobObject(
                self.handle(),
                JobObjectBasicProcessIdList,
                buffer.as_mut_ptr().cast(),
                size_of_val(buffer.as_slice()) as u32,
                std::ptr::null_mut(),
            ))?;
            let list = buffer.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
            let count = ((*list).NumberOfProcessIdsInList as usize).min(MAX_PROCESSES);
            let first = (&raw const (*list).ProcessIdList).cast::<usize>();
            Ok(std::slice::from_raw_parts(first, count)
                .iter()
                .map(|&id| id as u32)
                .collect())
        }
    }

    /// Kills all of them and waits a moment until they are gone.
    pub fn terminate(&self) -> io::Result<()> {
        // SAFETY: the handle is open.
        check(unsafe { TerminateJobObject(self.handle(), 1) })?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.pids()?.is_empty() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::process::{Command, Stdio};

    use super::*;

    #[test]
    fn lists_and_kills_the_tree() {
        let mut command = Command::new("cmd");
        command
            .args(["/C", "ping -n 30 127.0.0.1"])
            .stdout(Stdio::null());
        crate::isolate(&mut command);
        let mut child = command.spawn().unwrap();
        let job = Job::new(&child).unwrap();
        assert!(job.pids().unwrap().contains(&child.id()));
        job.terminate().unwrap();
        assert!(job.pids().unwrap().is_empty());
        child.wait().unwrap();
    }
}
