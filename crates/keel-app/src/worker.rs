//! The threads started for blocking work: git, builds and ending plugins.

use std::sync::Arc;
use std::thread;

thread_local! {
    /// One more owner for each running worker of this UI thread.
    static RUNNING: Arc<()> = Arc::default();
}

pub(crate) fn spawn(work: impl FnOnce() + Send + 'static) {
    let running = RUNNING.with(Arc::clone);
    thread::spawn(move || {
        let _running = running;
        work();
    });
}

/// Whether no worker runs, so none of their processes holds a folder.
#[cfg(test)]
pub(crate) fn is_idle() -> bool {
    RUNNING.with(|running| Arc::strong_count(running) == 1)
}
