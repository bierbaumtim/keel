# How Keel is put together

A short map for someone new to the code. Features and setup are in the [README](../README.md); the design and its reasons are in [SPEC.md](SPEC.md) and [PLUGINS.md](PLUGINS.md) (both German).

## Crates

| Crate | What it is |
|---|---|
| `keel-app` | The window (GPUI, through `gpui-kit`). The only crate with UI code. The binary is `keel`. |
| `keel-git` | Runs the installed `git` CLI and parses its machine-readable output. |
| `keel-process` | Starts programs and stops them with everything they started. |
| `keel-plugin-protocol` | The messages between Keel and a plugin. |
| `keel-plugin-sdk` | What a plugin is written with. |
| `keel-ui-codegen` | Writes the SDK's UI elements from the components of `gpui-component`. |
| `keel-dotnet` | The .NET servers, as a plugin. `keel-app` does not depend on it. |

## Where state lives

- `Keel` (`view.rs`) is the window: the repositories of the overview, the open tabs and the dialogs.
- `RepoView` (`view/repo.rs`) is the tab of one repository. `Keel` creates one per open tab.
- `Config` (`config.rs`) is what survives a restart. The state of a repository is never stored, only read from git.
- A plugin is a process of its own (`plugin.rs`). What it registered and sent last is kept per plugin in `view/plugins.rs`.

## Work in the background

The UI thread never waits for git, a build, a plugin or the keychain.

- Work that starts programs runs on `worker::spawn`. The result comes back over a channel, which a `cx.spawn` task reads and applies to the view. `background` in `view/repo.rs` is the short form of this.
- Other blocking work runs on `cx.background_spawn`.
- Tests wait for both, so no bare threads in `keel-app`. The exception is the three threads that read and write a plugin's pipes (`plugin.rs`).

## Where each screen is

All below `crates/keel-app/src/view/`.

| Screen | File |
|---|---|
| Frame of the window: sidebar, tabs, status bar | `shell.rs` |
| Overview of all repositories | `overview.rs`, `render.rs` |
| Search and activity over all repositories | `across.rs` |
| Notifications of GitHub and GitLab | `notifications.rs` |
| Settings | `settings.rs`, `plugins/installed.rs` |
| Repository: changes and diff | `repo/render.rs`, `viewer.rs`, `repo/preview.rs`, `repo/edit.rs` |
| Repository: history, branches, tags, stashes | `repo/history.rs` and `repo/history/` |
| Repository: all files | `repo/explorer.rs` |
| Repository: worktrees, submodules, blame | `repo/extra.rs` |
| Merge, rebase, conflicts | `repo/merge.rs`, `repo/three.rs` |
| Command center and shortcuts | `command.rs`, `repo/nav.rs` |
| Pages of plugins | `plugins/pages.rs`, drawn by `plugins/surface.rs` |
| Dialogs (their shared frame) | `modal.rs` |
| Dialogs: clone, branch cleanup, stash first, passphrase, add plugin | `clone.rs`, `cleanup.rs`, `stash.rs`, `prompt.rs`, `plugin_install.rs` |

Used by several screens: the bar of actions (`bar.rs`) and the panels and colours (`style.rs`).

## Plugins

`plugin.rs` starts the program and moves messages. `view/plugins/messages.rs` decides what each one does. A plugin registers its pages, commands and settings once; later updates bring the content (`view/plugins/contents.rs`). It sends a tree of elements, never code that runs in Keel.
