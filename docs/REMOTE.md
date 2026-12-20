# Viewing remote repositories (design)

Goal: open a repository that is not on the local disk and browse it like a local one,
read-only. Two kinds: (a) hosted repos (GitHub/GitLab), (b) a path on an SSH host.

## What a read needs

Keel's `Git` runner always runs `git -C <dir> ...` (`runner.rs: command`).

| Read | Needs working tree? |
|---|---|
| branches, tags, refs, log/graph, search, reflog, stashes | no, objects/refs only |
| commit diff, file history, `cat-file` of a blob, tree listing (`ls-tree`) | no |
| blame at a revision | no (`blame <rev> -- path`) |
| `status`, staged/unstaged diff, conflicts, stage/commit/merge/rebase | yes, and writes |
| submodule state, worktrees, sparse checkout | yes |

So everything that works on history works on a bare repo. The working-tree half
(status, index, conflicts, all writing actions) has no meaning remotely and is
hidden or disabled for a remote repo.

## (a) GitHub / GitLab: partial bare cache

`Git::clone_bare_cache(url, target)` (implemented, keel-git `extra.rs`) runs
`git clone --bare --filter=blob:none -- <url> <target>`: all commits and trees,
no file contents. Blobs are fetched lazily by git when a diff, file or blame
opens (the promisor remote). Cache location: `<config dir>/remote/<host>/<owner>/<repo>.git`.
Refresh: `git fetch --prune origin '+refs/heads/*:refs/heads/*' '+refs/tags/*:refs/tags/*'`
through the existing `remote` runner (askpass, timeouts, cancel already there).

Why not the REST API (`gh api`)? It needs one request per commit, file or diff,
has rate limits, and cannot give blame, graph or search. A partial clone gives the
whole existing UI for free. `gh`/`glab` stay useful for what git cannot give
(PR list, default branch, repo search for a picker, release notes via the existing
`forge.rs`). Authentication: whatever git already has (credential manager, SSH
agent, `gh auth setup-git`); Keel stores nothing.

Costs: first clone of a large repo takes minutes (trees of all commits; use
`--filter=tree:0` as a later option for huge repos, at the price of slower
history). Disk use is a cache and can be deleted at any time; removing a remote
repo from Keel deletes only its cache folder, never anything else.

## (b) SSH host + path

Two options:

1. Run git remotely: `ssh -- host git -C <path> <args>`. Always current, no copy,
   but every read is a round trip (latency, 30 s local timeout too short for
   cold ones), and the output formats are identical. Needs a `Git` variant whose
   `command()` builds `ssh` instead of `git`.
2. Fetch into a local bare cache (`git clone --bare ssh://host/path`) and use (a)'s
   machinery. Works with the existing runner unchanged, offline after the first
   fetch, but stale until refreshed and duplicates data.

Recommendation: option 2 first (zero new execution paths), option 1 only if users
need live data or the repo is too large to copy. For option 1 the remote command
is one string interpreted by the remote shell, so each argument must be quoted for
POSIX sh; that is the main safety hazard and needs a single tested `quote` function
plus fixed `-o BatchMode=yes` (no prompts; passphrases via the existing askpass),
and `--` before the host so a host cannot be an option.

## Safety rules (CLAUDE.md)

- Arguments stay lists; `--` before every URL/host/path; reject URLs, hosts and
  names starting with `-` (done in `clone_bare_cache`). No shell on our side;
  ssh option 1 adds the remote-shell quoting above.
- Credentials are never stored; URL userinfo is redacted by `redact` already.
  Do not accept `https://token@...` input without redacting it in the saved list.
- Scanning only reads: opening a remote repo clones/fetches objects, nothing is
  checked out, built or run. No hooks run in a bare clone's fetch; keep
  `core.fsmonitor=false`/`--no-optional-locks` on reads as for local ones.
- A fetched repo's config comes from our `clone`, not from the server, so the
  "repository config must not start programs" rule holds; do not enable
  `--recurse-submodules`.
- Read-only: the UI must not offer commit, push, merge, rebase, reset, delete
  branch for a remote repo (a `Repo.kind` check in the action layer, not only
  hidden buttons).

## Plan

1. (done) `clone_bare_cache` + test.
2. `fetch_cache(path)` refresh; `RemoteRepo { url, kind, cache }` in settings
   (url only, no credentials); cache path from a sanitised host/owner/repo.
3. keel-app: "Add remote repository" dialog (URL; optional `gh repo list` picker);
   repo view opens the cache with working-tree panels hidden and write actions
   refused; a refresh button and "last fetched" label.
4. File tree and blame at a ref via `ls-tree`/`blame <rev>` (the local explorer
   reads the disk; it needs a revision-based source, the main refactor).
5. SSH via option 2, then option 1 if wanted.

## Risks / open questions

- The explorer, search and preview code read the working tree directly: step 4 is
  the largest change and touches `view/repo/*`.
- Lazy blob fetches make diffs and blame slow and network-bound; need a spinner and
  a longer timeout than `LOCAL_TIMEOUT` for these reads on a remote cache.
- Servers that do not support filters (old self-hosted, some SSH hosts) silently
  fall back to a full clone; check `partialclonefilter` after cloning and tell the user.
- Many repos x big caches: need a size display and "clear cache".
- Private repos: the first clone may prompt for login; reuse askpass flow.
- Cache folder names from hosts/owners must be sanitised (no `..`, separators).
