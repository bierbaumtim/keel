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

## macOS

Not measured yet.
