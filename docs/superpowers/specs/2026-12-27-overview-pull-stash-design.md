# Overview pull with local changes

## Why

The overview's pull skips every repository with local changes, although Git often could pull it. It should try, and offer stash, pull and restore where Git refuses.

## Goals

- Every repository is pulled without stashing first, changed or not.
- After the run, one dialog lists the repositories where local changes are in the way, all ticked, with their changed files.
- "Stash, pull and restore" pulls the ticked ones with `--autostash`.

## Non-goals

- Branch switch with local changes (next, its own design).
- Stashing without being asked.

## Approaches

1. **One dialog after the run** (chosen): one answer for any number of repositories.
2. A "Stash and pull" button per row: no interruption, one click per repository.
3. Asking before the run: stashes repositories that do not need it.

## Design

- `Action::Pull` in `keel_git/src/actions.rs` no longer skips for local changes. It returns `NeedsStash` under the same conditions as `pull_here`. Unresolved conflicted files are still skipped.
- Incoming commits that conflict are aborted as today, also in a changed working tree; local changes stay.
- The dialog opens when a run ends with at least one `NeedsStash`. It runs `Action::PullHere { stash: true }` on the ticked repositories.
- Cancel leaves the rows saying "local changes are in the way"; "Retry" asks again.
- If restoring the stash conflicts, the row says so, the conflicts stay for the conflict view and the stash is kept.
- A single pull from the detail panel uses the same dialog.
- Update the two bulk-pull rules in `docs/SPEC.md` (section 2.2). Branch switch keeps skipping.
- New strings in `locales/app.yml`, `en` and `de`.

## Limits

- With pull mode "rebase", Git refuses any changed repository, also with nothing incoming, so all of them are listed.
- The repository page's "delete the kept stash" reminder does not appear for a pull started in the overview; the stash is in the stash list.

## Tests

`keel-git`: a changed file that does not overlap is pulled and keeps its change; an overlapping one gives `NeedsStash` and nothing changes; a conflicting incoming commit is aborted with the local change intact. `keel-app`: the dialog lists the refused repositories and pulls only the ticked ones.
