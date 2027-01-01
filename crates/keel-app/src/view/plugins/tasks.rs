use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use keel_plugin_protocol::Task;
use rust_i18n::t;

use crate::view::Keel;
use crate::view::style::RowHover as _;

/// More open ones of a plugin are refused.
pub(super) const OPEN_TASKS: usize = 10;
/// One progress update per plugin is taken in this time.
pub(super) const PROGRESS_EVERY: Duration = Duration::from_millis(100);

/// The long work a plugin says it is doing.
#[derive(Default)]
pub(super) struct Tasks {
    open: Vec<Task>,
    progressed: Option<Instant>,
    /// The newest of each task that came too soon to be taken.
    held: Vec<Task>,
}

#[derive(Debug, PartialEq)]
pub(super) enum Taken {
    Changed,
    Held,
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
        self.held.retain(|later| later.id != task.id);
        if last.is_some_and(|last| now.duration_since(last) < PROGRESS_EVERY) {
            self.held.push(task);
            return Taken::Held;
        }
        self.progressed = Some(now);
        *held = task;
        Taken::Changed
    }

    /// Takes what was held back, once the time for it has come.
    pub fn release(&mut self, now: Instant) {
        for task in self.held.drain(..) {
            if let Some(open) = self.open.iter_mut().find(|open| open.id == task.id) {
                *open = task;
                self.progressed = Some(now);
            }
        }
    }

    pub fn done(&mut self, id: &str) -> bool {
        self.held.retain(|task| task.id != id);
        let before = self.open.len();
        self.open.retain(|task| task.id != id);
        self.open.len() < before
    }

    pub fn list(&self) -> &[Task] {
        &self.open
    }
}

impl Keel {
    /// The status bar's count of running tasks, which opens their list.
    pub(in crate::view) fn task_indicator(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let tasks = self.plugin_tasks();
        if tasks.is_empty() {
            return None;
        }
        let label = match tasks.len() {
            1 => t!("tasks_running_one"),
            n => t!("tasks_running", n = n),
        };
        let trigger = Button::new("tasks-open")
            .ghost()
            .xsmall()
            .icon(Spinner::new().xsmall())
            .label(label.to_string());
        let keel = cx.weak_entity();
        let popover = Popover::new("tasks")
            .anchor(Anchor::BottomLeft)
            .trigger(trigger)
            .content(move |_, _, cx| {
                let rows = tasks
                    .iter()
                    .map(|(plugin, name, task)| row(plugin, name, task, keel.clone(), cx));
                let list = v_flex()
                    .id("task-list")
                    .w(px(360.))
                    .max_h(px(400.))
                    .overflow_y_scroll()
                    .gap_1()
                    .children(rows.collect::<Vec<_>>());
                #[cfg(test)]
                let list = list.test_support();
                list
            });
        Some(popover)
    }
}

fn row(
    plugin: &str,
    name: &str,
    task: &Task,
    keel: WeakEntity<Keel>,
    cx: &App,
) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    let line = |text: String| div().w_full().min_w_0().truncate().child(text);
    let cancel = task.cancellable.then(|| {
        let (plugin, id) = (plugin.to_owned(), task.id.clone());
        Button::new(SharedString::from(format!("cancel {plugin} {id}")))
            .ghost()
            .xsmall()
            .label(t!("task_cancel").to_string())
            .on_click(move |_, _, cx| {
                let _ = keel.update(cx, |keel, cx| keel.cancel_task(&plugin, &id, cx));
            })
    });
    let bar = SharedString::from(format!("progress {plugin} {}", task.id));
    let state = match task.progress {
        Some(progress) => Progress::new(bar)
            .flex_1()
            .value(progress * 100.)
            .accessibility_label(task.title.clone())
            .into_any_element(),
        None => h_flex()
            .flex_1()
            .child(Spinner::new().small())
            .into_any_element(),
    };
    v_flex()
        .id(SharedString::from(format!("task {plugin} {}", task.id)))
        .gap_1()
        .p_2()
        .rounded_md()
        .row_hover(false, cx)
        .child(line(task.title.clone()))
        .child(line(name.to_owned()).text_xs().text_color(muted))
        .children(
            task.detail
                .clone()
                .map(|detail| line(detail).text_xs().text_color(muted)),
        )
        .child(h_flex().gap_2().child(state).children(cancel))
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI has a `test` macro of its own.
    use super::{Duration, Instant, OPEN_TASKS, Taken, Task, Tasks};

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
        assert_eq!(tasks.put(task("a", 0.2), at(50)), Taken::Held);
        assert_eq!(tasks.put(task("b", 0.), at(51)), Taken::Changed);
        assert_eq!(tasks.put(task("b", 0.5), at(60)), Taken::Held);
        tasks.release(at(101));
        assert_eq!(tasks.list(), [task("a", 0.2), task("b", 0.5)]);
        assert_eq!(tasks.put(task("a", 0.3), at(202)), Taken::Changed);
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
