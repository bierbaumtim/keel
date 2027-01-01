# Plugin Hardening Implementation Plan (phase 1 of 4)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A broken or flooding plugin cannot crash, hang or exhaust Keel.

**Architecture:** Limits sit in the thread that reads a plugin (`keel-app/src/plugin.rs`) and where trees are changed (`keel-plugin-protocol`). No message changes; protocol stays 0.1 in this phase.

**Tech Stack:** Rust 2024, `async-channel`, `serde_json`, `gpui-kit` test support.

**Spec:** `docs/superpowers/specs/2026-12-31-plugin-protocol-0.2-design.md`

## Global Constraints

- At most 60 levels and 20,000 nodes in a tree. A tree over a limit is not cut: the surface shows an error naming the limit.
- Queued plugin lines: at most 32 MiB per plugin, then the plugin waits. No message that changes what is shown is dropped.
- Messages are handled for at most 8 ms, then the task yields.
- Stop a plugin after 1,000 unreadable lines in a row.
- One folder picker at a time; `open_page` and `open_repo` at most once a second.
- Applying patches to a tree at both limits takes under 8 ms in a release build.
- Tests run on Windows and macOS: no shell scripts.
- UI strings go into `crates/keel-app/locales/app.yml` with `en` and `de`.
- Commits `<type>(<target>): <text>`; never stage `Cargo.lock`; stage files by name.

## Review Focus

- A patch message whose replacements nest inside each other: must end at the depth limit, not overflow.
- A plugin that ends mid-line without a newline: the partial line is unreadable, the exit is still reported.
- A plugin stopped while its reader waits for budget: the reader thread ends.
- A tree refused for size, then a valid view: the page recovers without a restart.
- A folder picker the user cancels: the next `pick_folder` opens again.

---

### Task 1: Read lines without splitting or flooding

**Files:** Modify `crates/keel-app/src/plugin.rs`, `crates/keel-app/src/view/plugins.rs` (`plugin_output`), `crates/keel-app/locales/app.yml`

**Interfaces — Produces:**
```rust
#[derive(Debug, PartialEq)]
enum Line { Complete, TooLong, End }
/// Reads up to the next newline. A longer line is read away entirely.
fn next_line(reader: &mut impl BufRead, line: &mut Vec<u8>, limit: usize) -> io::Result<Line>;
/// Lines in a row that may be unreadable before the plugin is given up.
const UNREADABLE: usize = 1000;
// new variant: Output::Broken  (sent once; Keel stops the plugin)
```

- [ ] **Step 1: Failing tests** (in `plugin.rs`)

```rust
#[test]
fn reads_away_a_line_that_is_too_long() {
    let mut reader = io::Cursor::new(b"123456789\nok\nhalf".to_vec());
    let mut line = Vec::new();
    assert_eq!(next_line(&mut reader, &mut line, 4).unwrap(), Line::TooLong);
    assert_eq!(next_line(&mut reader, &mut line, 4).unwrap(), Line::Complete);
    assert_eq!(line, b"ok\n");
    assert_eq!(next_line(&mut reader, &mut line, 4).unwrap(), Line::Complete);
    assert_eq!(line, b"half");
    assert_eq!(next_line(&mut reader, &mut line, 4).unwrap(), Line::End);
}
```

Also `says_once_that_lines_are_unreadable`: factor the loop body as `fn read_outputs(reader: impl BufRead, emit: impl FnMut(Output) -> bool)`; feed 5 garbage lines, one `{"type":"close_dialog"}`, 1,001 garbage lines; assert the outputs are `Unreadable, Message(CloseDialog), Unreadable, Broken` and nothing more. Include a line of invalid UTF-8 (`b"\xff\n"`) among the garbage.

