---
name: writing-keel-plugins
description: Use when writing, changing or debugging a plugin for Keel, the desktop Git app - a program built with keel-plugin-sdk that adds pages, commands, settings or dialogs to Keel.
---

# Writing a Keel plugin

A plugin is a Rust program that Keel starts. They exchange one JSON message per
line over stdin and stdout; `keel-plugin-sdk` does that for you. You keep state,
`view` describes it as a tree of elements, and `update` gets your own message
when the user does something. Keel draws the tree; a plugin has no UI library.

A plugin runs with all the user's rights. There is no sandbox.

## 1. Set up

Find the newest release of the SDK:

```sh
git ls-remote --tags --refs --sort=-v:refname https://github.com/bierbaumtim/keel "protocol/v*"
```

`Cargo.toml` of a plugin in its own repository:

```toml
[package]
name = "my-plugin"
version = "0.1.0"
edition = "2024"

[dependencies]
keel-plugin-sdk = { git = "https://github.com/bierbaumtim/keel", tag = "protocol/vX.Y.Z" }

[workspace]
```

Copy [starter/main.rs](starter/main.rs) to `src/main.rs`, build it, then replace
its names and counting with what the plugin is for.

## 2. Read the SDK you build against

What exists is decided by the SDK at your tag, not by this skill. Find it with
`cargo metadata --format-version 1` (the `manifest_path` of `keel-plugin-sdk`):

- `src/runtime.rs`: the `Plugin` trait and what `Context` can ask of Keel
- `src/element.rs`, `src/element/adapters.rs`: the elements written by hand
- `../keel-plugin-protocol/src/components.rs`: the generated ones, such as
  `button` and `checkbox`, with their properties
- `examples/demo.rs`: most elements; the starter shows the layout of a page
- `../../docs/PLUGINS.md`: the design of the system (German)

Do not guess a builder method; look it up there.

## 3. Rules that break a plugin when ignored

| Rule | What happens otherwise |
|---|---|
| Never `println!`; log with `eprintln!`. Stdout belongs to the protocol, also for child processes: null their stdin, pipe or null their stdout | Keel reports unreadable messages |
| Call `run` at once in `main`; no slow setup before it | Without an answer within 10 seconds the plugin is stopped |
| Nothing slow in `update`, `load` or `view`: use a thread and `cx.proxy()` | The plugin stops reacting; Keel stops it when 1024 messages wait |
| Every id is unique on its page and stays with its item. Give `.id()` to inputs and to anything in a list that changes | Inputs lose their text or take another one's |
| Say what you have once (`sections`, `pages`, `overview`, `settings`, `commands`) and what changes in `content` | Keel ignores a second `register` |
| What you start, you stop in `closed()`; while it runs say so with `cx.busy` | Without `busy`, Keel kills the plugin at once: `closed` may not run, and processes you detached stay behind |
| No credentials in `cx.save`; use existing logins, or `cx.secret_set` and `cx.secret_get` | They are written to a plain file |
| The package builds exactly one program; commit `Cargo.lock` | Keel's install from git fails, or builds with other versions |

| To show or ask | Use |
|---|---|
| Text, also a long one to read | `text`; it does not scroll itself, the page does |
| Output that grows | `log`, `colored_log`: follows the end |
| Rows with columns | `table` |
| Entries to pick from, hierarchy | `list`, `tree` |
| One line, several lines, code to edit | `input`, `textarea`, `editor` (cannot be read-only) |
| A choice | `select`, `combobox`, `checkbox`, `radio_group` |
| Actions | `button`, `action_bar` with `icon_button` |
| A patch | `diff` |
| Waiting | `spinner` |
| A folder of the user | `cx.pick_folder(id)`, then `Plugin::folder` |

Read [best-practices.md](best-practices.md) before designing the pages, and
before adding dialogs, settings, background work or a release.

## 4. Try it

`cargo build --release`, then in Keel: Settings, Plugins, add
`target/release/my-plugin` (`.exe` on Windows). Restart it there after a new
build; on Windows turn it off before building, as a running program cannot be
replaced.

## 5. Publish

Push a tag such as `v0.1.0`. Users add the plugin under Settings, Plugins from
git: the repository's address, the tag, and the package name if the repository
has several packages. Keel builds it, so they need Rust. A newer tag with the
same prefix (the part before the last `/`) is offered as an update.
