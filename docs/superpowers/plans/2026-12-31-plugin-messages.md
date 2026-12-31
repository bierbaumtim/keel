# Plugin Messages 0.2 Implementation Plan (phase 2 of 4)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `register` declares a skeleton once, `update` carries content, and the seven message flaws are gone.

**Architecture:** Protocol 0.2 is a clean break. The SDK asks the plugin for its skeleton once and for its content after every message, and sends what changed. Keel merges updates and applies them at most every 100 ms.

**Tech Stack:** `keel-plugin-protocol`, `keel-plugin-sdk`, `keel-app`, `keel-dotnet`.

**Spec:** `docs/superpowers/specs/2026-12-31-plugin-protocol-0.2-design.md`. Needs phase 1 (`2026-12-31-plugin-hardening.md`).

## Global Constraints

- `VERSION = "0.2"`; while the major version is 0, `compatible` compares major and minor. A 0.1 plugin is refused with "rebuild it for protocol 0.2".
- A later `register` is ignored, except one after `language`. Messages before the first `register` are ignored.
- Keel applies updates at most every 100 ms; the newest wins.
- An id never declared is rejected, never silently dropped.
- Unknown message types stay ignored.
- UI strings in `app.yml` with `en` and `de`. Commits `<type>(<target>): <text>`; never stage `Cargo.lock`.

## Review Focus

- A 0.1 plugin's `register` must still parse, so that the user sees "rebuild" and not "unreadable".
- A tab restored for a section entry that arrives only after `ready`: waits, then shows.
- An entry that disappears while its tab is open: the tab says so and does not crash.
- `set_value` for an element that first appears in the same step: applied.
- A language change while a dialog is open: the dialog stays and is redrawn translated.

---

### Task 1: Skeleton and content

One task: the types break the SDK, Keel and the .NET plugin together.

**Files:** Modify `crates/keel-plugin-protocol/src/lib.rs`, `crates/keel-plugin-sdk/src/{lib.rs,runtime.rs}`, `crates/keel-plugin-sdk/examples/demo.rs`, `crates/keel-plugin-sdk/tests/starter.rs`, `crates/keel-plugin-protocol/skills/writing-keel-plugins/starter/main.rs`, `crates/keel-dotnet/src/main.rs`, `crates/keel-app/src/view/{plugins.rs,plugins/menus.rs,plugins/tests.rs,shell.rs,command.rs,settings.rs}`, `crates/keel-app/locales/app.yml`

**Interfaces — Produces** (protocol; `Item` and `Setting` are removed):
```rust
pub enum Tone { Good, Warn, Bad, Info }            // snake_case
pub struct Section { pub id: String, pub title: String, pub icon: Option<String>, pub collapsible: bool }
pub struct Page { pub id: String, pub title: String }
pub struct Command { pub id: String, pub title: String, pub shortcut: Option<String> }
pub enum FieldKind { Text, Number, Flag }
pub struct Field { pub id: String, pub label: String, pub kind: FieldKind, pub description: Option<String>,
                   pub placeholder: Option<String>, pub min: Option<f64>, pub max: Option<f64> }
pub struct Entry { pub id: String, pub title: String, pub tone: Option<Tone>,
                   pub detail: Option<String>, pub action: Option<ItemAction> }
pub struct SectionContent { pub collapsed: bool, pub entries: Vec<Entry> }
pub struct Mark { pub tone: Option<Tone>, pub detail: Option<String> }
#[derive(Default)]
pub struct Content {
    pub sections: BTreeMap<String, SectionContent>,
    pub marks: BTreeMap<String, Mark>,        // fixed pages and overview entries
    pub settings: BTreeMap<String, Value>,
    pub commands: Option<Vec<Command>>,       // those that depend on content
}
// FromPlugin::Register { protocol, name, version (default ""), sections, pages: Vec<Page>,
//                        overview: Vec<Page>, settings: Vec<Field>, commands: Vec<Command> }
// FromPlugin::Update(Content)
```
SDK trait (replaces `commands`, `pages`, `overview`, `settings`):
```rust
/// Keel's language, before the skeleton is asked for; also after a change.
fn language(&mut self, language: &str) {}
fn name(&self) -> String;
fn version(&self) -> String { String::new() }
fn sections(&self) -> Vec<Section>;   fn pages(&self) -> Vec<Page>;
fn overview(&self) -> Vec<Page>;      fn settings(&self) -> Vec<Field>;
fn commands(&self) -> Vec<Command>;   // always there; all five default to empty
/// What changes while running; asked after every message.
fn content(&self) -> Content { Content::default() }
```

