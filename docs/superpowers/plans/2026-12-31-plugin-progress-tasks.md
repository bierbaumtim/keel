# Plugin Progress Tasks Implementation Plan (phase 3 of 4)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A plugin can show that it is working, and Keel lists what is.

**Architecture:** Three messages. The SDK paces progress; Keel enforces the rate and the limit and draws an indicator in the status bar with a popup list.

**Tech Stack:** `keel-plugin-protocol`, `keel-plugin-sdk`, `keel-app`.

**Spec:** `docs/superpowers/specs/2026-12-31-plugin-protocol-0.2-design.md`. Needs phase 2.

## Global Constraints

- Keel takes one progress update per plugin every 100 ms and drops the others. A start and `task_done` are never dropped.
- At most 10 open tasks per plugin; more are rejected (`rejected`, what `task`). A plugin's tasks go when it exits.
- UI strings in `app.yml` with `en` and `de`. Commits `<type>(<target>): <text>`; never stage `Cargo.lock`.

## Review Focus

- `progress` outside 0..1 or not a number: clamped, or shown without a bar.
- A very long title or detail: cut with an ellipsis, the popup keeps its width.
- A plugin restarted with tasks open: the list is empty afterwards.
- `task_done` for an unknown id: ignored.
- The last value before a pause arrives, so a task does not sit at an old one.

---

### Task 1: Messages and SDK pacing

**Files:** Modify protocol `lib.rs`, SDK `lib.rs` and `runtime.rs`

**Interfaces — Produces:**
```rust
pub struct Task { pub id: String, pub title: String, pub detail: Option<String>,
                  pub progress: Option<f32>, pub cancellable: bool }
// FromPlugin::Task(Task), FromPlugin::TaskDone { id: String }, ToPlugin::CancelTask { id: String }
impl<M> Context<M> { pub fn task(&mut self, task: Task); pub fn task_done(&mut self, id: impl Into<String>); }
// Plugin::cancel_task(&mut self, id: &str, cx) — default does nothing
/// A little over Keel's 100 ms, so that jitter does not get an update dropped.
const PROGRESS_EVERY: Duration = Duration::from_millis(110);
```

- [ ] **Step 1: Failing test** `paces_progress_and_takes_turns`: two tasks, 50 updates each at once, then done for one. On the wire: both starts at once; then at most one update per 110 ms, alternating between the tasks; the last value of each arrives; `task_done` immediately, with no later update for that task.
- [ ] **Step 2:** `cargo test -p keel-plugin-sdk` — FAIL.
- [ ] **Step 3:** The runtime keeps `VecDeque` of task ids with unsent state and uses `recv_timeout` until the next slot while it is not empty.
- [ ] **Step 4:** PASS. Commit `feat(sdk): progress of long work`.

### Task 2: Keel keeps the tasks

**Files:** Create `crates/keel-app/src/view/plugins/tasks.rs`; modify `view/plugins.rs`

**Interfaces — Produces:**
```rust
const OPEN_TASKS: usize = 10;
#[derive(Default)] pub(super) struct Tasks { open: Vec<Task>, progressed: Option<Instant> }
pub(super) enum Taken { Changed, Dropped, Refused }
impl Tasks {
    pub fn put(&mut self, task: Task, now: Instant) -> Taken; // unknown id: a start
    pub fn done(&mut self, id: &str) -> bool;
    pub fn list(&self) -> &[Task];
}
// Keel::plugin_tasks(&self) -> Vec<(String /*plugin id*/, String /*name*/, Task)>
// Keel::cancel_task(&mut self, plugin: &str, id: &str, cx)
```

- [ ] **Step 1: Failing tests** in `tasks.rs`: update within 100 ms `Dropped`, after it `Changed`; a start within 100 ms `Changed`; the 11th start `Refused`; `done` always works. In `plugins/tests.rs`: an exit empties the list; `cancel_task` sends `CancelTask`; a refused start yields `rejected`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement; `Loaded.tasks: Tasks`. **Step 4:** PASS. Commit `feat(keel): keep the tasks of plugins`.

### Task 3: Indicator and list

**Files:** Modify `crates/keel-app/src/view/shell.rs` (`status_bar`), `view/plugins/tasks.rs`, `locales/app.yml`, `docs/PLUGINS.md`, the demo plugin, the skill's `best-practices.md`

**Interfaces — Consumes:** `Keel::plugin_tasks`, `Keel::cancel_task`.

- [ ] **Step 1: Failing UI test** `shows_running_tasks_in_the_status_bar`: no indicator without tasks; with two, the bar shows `t!("tasks_running", n = 2)`; opening it shows plugin name, title, detail, a progress bar (a spinner without `progress`) and a cancel button only for `cancellable`; clicking cancel sends `CancelTask`.
- [ ] **Step 2:** FAIL.
- [ ] **Step 3:** Use `gpui-component`'s `Popover` and `Progress`; rows with `row_hover` and `rounded_md`. Strings `tasks_running` "%{n} tasks" / "%{n} Aufgaben", `task_cancel` "Cancel" / "Abbrechen".
- [ ] **Step 4:** `cargo test`, `cargo clippy --all-targets` — PASS. Start `cargo run -p keel-app` with the demo and look at the bar.
- [ ] **Step 5:** Commit `feat(keel): show what plugins are working on`.
