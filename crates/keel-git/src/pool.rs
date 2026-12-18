use std::collections::VecDeque;
use std::sync::Mutex;
use std::thread;

/// Runs `work` for every job on at most `workers` threads and returns when all
/// are done. Jobs that must not overlap belong into one job.
pub fn run_pool<T: Send>(jobs: Vec<T>, workers: usize, work: impl Fn(T) + Sync) {
    let count = workers.min(jobs.len());
    let queue = Mutex::new(VecDeque::from(jobs));
    thread::scope(|scope| {
        for _ in 0..count {
            scope.spawn(|| {
                loop {
                    let job = queue.lock().unwrap().pop_front();
                    let Some(job) = job else { break };
                    work(job);
                }
            });
        }
    });
}