- [ ] **Step 2:** `cargo test -p keel-app plugin::tests` — FAIL, `next_line` not found.
- [ ] **Step 3:** Implement with `fill_buf`/`consume`, so the discarded part is never buffered. The stdout thread calls `read_outputs`. In `plugin_output`, `Output::Broken` drops the process and reading task and shows `t!("plugin_broken")` ("The plugin sends only unreadable lines and was stopped." / "Das Plugin sendet nur unlesbare Zeilen und wurde beendet."), as `plugin_stuck` does.
- [ ] **Step 4:** Same command — PASS.
- [ ] **Step 5:** Commit `fix(keel): read a too long plugin line away, and give up on a plugin that only sends garbage`.

### Task 2: Bound the queue by bytes and yield while draining

**Files:** Modify `crates/keel-app/src/plugin.rs`, `crates/keel-app/src/view/plugins.rs` (`start_plugin`)

**Interfaces — Produces:**
```rust
/// Bytes of lines read and not yet handled.
pub const QUEUED: usize = 32 * 1024 * 1024;
pub struct Budget { /* Mutex<usize> + Condvar */ }
impl Budget {
    pub fn new(limit: usize) -> Arc<Self>;
    /// Waits for room; `None` once `gone` says nobody will make any.
    pub fn take(self: &Arc<Self>, bytes: usize, gone: impl Fn() -> bool) -> Option<Permit>;
}
#[derive(Default)] pub struct Permit; // gives the bytes back on drop
// Output::Message(FromPlugin, Permit)
/// Handles outputs until `handle` says stop, pausing after `slice` of work.
pub async fn drain<P: Future<Output = ()>>(
    outputs: async_channel::Receiver<Output>,
    slice: Duration,
    handle: impl FnMut(Output) -> bool,
    pause: impl Fn() -> P,
);
```

- [ ] **Step 1: Failing tests**
  - `waits_for_room_and_ends_when_nobody_is_left`: `Budget::new(10)`; take 8; a thread taking 8 is not done after 50 ms; dropping the first permit lets it finish. A second waiter with `gone` returning true gets `None` within 1 s.
  - `pauses_while_messages_keep_waiting`: fill an unbounded channel with 100 `Output::Unreadable`, close it; `drain` with `slice` 8 ms, a `handle` that sleeps 1 ms, and a `pause` that counts; assert the count is at least 10. Run it with `futures`-free `async_io`-free code: `gpui_kit::TestAppContext`'s executor `block_test`, or the `block_on` `async_channel` tests already use — whichever `keel-app` has.
- [ ] **Step 2:** `cargo test -p keel-app plugin::tests` — FAIL.
- [ ] **Step 3:** `take` waits with a 100 ms timeout and checks `gone` (`|| sender.is_closed()`). Lines that are unreadable take no permit. `start_plugin` calls `drain` with `pause` = `cx.background_executor().timer(Duration::from_millis(1))`.
- [ ] **Step 4:** `cargo test -p keel-app` — PASS.
- [ ] **Step 5:** Commit `fix(keel): a flooding plugin waits, and does not keep the window from drawing`.

### Task 3: Tree limits and one-pass patching

**Files:** Modify `crates/keel-plugin-protocol/src/lib.rs`, `crates/keel-app/src/view/plugins/surface.rs`, `crates/keel-app/src/view/plugins.rs`, `crates/keel-app/locales/app.yml`, `docs/PLUGINS.md` (section 5)

**Interfaces — Produces:**
```rust
pub const MAX_DEPTH: usize = 60;   // the root is level 1
pub const MAX_NODES: usize = 20_000;
#[derive(Debug, Clone, PartialEq)]
pub enum TreeError { NoSuchNode(String), TooDeep, TooLarge }
pub fn check(tree: &Node) -> Result<(), TreeError>;
pub fn apply(tree: &mut Node, patches: Vec<Patch>) -> Result<(), TreeError>;
// Surface::set_tree(..) and Surface::patch(..) -> Result<(), TreeError>
```

