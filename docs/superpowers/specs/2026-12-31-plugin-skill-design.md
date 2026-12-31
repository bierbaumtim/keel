# A skill for writing Keel plugins

## Intent

An agent asked to write a Keel plugin produces one that builds, installs from git
and behaves well on the first try, without reading the host's source to find the
traps. It usually works in a new repository of its own, often a private one.

Not a goal: a replacement for `docs/PLUGINS.md`, a project generator, or changes
to the protocol, the SDK or Keel.

## Approaches

| Way | For | Against |
|---|---|---|
| This repository is a Claude Code plugin marketplace (chosen) | Install once, available in an empty folder | Claude Code only; follows the default branch, not the released SDK |
| Each plugin repository copies the skill folder | Works for other agents too | Copies go stale |
| A generator that creates the repository with the skill | Fastest start | More code to maintain |

## Layout

```
.claude-plugin/marketplace.json              marketplace "keel"
crates/keel-plugin-protocol/
  .claude-plugin/plugin.json                 plugin "keel-plugin-dev"
  skills/writing-keel-plugins/
    SKILL.md
    best-practices.md
    starter/main.rs
crates/keel-plugin-sdk/tests/starter.rs      compiles and drives starter/main.rs
```

- Install: `claude plugin marketplace add bierbaumtim/keel`, then
  `claude plugin install keel-plugin-dev@keel`.
- Only the plugin's folder is copied on install, so the skill refers to the SDK,
  its demo and `PLUGINS.md` through the checkout Cargo makes of the release tag,
  never through a relative path.
- No `version` in either manifest: users get each commit of the default branch.

## SKILL.md

Short, the path from an empty folder to a running plugin:

1. Find the newest `protocol/v*` tag and depend on `keel-plugin-sdk` at it.
2. Copy the starter. The SDK's source at that tag decides what exists, not the skill.
3. The rules that break a plugin when ignored:
   - stdout belongs to the protocol; log to stderr
   - register within 10 seconds; nothing slow before or in `update`, use a thread and `proxy`
   - stable ids for anything with state (inputs, tables)
   - the package builds exactly one program; commit `Cargo.lock`
   - stop what you started in `closed`, and report it with `busy`
   - no credentials in `save`
4. Test, then add the program under Settings, Plugins; publish as a tag.

## best-practices.md

Read when needed: shape of state and messages, background work and stale results,
dialogs and validation, saved data that survives an older or damaged value,
language from `Context::language`, ids of pages and overview sides, shortcuts,
tone and sections, what the UI cannot do, testing through `run_on`, releasing and
protocol compatibility.

Each rule is checked against the SDK or the host code before it is written down.

## Starter

A small plugin with one page, one button, one input, saved data and work on a
thread. It follows the best practices and uses only what the newest released SDK has.

The test includes it with `#[path]`, so no `Cargo.toml` changes and no protocol
release becomes necessary (`scripts/check-release.sh` compares `src` and
`Cargo.toml`). It drives the plugin through `run_on`: hello, register, show, one
event, and checks what comes back.

## Done when

- `cargo test -p keel-plugin-sdk`, `cargo fmt --check` and clippy pass.
- `claude plugin validate .` passes.
- A fresh agent, given only the skill and an empty folder, writes a plugin that
  builds; what it stumbled over is fixed in the skill.
- `README.md` names the two install commands.