- [ ] **Step 1: Failing protocol tests:** `compatible("0.2") && !compatible("0.1") && !compatible("1.2")`; the line `{"type":"register","protocol":"0.1","name":"Old","pages":[{"id":"a","title":"A","section":"s"}],"settings":[{"id":"x","label":"X","kind":"text","value":""}]}` parses to `Register` with protocol `"0.1"`. Replace the stored `tests/1.*.jsonl` files and `old_messages.rs` with one `0.2-from-plugin.jsonl` / `0.2-to-plugin.jsonl` pair when Task 7 is done.
- [ ] **Step 2: Failing SDK test** `registers_once_and_updates_what_changed` in `runtime.rs`: a plugin with one section whose entries come from its data. Script `hello`, `ready`, one event that renames an entry, one that changes nothing. Assert exactly one `register`, no entry in it, then `update` messages: the first after `ready` with the entry, the second with only that section, none for the third.
- [ ] **Step 3:** Implement protocol and runtime. The runtime keeps the last `Content` sent and sends only keys whose value differs; `Hello` calls `language` and then registers; content starts after `Ready`.
- [ ] **Step 4: Failing Keel tests** in `plugins/tests.rs`, messages fed directly: `ignores_a_second_register_and_messages_before_the_first`; `shows_entries_from_updates_at_most_every_100_ms` (two updates back to back, only the first visible; after `advance_clock(100ms)` the newest); `rejects_an_undeclared_section` (no sidebar change; an error toast naming the id — replaced by `rejected` in Task 7); `refuses_a_0_1_plugin` (error text contains "0.2").
- [ ] **Step 5:** Keel: `Loaded` holds the skeleton plus merged `Content`; `plugin_sidebar` builds `Section` rows from it; titles, tones, menus, command center, settings page and overview read from there; `set_menus` only when skeleton or `commands` changed.
- [ ] **Step 6:** Move demo, starter and `keel-dotnet` over. In `keel-dotnet`: one section `.NET` (collapsible), fixed page `servers`, overview `overview`, settings and `scan` in the skeleton; server and group entries, the running count and start/stop/restart commands in `content`. Its two tests read `update` instead of the last `register`.
- [ ] **Step 7:** `cargo test` and `cargo clippy --all-targets` — PASS.
- [ ] **Step 8:** Commit `feat(sdk)!: register declares what a plugin has, update what is in it`.

### Task 2: `set_value` (flaw 1)

**Files:** protocol `lib.rs`; SDK `runtime.rs`; `keel-app/src/view/plugins/surface.rs`, `surface/adapters.rs`; demo, starter, `keel-dotnet/src/main.rs`

**Interfaces — Produces:** `FromPlugin::SetValue { node: String, value: Value }`; `Context::set_value(&mut self, node: impl Into<String>, value: impl Into<Value>)`; `Surface::set_value(&mut self, node: String, value: Value, cx)`. `value` / `selected` become starting values only.

- [ ] **Step 1: Failing tests.** SDK: after `update` calling `set_value("name", "")`, the order on the wire is patch, then `set_value`. Keel: type "abc" into an input, feed `SetValue{node:"name",value:""}`, the field is empty; feed a patch that leaves `value` unchanged, typed text stays. One case each for select, slider, table ticks.
- [ ] **Step 2:** `cargo test` — FAIL.
- [ ] **Step 3:** Surface keeps `pending: HashMap<String, Value>` applied and removed when the element is next drawn (that is where a `Window` is). Delete `Held::given`, `Field::sent` and `changed()`. Value types: text fields, color, date, time, select, list: string; number field: string; slider: number; combobox and ticked rows: array of strings. `checkbox` and `switch` stay drawn from the tree.
- [ ] **Step 4:** In starter, demo and `keel-dotnet`, find every input, select or table whose `value`/`selected` the plugin changes itself (starter: `draft.clear()`; dotnet: `filters`, labels, `root_input`, group names, configuration selects) and add `set_value` there.
- [ ] **Step 5:** `cargo test` — PASS. Commit `fix(sdk)!: set a field's value by saying so`.