- [ ] **Step 1: Failing tests** (protocol). Keep `patches_turn_the_old_tree_into_the_new_one`, changed to `apply(..).is_ok()`. Add, with helpers `chain(levels)` and `wide(children)`:
  - `refuses_a_tree_that_is_too_deep_or_too_large`: `check(&chain(60))` ok, `chain(61)` `TooDeep`; `wide(19_999)` ok, `wide(20_000)` `TooLarge`.
  - `a_replacement_inside_a_replacement_ends_at_the_limit`: 10,000 `Replace` patches, each targeting the leaf the one before brought, each adding 50 levels; result `Err(TooDeep)`, no overflow.
  - `a_patch_for_a_missing_node_is_an_error`: `Err(NoSuchNode("nope".into()))`.
  - `a_tree_at_the_depth_limit_can_be_sent`: serialize `FromPlugin::View` and a `Patch` with `Replace` holding `chain(60)`; both deserialize.
  - `#[ignore] patches_a_full_tree_within_a_frame`: 20,000 nodes, one `Update` per node; `apply` under 8 ms. Run with `cargo test --release -p keel-plugin-protocol -- --ignored`.
- [ ] **Step 2:** `cargo test -p keel-plugin-protocol` — FAIL.
- [ ] **Step 3:** `apply` groups patches into `HashMap<String, Vec<Patch>>` by target id (`Update`: `node.id`), then walks the tree once in preorder. At each node: `while let Some(list) = map.remove(&node.id)` apply in order; count the node, check depth and count, then recurse. A non-empty map afterwards is `NoSuchNode`. Delete `Node::find_mut`.
- [ ] **Step 4:** Both test commands — PASS.
- [ ] **Step 5: Failing test** in `surface.rs` tests: `draws_a_tree_at_the_depth_limit_and_names_a_refused_one`: render a 60-level `div` chain with text at the bottom; then `set_tree` with 61 levels returns `TooDeep` and the frame shows `t!("plugin_tree_too_deep", limit = 60)`; then a valid tree renders again.
- [ ] **Step 6:** Surface keeps `refused: Option<TreeError>` and draws its text instead of the tree. Strings: `plugin_tree_too_deep` "The plugin's page is nested deeper than %{limit} levels." / "Die Seite des Plugins ist tiefer als %{limit} Ebenen verschachtelt."; `plugin_tree_too_large` "The plugin's page has more than %{limit} elements." / "Die Seite des Plugins hat mehr als %{limit} Elemente.". `NoSuchNode` keeps `plugin_bad_patch`.
- [ ] **Step 7:** `cargo test -p keel-app surface` on Windows. If the draw overflows the stack, stop and report: the choices are a lower limit or a larger main-thread stack, and that is the user's call. Note in the commit that macOS is still to be run.
- [ ] **Step 8:** Commit `fix(keel): limit how deep and large a plugin's tree may be, and patch it in one pass`.

### Task 4: Pickers and page openings

**Files:** Modify `crates/keel-app/src/view/plugins.rs`, `crates/keel-app/src/view/plugins/tests.rs`

**Interfaces — Produces:** `Loaded { picking: bool, opened_page: Option<Instant> }`; `const OPEN_EVERY: Duration = Duration::from_secs(1);`

- [ ] **Step 1: Failing test** `does_not_stack_pickers_or_openings`, next to `limits_what_a_plugin_can_flood_or_take` and fed the same way: two `PickFolder` in a row leave one prompt pending (`cx.simulate_path_selection` once, then none pending); after it is cancelled a third opens. Two `OpenPage` and one `OpenRepo` in a row put one tab into `plugin_opens`.
- [ ] **Step 2:** `cargo test -p keel-app does_not_stack` — FAIL.
- [ ] **Step 3:** Set `picking` before the prompt, clear it when the prompt answers, also when cancelled. `OpenPage` and `OpenRepo` share `opened_page`.
- [ ] **Step 4:** `cargo test -p keel-app` and `cargo clippy --all-targets` — PASS, no warnings.
- [ ] **Step 5:** Commit `fix(keel): one folder picker per plugin, and no flood of opened pages`.
