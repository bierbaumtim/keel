# Separate releases for Keel, the protocol and the .NET plugin

Status: approved on 2026-12-23.

## Why

Keel, the plugin protocol and the .NET plugin change at different speeds. Each gets its own
version, tag and pipeline. Plugins outside this repository can depend on a fixed protocol version.

## Not included

- Prebuilt or signed plugin downloads, and plugins in Keel's packages.
- Publishing to crates.io.
- An update button. Keel keeps showing a hint; the user installs the new tag.

## Decisions

| Question | Decision |
|---|---|
| Tags | `vX.X.X`, `protocol/vX.X.X`, `plugin/dotnet/vX.X.X` |
| Protocol in Keel | path dependency, plus a check at release time (on trial) |
| Protocol in other plugins | git dependency on a `protocol/v…` tag |
| .NET plugin | installed by git tag, never bundled |

Rejected for the protocol: a git dependency in Keel itself. Every change would need a tag first,
and the tests would see two copies of the protocol.

## Versions

- `keel-plugin-protocol` and `keel-plugin-sdk` get their own version, starting at `1.2.0`. A test
  checks that it starts with the protocol's `VERSION` (`1.2`).
- `keel-dotnet` gets its own version.
- The workspace version stays Keel's.
- A tag that differs from its version stops the release.

## Pipelines

Each one starts with its cheap checks on Linux.

**Keel** (`release.yml`): the current pipeline with the tag pattern `v*.*.*`, without `keel-dotnet`.
It stops if `crates/keel-plugin-protocol` (source or `Cargo.toml`) differs from the newest `protocol/v…` tag. The SDK
does not count: nothing in Keel's package contains it.

**Protocol** (`release-protocol.yml`): tests protocol and SDK on Linux, then creates a release
without files. The text shows the line for `Cargo.toml`.

**.NET plugin** (`release-dotnet.yml`): stops if the protocol or the SDK differs from the newest
`protocol/v…` tag, because the plugin contains both. Tests on Windows, since the tests do not
support Linux and macOS minutes are expensive. Then creates a release without files. The text
shows address, tag and package name for Keel's install dialog.

Only Keel's releases are marked as latest. The notes of each compare with the previous tag of the
same prefix.

## Changes in Keel

1. **Update hint.** `latest_tag` only looks at tags with the same part before the last `/` as the
   installed tag; tags without `/` are compared with each other.
2. **Building without a lock file.** `--locked` is used only if the plugin's workspace has a
   `Cargo.lock`. Without one, each build takes the newest crate versions.
3. **Installing a newer tag** replaces the entry with the same address and package name, and keeps
   its id, data and open tabs. Today it adds a second, empty plugin.
4. **Taking over the old entry.** If no entry matches by address, an install replaces one whose
   program has the same file name and no longer exists. This keeps the servers of an existing
   `dotnet` entry after Keel stops shipping the program.
5. **Bundling removed** from `package-macos.sh`, `package-windows.ps1` and `release.yml`, and the
   automatic entry with the server handover (`migrate_servers`) from `config.rs`. Old tabs in a
   config file stay readable.
6. **Documentation**: `README.md`, `CLAUDE.md`, `docs/PLUGINS.md`, `docs/SPEC.md`.

## Consequences to accept

- Everyone needs Rust to install the .NET plugin. The repository will be public before others use it.
- After updating Keel, an existing `dotnet` plugin does not start until it is installed from git.
- A config from before the plugin (2026-12-21) that was never opened with a newer Keel loses its
  server list.

## Checks

- Tests for the changes 1 to 4, against real temporary repositories where git is involved.
- The version and protocol checks are tried locally in a temporary clone with test tags.
- The pipelines themselves can only run once the GitHub quota is reset.

## Order of the first releases

1. `protocol/v1.2.0`
2. `plugin/dotnet/v…`
3. `v…`
