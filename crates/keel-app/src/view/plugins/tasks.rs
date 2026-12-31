use std::time::{Duration, Instant};

use keel_plugin_protocol::Task;

/// More open ones of a plugin are refused.
pub(super) const OPEN_TASKS: usize = 10;
/// One progress update per plugin is taken in this time.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

/// The long work a plugin says it is doing.
#[derive(Default)]
pub(super) struct Tasks {
    open: Vec<Task>,
    progressed: Option<Instant>,
}

#[derive(Debug, PartialEq)]
pub(super) enum Taken {
    Changed,
    Dropped,
    Refused,
}

impl Tasks {
    /// A new id starts a task, which is never dropped.
    pub fn put(&mut self, mut task: Task, now: Instant) -> Taken {
        task.progress = task.progress.map(|progress| progress.clamp(0., 1.));
        let Some(held) = self.open.iter_mut().find(|held| held.id == task.id) else {
            if self.open.len() >= OPEN_TASKS {
                return Taken::Refused;
            }
            self.open.push(task);
            return Taken::Changed;
        };
        let last = self.progressed;
        if last.is_some_and(|last| now.duration_since(last) < PROGRESS_EVERY) {
            return Taken::Dropped;
        }
        self.progressed = Some(now);
        *held = task;
        Taken::Changed
    }

    pub fn done(&mut self, id: &str) -> bool {
        let before = self.open.len();
        self.open.retain(|task| task.id != id);
        self.open.len() < before
    }

    pub fn list(&self) -> &[Task] {
        &self.open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str, progress: f32) -> Task {
        Task::new(id, id).progress(progress)
    }

    #[test]
    fn takes_progress_every_100_ms_but_every_start_and_end() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut tasks = Tasks::default();
        assert_eq!(tasks.put(task("a", 0.), at(0)), Taken::Changed);
        assert_eq!(tasks.put(task("a", 0.1), at(1)), Taken::Changed);
        assert_eq!(tasks.put(task("a", 0.2), at(50)), Taken::Dropped);
        assert_eq!(tasks.put(task("b", 0.), at(51)), Taken::Changed);
        assert_eq!(tasks.put(task("b", 0.5), at(60)), Taken::Dropped);
        assert_eq!(tasks.put(task("a", 0.3), at(101)), Taken::Changed);
        assert!(tasks.done("b"));
        assert!(!tasks.done("b"));
        assert_eq!(tasks.list(), [task("a", 0.3)]);
    }

    #[test]
    fn refuses_more_than_10_open_and_keeps_progress_in_range() {
        let now = Instant::now();
        let mut tasks = Tasks::default();
        for i in 0..OPEN_TASKS {
            assert_eq!(tasks.put(task(&i.to_string(), 7.), now), Taken::Changed);
        }
        assert_eq!(tasks.put(task("more", 0.), now), Taken::Refused);
        assert_eq!(tasks.list()[0].progress, Some(1.));
    }
}
