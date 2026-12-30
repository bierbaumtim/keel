use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};
use std::thread::{self, ScopedJoinHandle};

/// The result of a scoped thread; its panic goes on in the caller.
pub fn joined<T>(thread: ScopedJoinHandle<'_, T>) -> T {
    thread
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// Runs `work` for every job on at most `workers` threads and returns when all
/// are done. Jobs that must not overlap belong into one job.
pub fn run_pool<T: Send>(jobs: Vec<T>, workers: usize, work: impl Fn(T) + Sync) {
    let count = workers.min(jobs.len());
    let queue = Mutex::new(VecDeque::from(jobs));
    thread::scope(|scope| {
        for _ in 0..count {
            scope.spawn(|| {
                loop {
                    let job = queue
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .pop_front();
                    let Some(job) = job else { break };
                    work(job);
                }
            });
        }
    });
}
