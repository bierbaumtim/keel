# Overview Pull With Local Changes Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The overview pulls changed repositories too, and asks once about those where Git refuses.

**Architecture:** `Action::Pull` stops skipping for local changes and returns `NeedsStash` like `pull_here`. The overview collects those and opens one dialog that runs `Action::PullHere { stash: true }`.

**Tech Stack:** Rust, `gpui-kit` 1.1.0 (no new dependencies).

**Spec:** `docs/superpowers/specs/2026-12-27-overview-pull-stash-design.md`

## Global Constraints

- No stash without the user ticking it and pressing the button.
- A pull that conflicts in the bulk run is aborted; local changes stay.
- New UI strings go into `crates/keel-app/locales/app.yml` with `en` and `de`.
- Branch switch keeps skipping changed repositories.
- Never stage `Cargo.lock`. Commit only if the user asks. Test folders never go into `target/`.

## Review Focus

- A conflicting incoming commit in a changed tree, merge and rebase: aborted, change intact (Task 1).
- Unresolved conflicted files: still skipped, never "needs stash" (Task 1).
- A cancelled run: no dialog (Task 2).
- A second run with an old `NeedsStash` row: only this run's repositories are listed (Task 2).
- Nothing ticked: the run button is disabled (Task 2).

---

### Task 1: Bulk pull tries changed repositories

**Files:**
- Modify: `crates/keel-git/src/actions.rs` (`pull`, `pull_here`)
- Test: `crates/keel-git/tests/repos.rs`

**Interfaces:**
- Produces: `perform(repo, &Action::Pull(mode))` may return `Outcome::NeedsStash(String, Vec<PathBuf>)`.

- [ ] **Step 1: Write the failing tests.**
  - In `pull_ignores_the_users_pull_settings_and_never_stashes`, the dirty case expects `matches!(outcome, Outcome::NeedsStash(_, ref paths) if paths == &[PathBuf::from("file")])`; `stash list` stays empty and `file` still reads `local edit`.
  - New `a_bulk_pull_goes_through_beside_local_changes`: origin commits `other`, clone edits `file`; `Pull(FfOnly)` is `Done` and `file` keeps the edit.
  - New `a_conflicting_bulk_pull_is_aborted_beside_local_changes`, for `Merge` and `Rebase`: both sides commit `file`, clone also edits tracked `other`. `Merge` gives `Conflict`, `Rebase` gives `NeedsStash` (Git refuses before it starts); HEAD, `other` and `operation == None` are unchanged.
  - In the same test, leave a conflicted file behind (a merge concluded with `merge --quit`) and expect `Skipped(LocalChanges)`.
- [ ] **Step 2:** `cargo test -p keel-git --test repos pull` fails on `Skipped(LocalChanges)`.
- [ ] **Step 3: Implement.** Move the part of `pull_here` after its `output.success` check into `fn needs_stash(&self, repo: &Path, mode: PullMode, output: GitOutput, before: &Status) -> Result<Outcome, Stop>`. `pull` uses `idle_status`, skips when `conflicted > 0`, keeps its abort, and calls `needs_stash` when there was nothing to abort and `blocking > 0`.
- [ ] **Step 4:** `cargo test -p keel-git` passes (`blame_looks_past_ignored_commits` also fails on master).

### Task 2: One dialog after the run

**Files:**
- Create: `crates/keel-app/src/view/stash.rs`
- Modify: `view.rs` (field, `run`), `view/modal.rs` (`Modal::Stash`), `view/command.rs` (the `confirm.is_some()` guard, line 274), `locales/app.yml`, `docs/SPEC.md` (section 2.2)
- Test: `crates/keel-app/src/view/tests.rs`

**Interfaces:**
- Consumes: `Outcome::NeedsStash` (Task 1)
- Produces: `struct Stash { mode: PullMode, repos: Vec<Refused> }`, `struct Refused { path: PathBuf, files: Vec<PathBuf>, checked: bool }`; `Keel.stash: Option<stash::Stash>`; `fn stash_dialog(&mut self, Dialog, &mut Context<Self>) -> Dialog`; `fn stash_confirmed(&mut self, &mut Context<Self>)`

- [ ] **Step 1: Write the failing test** `asks_once_about_repositories_local_changes_block`, set up like `scans_a_folder_and_runs_bulk_actions`: origin has a ten-line `f`; clones `a` and `b` each change line 10; origin then changes line 1. After `run(Pull(FfOnly))`: `keel.stash` lists `a` and `b`, both checked, `files == ["f"]`. Untick `b`, call `stash_confirmed`, wait: `a/f` has both changes, `b/f` only its own, `keel.stash` is `None`.
- [ ] **Step 2:** `cargo test -p keel-app asks_once` fails to compile.
- [ ] **Step 3: Implement.**
  - `run`: collect `Refused` from the `Finished` outcomes of an `Action::Pull`; count `NeedsStash` as skipped, so no error toast. When the run ends uncancelled with a non-empty list, set `self.stash`.
  - Dialog after `cleanup_dialog`: one `Checkbox` per repository (folder name) with up to 3 files and `t!("more", n = ..)`; Cancel and a primary button, disabled when nothing is ticked.
  - `stash_confirmed`: take `stash`, `run(Action::PullHere { mode, stash: true }, ticked, true, cx)`.
- [ ] **Step 4: Strings.**
  - `stash_pull_title`: `Local changes are in the way` / `Lokale Änderungen stehen im Weg`
  - `stash_pull_hint`: `Keel stashes the changes, pulls and restores them.` / `Keel legt die Änderungen im Stash ab, pullt und stellt sie wieder her.`
  - `stash_pull_run`: `Stash, pull and restore` / `Stashen, pullen, wiederherstellen`
- [ ] **Step 5:** In `docs/SPEC.md` 2.2, say that bulk pull tries changed repositories and asks once where changes are in the way; branch switch still skips them.
- [ ] **Step 6:** `cargo test` and `cargo clippy --all-targets` are clean apart from the known blame test.
