<img src="assets/icon.svg" alt="" width="128">

# Keel

A desktop app for developers, written in Rust with [GPUI](https://www.gpui.rs). It works with many Git repositories at once and runs ASP.NET servers.

> [!WARNING]
> **Keel is beta software.** Expect bugs and unfinished parts.
>
> It is a private tool that I build for my own use and make publicly available. You are welcome to use it, but it comes without support or any warranty, and features can change or disappear at any time.

Developed on macOS; Windows is a target but has not been tried on a real machine yet.

## Features

**Git**, through the installed `git` command line:

- Add single folders or scan a folder for repositories; clone and init
- Browse a repository that is not on the disk (any address git can clone, over HTTPS or SSH) read-only: history, branches, tags, files, blame
- Add single folders or scan a folder for repositories; clone and init
- Staging by file, hunk and line, commit, push
- History graph, branches, tags, stashes, remotes, blame and file history
- Side-by-side diff with editing of the working tree, image comparison, hex view
- Values in `.env`, `appsettings*.json`, key files and other secret files are hidden, in file views, diffs, blame and search, until you reveal them
- Merge preview, conflict resolution, interactive rebase, cherry-pick, worktrees
- Reflog, to get back what a reset, rebase or deleted branch left behind
- Sparse checkout of chosen folders and files; blame skips the commits in `.git-blame-ignore-revs`
- Across all repositories: text search, recent commits, and clean-up of merged or gone branches

Keel stores no credentials of its own. It uses your existing credential helpers, SSH agent and signing setup, and passes an SSH or GPG key passphrase through when one is asked for. A plugin can keep secrets in the system keychain through Keel, apart from other plugins; other programs of your user can read the keychain too.

**Notifications** from GitHub and GitLab, read through the `gh` and `glab` CLIs with their own login (install and log in to them first; Keel stores nothing). The sidebar shows the unread count.

**Servers** (ASP.NET), as the `keel-dotnet` plugin, which is not part of Keel's packages. Add it under Settings → Plugins from git, with this repository's address, a `plugin/dotnet/v…` tag and the package name `keel-dotnet`; Keel builds it, which needs Rust:

- Finds `.csproj` files under a folder
- Builds, runs, restarts and stops them, with coloured, filterable console output
- Shows the ports each server is actually listening on
- Saved groups that show several consoles in one tab; a page and a status dot in the sidebar for each server
- Opens a server's repository and warns before a bulk pull or switch under a running server
- The overview no longer has a servers side; the plugin's Servers page lists them

The interface is available in English and German, with a light and a dark theme. `Cmd+K` (`Ctrl+K` on Windows) opens the command palette.

**Plugins**, programs of your own that add pages, commands, menus, shortcuts and dialogs without rebuilding Keel:

- Written in Rust with `crates/keel-plugin-sdk`; the interface is described there and drawn by Keel
- In a repository of its own, a plugin depends on a released version: `keel-plugin-sdk = { git = "https://github.com/bierbaumtim/keel", tag = "protocol/v0.1.0" }`
- Added under Settings → Plugins; a plugin is a program with all your rights, so add only ones you trust
- Example with a gallery of elements: `cargo build -p keel-plugin-sdk --example demo`, then add `target/debug/examples/demo`
- Design and protocol: `docs/PLUGINS.md` (German)
- Writing one with Claude Code: `claude plugin marketplace add bierbaumtim/keel`, then `claude plugin install keel-plugin-dev@keel` installs a skill with best practices and a starter plugin

## Requirements

- A current stable Rust toolchain
- Git 2.38 or newer
- .NET SDK 8 or newer, only for the server features

## Build and run

```bash
cargo run --release -p keel-app
```

### Install on macOS

Builds `target/package/Keel.app`, which is not signed or notarised:

```bash
scripts/package-macos.sh
```

```bash
cp -R target/package/Keel.app /Applications/
```

### Install on Windows

Installs for the current user with a Start menu entry:

```powershell
.\scripts\package-windows.ps1
```

## Settings

Repositories, projects, groups and preferences are kept in `keel/config.toml` in the platform's configuration folder (macOS: `~/Library/Application Support/keel/config.toml`). Removing a repository or project from Keel deletes no files.

Keel recognises files with secrets by their name; more patterns can be added under Settings → Secrets. Comments stay readable, except for disabled settings such as `# TOKEN=…`. This only hides them on screen: it is no secret scanner, a value spread over several lines can stay visible in `appsettings*.json` and XML files, and console output of servers is not covered.

Building or starting a project runs code from that project. This happens only when you ask for it, never during a scan.

## Development

| Crate | Content |
| --- | --- |
| `crates/keel-app` | GPUI interface, state, settings |
| `crates/keel-git` | Git runner, parsers, repository scan and operations |
| `crates/keel-dotnet` | Project scan, build and run, ports |
| `crates/keel-process` | Process trees |
| `crates/keel-plugin-protocol` | Messages between Keel and plugins, component list |
| `crates/keel-plugin-sdk` | Builders and event loop for plugins |
| `crates/keel-ui-codegen` | Writes the component list from `gpui-component`; run it after updating `gpui-kit` |
| `crates/keel-process` | Process groups and stopping process trees |

```bash
cargo test
```

```bash
cargo clippy --all-targets
```

One test runs a real web app and needs the .NET SDK:

```bash
cargo test -p keel-dotnet -- --ignored
```

### Releases

`scripts/release.sh` sets the version, tests, commits, tags and, after a question, pushes. In Claude Code, `/release` does the same and watches the pipelines.

```bash
scripts/release.sh keel 0.1.1
```

Several go in one call, such as `protocol 0.2.0 keel 0.2.0`; the kinds are `keel`, `protocol` and `dotnet`. The pushed tag starts the pipeline of its kind; one that differs from the version in the `Cargo.toml` is refused.

| Tag | Releases | Version in |
| --- | --- | --- |
| `vX.X.X` | Keel for macOS (signed) and Windows | `Cargo.toml` |
| `protocol/vX.X.X` | Protocol and SDK, for plugins | `crates/keel-plugin-protocol` and `crates/keel-plugin-sdk` |
| `plugin/dotnet/vX.X.X` | The .NET plugin, built by Keel from the tag | `crates/keel-dotnet` |

The release notes are made from the commits since the last tag of the same kind (`scripts/changelog.sh <tag>`), so commit messages have the form `<type>(<target>): <text>`, such as `fix(keel): keep the tab when a repository is removed`.

- Types, each a group of its own: `feat`, `fix`, `perf`, `refactor`, `docs`, `test`, `build`, `ci`, `chore`. A `!` before the colon marks a breaking change.
- Targets: `keel`, `sdk` (the protocol and the SDK) and `plugin-dotnet`; several with a comma, `fix(keel,sdk): …`. A commit is only in the notes of its targets, without a target in all of them.
- CI warns about messages in another form, but does not fail.

Keel and the plugin are only released with a released protocol: if it has changed since the last `protocol/v…` tag, release it first. `scripts/check-release.sh <tag>` checks this for a local tag.

Keel's packages contain the licenses of its dependencies. A dependency with a license that is not in `about.toml` stops the release; `scripts/license-notices.sh` writes the same file locally.

How the code is put together: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

The design is described in [docs/SPEC.md](docs/SPEC.md) (German).

## License

[MIT](LICENSE)
