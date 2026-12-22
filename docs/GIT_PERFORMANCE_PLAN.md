# Git performance: analysis and plan

Status: agreed scope is phase 0 and 1. Phase 0 and steps 1.1 to 1.5 are done (2026-12-22); the results are in [PERFORMANCE.md](PERFORMANCE.md). Step 1.6 is open.

## 1. What drives the time

1. **Starting a git process is the unit of cost.** On the Windows machine measured, any git call costs 60–75 ms before it does anything. Keel's speed is mostly *how many processes* it starts and *how many of them wait for each other*.
2. **Calls in a row add up, calls side by side do not.** Running independent calls in parallel already took one repository's state from ~0.8 s to ~0.4 s.
3. **Parallelism has a ceiling.** 72 repositories take about 7 s at 8 jobs, and more jobs barely help. Beyond that point only *less work* helps.
4. **Parsing and layout in Rust are not where the time goes** (not profiled; the process times alone explain the totals).

## 2. Measurements

Windows 11, git 2.55, `git.exe` called directly. Test repository: 50 000 commits, 20 000 files, 5 000 tags, 500 remote branches, 4 remotes.

| Call | Time | Note |
|---|---|---|
| `git --version` (pure process start) | 62 ms | the floor for every call |
| `log`, newest 501 commits, no commit-graph | 416 ms | |
| `log`, newest 501 commits, with commit-graph | 162 ms | 2.5× faster |
| `log`, 50 001 commits (a far history page) | 0.9–1.0 s | 7 MB of output |
| `rev-list --count` | 116–391 ms | run again on every history refresh |
| `for-each-ref`, 5 500 packed refs, all fields | 190 ms | 77 ms for names only |
| `status`, 20 000 files | 893 ms | the untracked cache did not help here |
| `ls-files -s` | 101 ms | cached since the last change |
| Open a changed file (old side + diff), in a row | 375 ms | |
| Same, side by side | 250 ms | −33 % |

Overview over your 72 repositories, 8 jobs, median of 3 runs (read-only):

| Arrangement | Total | Median per repo | Slowest repo |
|---|---|---|---|
| As now: filter config → branches → status | 7.4 s | 533 ms | 4.4 s |
| Branches read in parallel | 7.2 s | 505 ms | 4.3 s |
| Branches not read at all | **6.1 s** | 380 ms | 3.9 s |

One at a time, `status` sums to 13.1 s, the filter config to 5.3 s and the branch list to 5.5 s.

A trap found on the way: with 5 500 *loose* ref files, listing refs took 2.5 s instead of 0.08 s. Your repositories have at most 21, so this does **not** affect you. It matters for benchmarks, which must pack refs.

## 3. Plan

"Measured" means a number from section 2. "Estimate" is derived from per-call times and needs a benchmark before it counts.

### Phase 0: safety net (before any optimisation)

| # | What changes | Why it helps | Gain |
|---|---|---|---|
| 0.1 | Commit the speed-up that is already in the working tree | Each later step gets its own commit and its own before/after | none, clean baseline |
| 0.2 | Fix the 4 tests that fail on Windows | A red suite hides new failures | none |
| 0.3 | Add a Windows job to CI (it runs on macOS only today) | All `cfg(windows)` code and the platform where speed matters are untested | none |
| 0.4 | Count git processes in tests (test-only counter in `Git`) | A deterministic guard: "a snapshot starts at most 3 processes". Timing tests are flaky, counts are not | none, prevents regressions |
| 0.5 | Benchmarks and a generated large repository (section 5) | Every gain below gets proven or dropped | none |

### Phase 1: large gain, low risk

| # | What changes | Why it helps | Expected gain | Risk |
|---|---|---|---|---|
| 1.1 | Overview reads branch names only when the "switch branch" field opens | They are used only for its suggestions, but cost one process per repository on every refresh | **Measured: 7.4 s → 6.1 s (−18 %)** | Suggestions appear a moment later |
| 1.2 | Focus refresh does not read again what is being read or was read under 2 s ago | Today a second focus during a refresh marks every pending repository to be read **twice** | Estimate: up to half the work when switching windows quickly | A change made within those 2 s shows at the next refresh. Refresh after an action stays unconditional |
| 1.3 | Opening a file reads old side, new side and diff side by side, asking for the filter config once | 5–8 processes in a row per click | **Measured: 375 → 250 ms (−33 %)**; more for staged files (estimate) | Low. The size check must still come before reading a blob |
| 1.4 | History shows the list first and counts commits afterwards | The pager waits for a count the list does not need | Estimate: list visible after ~230 instead of ~420 ms on the large repository | The pager appears a moment later |
| 1.5 | Overview starts with the repositories that took longest last time | With 8 workers, a 4 s repository started late adds to the total | Estimate: −0.5 to −1 s | None known; only the order changes |
| 1.6 | **Last, once 1.1–1.5 are implemented and tested:** offer to write a commit-graph for large repositories | git can walk history without opening every commit | **Measured: 416 → 162 ms** for the newest commits of 50 000; small on small repositories. 22 of your 72 repositories have one already. The phase 0 benchmark shows the other side: reading all 50 000 commits got slower with it (1087 → 1370 ms) | Writes into the repository, so only on an explicit action |

