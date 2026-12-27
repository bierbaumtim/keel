# Conflict View Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Conflicts show the whole file, highlighted, with each side under a heading that names its branch.

**Architecture:** `gpui-component`'s `Diff` with `DiffFile::parse_conflicts` draws the file, the headings and the Accept/Undo buttons. Keel only prepares the displayed text, reads the choices back and writes with its own `keel_git::resolve`.

**Tech Stack:** Rust, `gpui-kit` 1.1.0 (no new dependencies).

**Spec:** `docs/superpowers/specs/2026-12-27-conflict-view-design.md`

## Global Constraints

- Never write `DiffState::resolved_text`; write `keel_git::resolve(&parts, &choices)` over the original bytes.
- Secret values stay hidden until revealed; marker lines and line count are unchanged by masking.
- New UI strings go into `crates/keel-app/locales/app.yml` with `en` and `de`.
- Test folders never go into `target/`. Never stage `Cargo.lock`.
- Commit only if the user asked for commits; stage files by name.

## Known limit

The library ships no German strings, so its headings and Accept/Undo buttons are English in a German Keel.

## Review Focus

- A secret file (`.env`) in conflict: no value on screen, also after toggling reveal (Tasks 1, 2).
- Toggling reveal after choosing: the choices survive (Task 2).
- A file whose markers cannot be told apart: the note shows, no half view (Task 2).
- CRLF and non-UTF-8 files: saving keeps the bytes (Task 2).
- One side deleted the file: the button says it deletes (Task 3).

---

### Task 1: The text the view shows

**Files:**
- Modify: `crates/keel-app/src/view/repo/merge.rs` (function and a `#[cfg(test)] mod tests`)

**Interfaces:**
- Produces: `fn shown(disk: &[u8], masked: Option<Rule>, current: &str, incoming: &str) -> String`

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn names_the_sides_and_keeps_every_line() {
    let disk = b"a\r\n<<<<<<< HEAD\r\nmine\r\n=======\r\ntheirs\r\n>>>>>>> side\r\n";
    assert_eq!(
        shown(disk, None, "main", "feature/x"),
        "a\r\n<<<<<<< main\r\nmine\r\n=======\r\ntheirs\r\n>>>>>>> feature/x\r\n"
    );
}

