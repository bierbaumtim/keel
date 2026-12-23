# Keel

Desktop app (Rust, GPUI) for working with many Git repositories and running ASP.NET servers. Targets macOS and Windows. Features and setup: `README.md`. Design: `docs/SPEC.md` (German).

## Commands

- Run with `cargo run -p keel-app` (the binary is `keel`), test with `cargo test`.
- Run `cargo test -p keel-dotnet -- --ignored` for the one test that needs the .NET SDK.
- Lint with `cargo clippy --all-targets`.
- Build the macOS app with `scripts/package-macos.sh`, not by copying binaries by hand.
- `cfg(windows)` code is not compiled, linted or tested by these commands on macOS.

## Layout

- `crates/keel-app`: GPUI interface (`src/view/`), state, settings.
- `crates/keel-git`: runs the installed `git` CLI, parsers, scan and operations.
- `crates/keel-dotnet`: project scan, build and run, ports, and the `keel-dotnet` program: the .NET servers as a plugin (not in Keel's packages; installed from git by its tag).
- `crates/keel-plugin-protocol`, `keel-plugin-sdk`, `keel-ui-codegen`: the plugin system (`docs/PLUGINS.md`).
- `crates/keel-process`: process trees, shared by the two above.

Only `keel-app` depends on UI crates. `keel-app` does not depend on `keel-dotnet`; it only starts the plugin program.

Releases: `vX.X.X` (Keel), `protocol/vX.X.X` (protocol and SDK, same version), `plugin/dotnet/vX.X.X`; each has its own version and pipeline, see `README.md`.

## UI

- `gpui-kit` is pinned to an exact version and brings its own GPUI. Do not add `gpui` as a dependency.
- Before building a UI element, look for one in `gpui-kit` / `gpui-component`, then in `src/view/`.
- A page is built like the others (`search_page`, `activity_page`): a toolbar in `panel(cx)` and the content in a second `panel(cx).flex_1().min_h_0()`, both from `view/style.rs`; list rows get `row_hover` and `rounded_md`. Compare with a sibling page before finishing one.
- Every UI string goes into `crates/keel-app/locales/app.yml` with `en` and `de`, and is read with `t!`.

## Dependencies

- Check the registry (`cargo info <crate>`) before adding or upgrading a crate; do not pick a version from memory.

## Git

- Commit messages: `<type>(<target>): <text>`. Types: `feat`, `fix`, `perf`, `refactor`, `docs`, `test`, `build`, `ci`, `chore`. Targets: `keel`, `sdk`, `plugin-dotnet`. The release notes are made from them (`README.md`, Releases).
- Never commit or push `Cargo.lock`, though it is tracked: stage files by name, not with `git add -u` or `-a`.

## Safety rules

- Removing a repository or project from Keel must not delete files on disk, with one exception: the cache Keel itself made of a remote repository (a bare folder below its own `remote` folder, `remote::is_ours`).
- Scanning only reads files. Building or starting a project runs its code, so it happens only on an explicit user action.
- Run git through `keel_git::Git`, with arguments as a list, never through a shell. Reject names from outside that start with `-`.
- Parse only machine-readable git output (`--porcelain`, `-z`, `--format`), never translated messages.
- Status and other background reads use `core.fsmonitor=false` and `--no-optional-locks`: a scanned repository's config must not start programs.
- Keel stores no credentials. An SSH passphrase is passed through, never stored or logged. Credentials in URLs are redacted.
- Push forces only with `--force-with-lease`. Merge and rebase never autostash; pull only after the user confirms it in a dialog.

## Tests

- Git behaviour is tested against real temporary repositories, isolated from the user's git config (`crates/keel-git/tests/common/mod.rs`). UI tests in `keel-app` use `gpui-kit`'s `test-support`.
