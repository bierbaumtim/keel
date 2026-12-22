# Performance measurements

The plan these numbers belong to: [GIT_PERFORMANCE_PLAN.md](GIT_PERFORMANCE_PLAN.md).

## How to measure

```
cargo bench -p keel-git
cargo bench -p keel-git -- history          # only names containing this
```

The first run builds two sets of repositories below `target/tmp/bench-1` (some minutes, 64 MB). `KEEL_BENCH_REPOS=<file with one path per line>` adds the overview of real repositories, which are only read. `KEEL_BENCH_RUNS` sets how often each is timed (7).

Times move with whatever else the machine does: compare runs made one after the other. The number of git processes does not move, and tests hold it (`crates/keel-git/tests/processes.rs`, `viewer.rs` in the app).

## Windows

AMD Ryzen 5 2600 (12 threads), Windows 11, git 2.55. "Before" is the state after phase 0; each later step adds a column.

| Benchmark | Before: median | git processes |
|---|---|---|
| `snapshot_one` | 963 ms | 3 |
| `inspect_clean` | 903 ms | 3 |
| `inspect_dirty` | 884 ms | 3 |
| `history_first` | 540 ms | 4 |
| `history_first_no_graph` | 1030 ms | 4 |
| `history_far` | 1370 ms | 2 |
| `history_far_no_graph` | 1087 ms | 2 |
| `open_file_unstaged` | 537 ms | 5 |
| `open_file_staged` | 845 ms | 8 |
| `overview_72` (generated) | 5.7 s | 228 |
| `overview_real` (72 real repositories) | 8.0 s | 218 |

`history_first` is the newest 501 commits and their count; `history_far` reads all 50 000. A commit-graph halves the first and makes the second slower.

### Phase 1, steps 1.1 to 1.5

Both columns were run one right after the other. The machine was slower than for the table above, so compare only within this one.

| Benchmark | Before | After | Change | git processes | Step |
|---|---|---|---|---|---|
| `open_file_unstaged` | 875 ms | 452 ms | −48 % | 5 → 4 | 1.3 |
| `open_file_staged` | 1175 ms | 470 ms | −60 % | 8 → 6 | 1.3 |
| newest history page visible | 665 ms | 369 ms | −45 % | 4 → 2 | 1.4 |
| `overview_real` (72 real repositories) | 12.9 s | 10.4 s | −19 % | 218 → 149 | 1.1 |
| `overview_72` (generated) | 8.2 s | 7.2 s | −12 % | 228 → 156 | 1.1 |
| `snapshot_one` | 1285 ms | 1132 ms | −12 % | 3 → 2 | 1.1 |
| `inspect_clean`, `inspect_dirty`, `history_far` | unchanged within the noise | | | | |

Not in those benchmarks:

- **1.5, slowest repositories first:** 8.2 → 6.6 s over the 72 real repositories, median of 5 runs of the same git calls from a script. It needs the times of an earlier read, so the first refresh after the start does not gain.
- **1.2, no repeated read on focus:** held by a test, not timed.

## macOS

Not measured yet.