#[test]
fn hides_values_but_not_markers() {
    let disk = b"<<<<<<< HEAD\nKEY=one\n||||||| base\nKEY=zero\n=======\nKEY=two\n>>>>>>> side\n";
    let text = shown(disk, Some(Rule::Whole), "main", "side");
    assert!(["one", "zero", "two"].iter().all(|value| !text.contains(value)));
    assert_eq!(text.lines().count(), 7);
    for marker in ["<<<<<<< main", "||||||| base", "=======", ">>>>>>> side"] {
        assert!(text.lines().any(|line| line == marker), "{marker}");
    }
}
```

- [ ] **Step 2:** `cargo test -p keel-app shown` and `cargo test -p keel-app hides_values` fail: `shown` is not found.
- [ ] **Step 3: Implement `shown`.** Lossy UTF-8, line by line. Lines starting `<<<<<<<` / `>>>>>>>` get the given label, keeping their ending. Lines starting `|||||||` or `=======` stay. All others go through `redact::line` when `masked` is set.
- [ ] **Step 4:** Both commands pass.
- [ ] **Step 5: Commit** `feat(keel): name the sides of a conflict`

### Task 2: Show conflicts in the diff component

**Files:**
- Modify: `crates/keel-app/src/view/repo/merge.rs`, `view/repo/reveal.rs` (`sync_redaction`), `view/repo.rs` (call of `follow_conflict`)
- Test: `crates/keel-app/src/view/repo/tests.rs`

**Interfaces:**
- Consumes: `shown` (Task 1), `labels_of_sides()`, `hidden()`
- Produces: `struct Conflict { path: PathBuf, disk: Vec<u8>, parts: Vec<Part>, masked: Option<Rule>, state: Entity<DiffState>, _events: Subscription }`; `fn follow_conflict(&mut self, cx: &mut Context<Self>)`; `fn choices(&self, cx: &App) -> Vec<Option<Choice>>`

- [ ] **Step 1: Change the tests.** In `merges_resolves_a_conflict_and_rebases` (tests.rs:523) replace the three `view.choose` calls with a helper that calls `resolve_conflict("f.txt", 0, ..)` on `view.conflict.state`, with `Incoming`, `None`, `Both`. The expected file stays `"a\nmine\ntheirs\nc\n"`. Add three tests built the same way:
  - `conflict_keeps_crlf_and_non_utf8_bytes`: base `b"a\r\nb\r\n\xff\r\n"`, both sides change line `b`; after choosing `Incoming` and saving, the file is `b"a\r\ntheirs\r\n\xff\r\n"`.
  - `revealing_keeps_the_choices`: conflict in `.env`; choose `Current`, click reveal (set `view.revealed`, render a frame); `view.choices(cx) == [Some(Choice::Current)]`.
  - `unclear_markers_show_no_conflict_view`: a conflicted file that also holds a `=======` line inside the incoming side; `view.conflict.is_none()` and the file is still listed as conflicted.
- [ ] **Step 2:** `cargo test -p keel-app conflict` fails to compile (`state` not found).
- [ ] **Step 3: Implement.**
  - `follow_conflict`: parse with `keel_git::parse_conflicts` as now, then `DiffFile::parse_conflicts(path, &shown(..))`. If either fails or their conflict counts differ, `conflict = None`.
  - State: `DiffState::new([file], cx).with_context_lines(None)`; subscribe to `DiffEvent` with `cx.notify()`.
  - `choices`: `state.conflict_resolution(path, ix)` mapped to `keel_git::Choice`. `resolve_file` and the "Save and mark resolved" condition use it.
  - `sync_redaction`: also when `conflict.masked != self.hidden()`, rebuild the file with `set_files`, then reapply the previous resolutions (`set_files` clears them). This must run before the existing early return for text diffs.
  - `conflict_view`: render `Diff::new(&conflict.state).header_visible(false)` in place of the list.
  - Delete `Piece`, `pieces`, `CHUNK`, `conflict_piece`, `choose`, and the `both` / `undo` strings if nothing else reads them.
- [ ] **Step 4:** `cargo test -p keel-app` passes; `cargo clippy --all-targets` is clean.
- [ ] **Step 5: Commit** `feat(keel): show conflicts with highlighting and named sides`

### Task 3: File buttons that say what they do

**Files:**
- Modify: `crates/keel-git/src/ops.rs`, `crates/keel-app/src/view/repo.rs`, `view/repo/merge.rs`, `locales/app.yml`
- Test: `crates/keel-git/tests/ops.rs`

**Interfaces:**
- Produces: `pub fn Git::conflict_sides(&self, repo: &Path, path: &Path) -> Result<(bool, bool)>` (current has the file, incoming has it); `RepoView.sides: Option<(PathBuf, (bool, bool))>`

- [ ] **Step 1: Write the failing test** `tells_which_side_deleted_a_file`, using the helpers of the `take_side` tests (ops.rs:60): current deletes `file`, incoming changes it, so `conflict_sides == (false, true)`; the reverse gives `(true, false)`; both changing gives `(true, true)`.
- [ ] **Step 2:** `cargo test -p keel-git which_side` fails: method not found.
- [ ] **Step 3: Implement.** Move the `ls-files -u -z` reading out of `take_side` into a helper that both use. In the app, read the sides in the background load of a conflicted file, next to `viewer::load`, so it also covers binary files.
- [ ] **Step 4:** Replace `take_file` with two strings and pick by side:
  - `take_version`: en `Keep the version from %{side}`, de `Version aus %{side} behalten`
  - `take_deleted`: en `Delete, as in %{side}`, de `Löschen wie in %{side}`
- [ ] **Step 5:** `cargo test` passes; `cargo clippy --all-targets` is clean.
- [ ] **Step 6: Check by hand.** Run `.playground/conflict-playground.sh`, then `cargo run -p keel-app`: `OrderService.cs` is highlighted with `main` and `feature/discounts` headings; `notes.txt` offers `Delete, as in main`.
- [ ] **Step 7: Commit** `feat(keel): say what taking a side of a conflict does`