### Task 3: Dialog identity and answer (flaws 2, 3)

**Interfaces — Produces:** `Dialog::new(id, title, cancel, body)`, `Dialog::busy(bool)`; `View { .., dialog: String, busy: bool }`; `Event { .., dialog: String }`; `FromPlugin::CloseDialog { id }`, `FromPlugin::DialogAnswered { id }`.

- [ ] **Step 1: Failing tests.** SDK: cancelling dialog `a`, while `dialog()` then returns `b`, sends a view for `b`; returning `a` again sends nothing until it was `None`. OK yields `dialog_answered` after `update`. Keel: after OK, a `notify` leaves the spinner; `dialog_answered` ends it; a `busy` view keeps it.
- [ ] **Step 2:** FAIL. **Step 3:** SDK replaces `dismissed: bool` with `Option<String>`; Keel drops the "anything it says answers OK" lines.
- [ ] **Step 4:** `cargo test` — PASS. Commit `fix(sdk)!: dialogs have ids, and OK has an answer`.

### Task 4: Versioned trees (flaw 4)

**Interfaces — Produces:** `version: u64` on `View`, `Patch` and `ToPlugin::Event`; SDK `const VERSIONS: usize = 8`.

- [ ] **Step 1: Failing SDK test** `a_click_reaches_what_was_clicked`: rows without own ids, each with a delete button; delete the first row; then deliver a click carrying the old version for the second button: the second item is deleted, not the third. A click with a version older than 8 is ignored.
- [ ] **Step 2:** FAIL. **Step 3:** Handlers per surface become `VecDeque<(u64, Handlers<M>)>`; the version counts per surface; Keel's `Surface` stores it and puts it on events.
- [ ] **Step 4:** PASS. Commit `fix(sdk)!: an event names the tree it came from`.

### Task 5: `hide` (flaw 5)

**Interfaces — Produces:** `ToPlugin::Hide { page: String }`.

- [ ] **Step 1: Failing tests.** Keel: `close_tab` on a plugin page removes the surface and sends `hide` (not for overview sides, and not while another tab shows the same page). SDK: after `hide`, a later message draws nothing for that page; `show` sends a whole view again.
- [ ] **Step 2:** FAIL. **Step 3:** Implement in `shell.rs::close_tab` and `Runtime::pages`/`handlers`.
- [ ] **Step 4:** PASS. Commit `fix(keel): a closed plugin page is no longer drawn`.

### Task 6: `language` (flaw 6)

**Interfaces — Produces:** `ToPlugin::Language { language: String }`; `Loaded { may_register: bool }`.

- [ ] **Step 1: Failing tests.** SDK: `language` calls the hook, then one `register` with translated titles, a full `update`, whole views and the dialog. Keel: changing the language setting sends it to every running plugin; the next `register` is taken, one after that ignored.
- [ ] **Step 2:** FAIL. **Step 3:** Send from `settings.rs::language_item`. **Step 4:** PASS. Commit `feat(sdk): tell running plugins of a language change`.

### Task 7: `rejected` and resync (flaw 7)

**Interfaces — Produces:** `ToPlugin::Rejected { what: String, reason: String }`; `Keel::reject(id: &str, what: &str, reason: &str, cx)`; reasons are English, for the plugin's author.

- [ ] **Step 1: Failing tests.** Each gives one `rejected` with this `what`: a non-http `open_url` (`open_url`), a `copy` over 8 MiB (`copy`), unknown page (`open_page`), unknown repo (`open_repo`), undeclared section (`update`), an unreadable style (`style`, checked when the tree is taken). A patch for a missing node sends `show` again, at most once a second; for the dialog, `Show { page: "dialog" }`, which the SDK answers with a whole view.
- [ ] **Step 2:** FAIL. **Step 3:** SDK writes `rejected` to stderr. Remove the `plugin_bad_patch` error for `NoSuchNode`.
- [ ] **Step 4:** PASS. Add the `0.2` fixture files of Task 1, update `docs/PLUGINS.md` (sections 3, 4, 9) and the skill's `SKILL.md` and `best-practices.md`. `cargo test`, `cargo clippy --all-targets` clean.
- [ ] **Step 5:** Commit `feat(sdk): say why something a plugin asked was refused`.
