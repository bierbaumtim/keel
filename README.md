# Keel

A desktop app for developers, written in Rust with [GPUI](https://www.gpui.rs). It works with many Git repositories at once and runs ASP.NET servers. "Keel" is a working title.

Early stage (0.1.0), for personal use. Developed on macOS; Windows is a target but has not been tried on a real machine yet.

## Features

**Git**, through the installed `git` command line:

- Overview of all repositories with bulk fetch, pull, branch switch and submodule update
- Add single folders or scan a folder for repositories; clone and init
- Staging by file, hunk and line, commit, push
- History graph, branches, tags, stashes, remotes, blame and file history
- Side-by-side diff with editing of the working tree, image comparison, hex view
- Values in `.env`, `appsettings*.json`, key files and other secret files are hidden, in file views, diffs, blame and search, until you reveal them
- Merge preview, conflict resolution, interactive rebase, cherry-pick, worktrees
- Reflog, to get back what a reset, rebase or deleted branch left behind
- Sparse checkout of chosen folders and files; blame skips the commits in `.git-blame-ignore-revs`
- Across all repositories: text search, recent commits, and clean-up of merged or gone branches

Keel stores no credentials. It uses your existing credential helpers, SSH agent and signing setup, and passes an SSH or GPG key passphrase through when one is asked for.

**Servers** (ASP.NET):

- Finds `.csproj` files under a folder
- Builds, runs, restarts and stops them, with coloured, filterable console output
- Shows the ports each server is actually listening on
- Saved groups that show several consoles in one tab
- Links a server to its repository and warns before a bulk pull or switch under a running server

The interface is available in English and German, with a light and a dark theme. `Cmd+K` (`Ctrl+K` on Windows) opens the command palette.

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

The design is described in [docs/SPEC.md](docs/SPEC.md) (German).