## 4. Abandoned ideas

### Dropped after review

No noticeable gain, or too much risk for it. The numbers in front are the ones of the first proposal.

| # | Idea | Gain it promised | Why dropped |
|---|---|---|---|
| 2.1 | After an action, re-read only what it can change | Estimate: −30 to −40 % until the page settles | High risk of showing stale data |
| 2.2 | A new refresh cancels the reads of the one it replaces | None when idle | No noticeable gain; a wrong cancel flag would stop a writing action |
| 2.3 | Overview and repository tab share one read on focus | 3–4 processes per focus | Not noticeable; the two count untracked files differently |
| 2.4 | The focused overview row reads status once | ~150 ms for one row | Not noticeable |
| 2.5 | Keep the last known overview on disk | Rows filled at start (perceived only) | Old data could be taken as current |
| 2.6 | Move the two git calls on the UI thread to the background | A 60–150 ms freeze in two places | Not worth the risk of overwriting typed text |
| 3.1 | Index refs by commit id for the history rows | A few ms per frame, only with thousands of tags | No noticeable gain |
| 3.2 | Wait for git by closed pipes instead of polling | ≤ 10 ms per call | Touches timeout, cancel and process killing |
| 3.3 | Find a repository's lock without starting git | ~70 ms per action | A wrong key lets two writes run at once |
| 3.4 | Read all remote addresses with one `git remote -v` | 70–150 ms with several remotes | Little gain, and its output is meant for people |

### Rejected during the analysis

| Idea | Why not |
|---|---|
| Cache the filter config that protects reads | A stale entry would run a program a repository's config names. 70 ms is not worth a security hole |
| `core.fsmonitor=true` (git's own file watcher) | One background daemon per repository, which on Windows keeps folders locked. Gain unmeasured, and it changes a safety rule |
| `git2` / `gix` instead of the git CLI | Rewrites the foundation; filters, hooks, credentials and config would behave differently from your terminal |
| Long-running `git cat-file --batch` per repository | Saves process starts, but adds process lifetime handling and keeps folders open. Revisit only if 1.3 is not enough |
| More parallel jobs | Measured: 8 → 32 jobs gains only ~0.4 s |
| Read branch names from the files in `.git` | Breaks with the reftable format; 1.1 gets the same gain safely |
| `--date-order` or default order for history | The graph relies on topological order; with a commit-graph the difference is small |
| `core.untrackedCache` | Measured no gain (963 vs 893 ms) with reads that never write the index |
| Show the result of a stage before git confirms it | The list could claim something that did not happen |

## 5. Tests and benchmarks

### Regression tests, per step

| Step | Test that must exist first or with it |
|---|---|
| 0.4 | Process counts for snapshot, inspect, history, open file, stage |
| 1.1 | Suggestions list the branches after the field opens (UI) |
| 1.2 | Two quick focus events read each repository once; a refresh after an action still reads again |
| 1.3 | Same content as before for staged, unstaged, untracked, renamed, conflicted, binary, too large |
| 1.4 | List appears, then the total is right; search results without a graph |
| 1.5 | Every repository is still read exactly once |
| 1.6 | Nothing is written without the click; history reads the same before and after |

What exists today: about 70 git tests against real temporary repositories, 11 UI tests, fuzz tests for parsers, **no benchmarks**.

### Benchmarks

A small own runner (`cargo bench -p keel-git`, `harness = false`), so no new dependency. It builds its repositories once under `target/`, and prints median time, slowest run and number of git processes.

| Benchmark | Repository | Proves |
|---|---|---|
| `snapshot_one` | 20 000 files | 1.1 |
| `overview_72` | 72 small repositories, some worktrees and submodules | 1.1, 1.5 |
| `inspect_clean`, `inspect_dirty` | large | the speed-up of 0.1 stays |
| `history_first`, `history_far`, with and without commit-graph | 50 000 commits | 1.4, 1.6 |
| `open_file_staged`, `open_file_unstaged` | large | 1.3 |

Results go into `docs/PERFORMANCE.md`, one column per step, separate for Windows and macOS. CI gates on the process counts, not on times. An optional path to one of your real repositories lets the same benchmarks run against it.

## 6. Order of work

1. Phase 0 completely.
2. 1.1, 1.3, 1.2 (largest proven gains first), then 1.4 and 1.5.
3. Test and measure all of them.
4. Then 1.6.

Not covered: nothing was measured on macOS. Process start is much cheaper there, so gains from fewer processes will be smaller, while gains from doing less work in `status` or `log` stay.
