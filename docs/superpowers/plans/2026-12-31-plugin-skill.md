# Plugin Skill Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Claude Code skill, installable from this repository, with which an agent writes a Keel plugin that works on the first try.

**Architecture:** `crates/keel-plugin-protocol` is also the root of a Claude Code plugin; the repository root lists it in a marketplace. The starter plugin in the skill is compiled and driven by a test in the SDK, so it cannot go stale.

**Tech Stack:** Rust 2024, `keel-plugin-sdk`, Claude Code plugin marketplace.

**Spec:** `docs/superpowers/specs/2026-12-31-plugin-skill-design.md`

## Global Constraints

- Branch `feature/plugin-skill` from `master`; the spec and this plan go with it.
- No change below `src/` of the protocol or SDK, and none to their `Cargo.toml`.
- Marketplace `keel`, plugin `keel-plugin-dev`, skill `writing-keel-plugins`. No `version` in either manifest.
- The skill never links by a path outside `crates/keel-plugin-protocol`, and names no fixed release tag.
- Skill texts are in English. A rule is written only after checking it in the SDK or host code.
- No `unwrap`, `expect`, indexing or `panic!` in the starter. No sleeps or timeouts in the test.
- Commit messages `<type>(sdk): <text>`, ending with `Co-Authored-By: Claude Sonnet 5.6 <noreply@anthropic.com>`.

## Review Focus

- Saved data that is `null`, of the wrong shape or partly damaged: the starter starts and keeps the readable entries.
- An empty or blank name: nothing is added or saved.
- Work started twice: no second thread, and `busy` returns to 0.
- A tag older than the skill: the skill says the SDK source at that tag decides.
- A plugin in a workspace with several programs: the skill says to give the package name, one program per package.

---

### Task 1: Starter plugin and its test

**Files:**
- Create: `crates/keel-plugin-protocol/skills/writing-keel-plugins/starter/main.rs`
- Test: `crates/keel-plugin-sdk/tests/starter.rs`

**Interfaces:**
- Produces: `pub struct Starter` (`Default`, `Plugin`), `fn main() -> std::io::Result<()>`. Page id `items`; element ids `name` (input), `add`, `count` (buttons), `list` (table). Saved data: a JSON array of strings. Name of the plugin: `Starter`.

- [ ] **Step 1: Write the failing test.** Include the starter with `#[path = "../../keel-plugin-protocol/skills/writing-keel-plugins/starter/main.rs"] mod starter;` (allow `dead_code` with a reason). Run `run_on` in a thread over two `std::io::pipe()`s; a helper reads lines until one matches.
  - `registers_and_keeps_names`: hello → `register` with page `items`; `ready` with `data: ["kept", 7]` and `show` → `view` containing `kept`; event `on_change` of `name` with `"  "` then `on_click` of `add` → no `save`; `"new"` then `add` → `save` with `["kept","new"]`.
  - `reports_work_and_finishes`: after `show`, `on_click` of `count` twice → one `busy` with `count: 1`, later `busy` with `count: 0`.
  - Closing the writer ends `run_on` with `Ok`.
- [ ] **Step 2:** `cargo test -p keel-plugin-sdk --test starter` → fails, file missing.
- [ ] **Step 3: Write the starter.** `load` takes the strings and skips the rest; `add` ignores a blank name; work runs on a thread and reports through `cx.proxy()`, guarded by a flag, with `cx.busy`; `closed` stops and joins that thread.
- [ ] **Step 4:** same command → 2 passed.
- [ ] **Step 5:** Commit `feat(sdk): a starter plugin, kept working by a test`.

### Task 2: Skill, best practices, marketplace

**Files:**
- Create: `crates/keel-plugin-protocol/skills/writing-keel-plugins/SKILL.md`, `best-practices.md` beside it
- Create: `.claude-plugin/marketplace.json`, `crates/keel-plugin-protocol/.claude-plugin/plugin.json`
- Modify: `README.md` (plugin section)

**Interfaces:**
- Consumes: the starter's path and ids from Task 1.

- [ ] **Step 1: Write the manifests.** Marketplace: `name` `keel`, `owner.name` `bierbaumtim`, one entry `{"name": "keel-plugin-dev", "source": "./crates/keel-plugin-protocol"}`. `plugin.json`: `name` and `description`.
- [ ] **Step 2:** Run `claude plugin validate .` → passes.
- [ ] **Step 3: Write `SKILL.md`** with the three steps and six rules of the spec, its description starting "Use when writing, changing or debugging a plugin for Keel". Include the `Cargo.toml` of a new plugin (git dependency, tag from `git ls-remote --tags https://github.com/bierbaumtim/keel "protocol/v*"`, `[workspace]` table) and how to find the SDK source (`cargo metadata`, `manifest_path` of `keel-plugin-sdk`).
- [ ] **Step 4: Write `best-practices.md`** with the topics listed in the spec, checking each in `runtime.rs`, `element*.rs`, `keel-app/src/plugin.rs` and `view/plugins*.rs`.
- [ ] **Step 5: README:** add the two install commands of the spec.
- [ ] **Step 6:** Commit `docs(sdk): a skill for writing plugins`.

### Task 3: Verification

- [ ] **Step 1:** `cargo test -p keel-plugin-sdk -p keel-plugin-protocol`, `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `claude plugin validate .` → all pass.
- [ ] **Step 2: Trial run.** A fresh agent gets only the installed skill's folder and an empty scratch directory: "write a plugin that lists text files of a chosen folder". It passes when `cargo build` succeeds and the plugin answers `hello` with `register`.
- [ ] **Step 3:** Fix in the skill what it stumbled over; commit `docs(sdk): what a trial run of the plugin skill showed`.
