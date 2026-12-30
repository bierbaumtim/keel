//! Times the reads Keel does all the time, and counts the git processes they
//! start. Run with `cargo bench -p keel-git`, or `-- <part of a name>` for some.
//!
//! The repositories are built once below `target/tmp`; delete `bench-1` there
//! to build them again. `KEEL_BENCH_RUNS` changes how often each is timed, and
//! `KEEL_BENCH_REPOS`, a file with one path per line, adds the overview of real
//! repositories, which are only read.

#![allow(
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::print_stdout,
    clippy::unwrap_used,
    reason = "test code"
)]

#[allow(dead_code, reason = "not every helper is used by the benchmarks")]
#[path = "../tests/common/mod.rs"]
mod common;

use std::fs;
use std::io::{BufWriter, Write};
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::Fixture;
use keel_git::{Area, Git, Search, Source, run_pool};

const COMMITS: usize = 50_000;
const FILES: usize = 20_000;
const TAGS: usize = 5_000;
const REMOTE_BRANCHES: usize = 500;
const SMALL_REPOS: usize = 72;
const JOBS: usize = 8;
const HISTORY_PAGE: usize = 501;
const CHANGED: &str = "d001/f00001.txt";
/// The benchmarks that need the large repository.
const LARGE: [&str; 13] = [
    "snapshot_one",
    "inspect_clean",
    "history_list",
    "history_list_no_graph",
    "history_first",
    "history_far",
    "history_first_no_graph",
    "history_far_no_graph",
    "inspect_dirty",
    "open_file_unstaged",
    "open_file_staged",
    "inspect",
    "open_file",
];

struct Bench {
    filters: Vec<String>,
    runs: usize,
}

impl Bench {
    fn wants(&self, name: &str) -> bool {
        self.filters.is_empty() || self.filters.iter().any(|part| name.contains(part))
    }

    /// One run to warm up, then the median and the slowest of the others.
    fn time(&self, name: &str, git: &Git, mut work: impl FnMut()) {
        if !self.wants(name) {
            return;
        }
        work();
        let before = git.processes_started();
        let mut times: Vec<Duration> = (0..self.runs)
            .map(|_| {
                let started = Instant::now();
                work();
                started.elapsed()
            })
            .collect();
        let processes = (git.processes_started() - before) / self.runs;
        times.sort();
        println!(
            "{name:<34}{:>8} ms{:>8} ms{processes:>7}",
            times[times.len() / 2].as_millis(),
            times[times.len() - 1].as_millis(),
        );
    }
}

fn main() {
    let bench = Bench {
        // Cargo passes `--bench`.
        filters: std::env::args()
            .skip(1)
            .filter(|arg| !arg.starts_with('-'))
            .collect(),
        runs: std::env::var("KEEL_BENCH_RUNS")
            .ok()
            .and_then(|runs| runs.parse().ok())
            .unwrap_or(7)
            .max(1),
    };
    let fixtures = kept(PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("bench-1"));
    fs::create_dir_all(&fixtures.root).unwrap();
    println!("{:<34}{:>11}{:>11}{:>7}", "", "median", "slowest", "git");

    if LARGE.iter().any(|name| bench.wants(name)) {
        large_repository(&bench, &fixtures);
    }
    if bench.wants("overview_72") {
        let repos = built(&fixtures, "small", small_repositories);
        let repos: Vec<PathBuf> = (0..SMALL_REPOS)
            .map(|n| repos.join(format!("repo{n:02}")))
            .collect();
        overview(&bench, "overview_72", &fixtures.runner(), &repos);
    }
    if let Some(list) = std::env::var_os("KEEL_BENCH_REPOS") {
        let repos: Vec<PathBuf> = fs::read_to_string(list)
            .expect("KEEL_BENCH_REPOS names a file")
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(PathBuf::from)
            .collect();
        // With the user's own git config, as the app reads them.
        overview(&bench, "overview_real", &Git::new(Vec::new(), None), &repos);
    }
}

/// A fixture whose folder stays: a dropped one deletes it, and building the
/// repositories again takes minutes.
fn kept(root: PathBuf) -> ManuallyDrop<Fixture> {
    ManuallyDrop::new(Fixture { root })
}

fn overview(bench: &Bench, name: &str, git: &Git, repos: &[PathBuf]) {
    bench.time(name, git, || {
        run_pool(repos.to_vec(), JOBS, |repo| {
            let _ = git.snapshot(&repo);
        });
    });
}

fn large_repository(bench: &Bench, fixtures: &Fixture) {
    let repo = built(fixtures, "large", large_history);
    let git = fixtures.runner();
    // An interrupted run may have left the changes of the dirty benchmarks.
    fixtures.git(&repo, &["reset", "-q", "--hard"]);

    bench.time("snapshot_one", &git, || {
        git.snapshot(&repo).unwrap();
    });
    bench.time("inspect_clean", &git, || {
        assert!(git.inspect(&repo).snapshot.is_ok());
    });

    let without_graph = Git::new(without_commit_graph(), None);
    for (name, git) in [("", &git), ("_no_graph", &without_graph)] {
        // What the list waits for; `history_first` has its count, too.
        bench.time(&format!("history_list{name}"), git, || {
            git.log(&repo, &[], &Search::None, HISTORY_PAGE).unwrap();
        });
        bench.time(&format!("history_first{name}"), git, || {
            git.log(&repo, &[], &Search::None, HISTORY_PAGE).unwrap();
            git.count_commits(&repo, &[], &Search::None).unwrap();
        });
        bench.time(&format!("history_far{name}"), git, || {
            git.log(&repo, &[], &Search::None, COMMITS + 1).unwrap();
        });
    }

    fixtures.write(&repo, CHANGED, "staged\n");
    fixtures.git(&repo, &["add", CHANGED]);
    fixtures.write(&repo, CHANGED, "unstaged\n");
    let change = git.changes(&repo).unwrap().remove(0);
    bench.time("inspect_dirty", &git, || {
        assert!(git.inspect(&repo).changes.is_ok());
    });
    // What the file viewer of the app reads.
    for (name, area) in [("unstaged", Area::Unstaged), ("staged", Area::Staged)] {
        bench.time(&format!("open_file_{name}"), &git, || {
            git.compare(&repo, &change, &Source::Work(area), true)
                .unwrap();
        });
    }
    fixtures.git(&repo, &["reset", "-q", "--hard"]);
}

/// The fixture `name`, built by `build` unless an earlier run finished it.
fn built(fixtures: &Fixture, name: &str, build: fn(&Fixture, &Path)) -> PathBuf {
    let dir = fixtures.root.join(name);
    let done = fixtures.root.join(format!("{name}.done"));
    if !done.is_file() {
        eprintln!("building the {name} fixture, once");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        build(fixtures, &dir);
        fs::write(done, "").unwrap();
    }
    dir
}

fn isolation() -> Vec<(&'static str, &'static str)> {
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    vec![("GIT_CONFIG_GLOBAL", null), ("GIT_CONFIG_NOSYSTEM", "1")]
}

fn without_commit_graph() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    isolation()
        .into_iter()
        .chain([
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "core.commitGraph"),
            ("GIT_CONFIG_VALUE_0", "false"),
        ])
        .map(|(name, value)| (name.into(), value.into()))
        .collect()
}

/// One long history over many files, with many refs: packed, as they are in a
/// repository that has been cloned, and with a commit-graph.
fn large_history(f: &Fixture, repo: &Path) {
    f.git(repo, &["init", "-q", "-b", "main"]);
    let mut import = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["fast-import", "--quiet"])
        .envs(isolation())
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufWriter::new(import.stdin.take().unwrap());
    let data = |out: &mut BufWriter<_>, text: String| {
        write!(out, "data {}\n{text}\n", text.len()).unwrap();
    };
    for commit in 1..=COMMITS {
        write!(out, "commit refs/heads/main\nmark :{commit}\n").unwrap();
        let time = 1_600_000_000 + commit * 60;
        writeln!(out, "committer t <t@example.invalid> {time} +0000").unwrap();
        data(&mut out, format!("change number {commit} of the history"));
        // The first commit adds every file, each later one changes one.
        let files = if commit == 1 {
            0..FILES
        } else {
            commit % FILES..commit % FILES + 1
        };
        for file in files {
            writeln!(out, "M 100644 inline d{:03}/f{file:05}.txt", file % 200).unwrap();
            data(&mut out, format!("content {file} {commit}\n"));
        }
    }
    for tag in 0..TAGS {
        let mark = tag * (COMMITS / TAGS) + 1;
        write!(out, "reset refs/tags/v{tag}\nfrom :{mark}\n\n").unwrap();
    }
    for branch in 0..REMOTE_BRANCHES {
        let mark = COMMITS - branch * 7;
        write!(out, "reset refs/remotes/origin/b{branch}\nfrom :{mark}\n\n").unwrap();
    }
    drop(out);
    assert!(import.wait().unwrap().success());
    f.git(repo, &["reset", "-q", "--hard", "main"]);
    for remote in 0..4 {
        let (name, url) = (
            format!("r{remote}"),
            format!("https://example.invalid/{remote}.git"),
        );
        f.git(repo, &["remote", "add", &name, &url]);
    }
    f.git(repo, &["pack-refs", "--all"]);
    f.git(repo, &["commit-graph", "write", "--reachable"]);
}

/// Clones of one small repository; some with changes, a worktree or a submodule.
fn small_repositories(f: &Fixture, dir: &Path) {
    let (origin, _) = kept(dir.to_owned()).origin_and_clone();
    for file in 0..20 {
        f.commit(&origin, &format!("file{file}"), "content");
    }
    for n in 0..SMALL_REPOS {
        let name = format!("repo{n:02}");
        f.git(dir, &["clone", "-q", "origin", &name]);
        let repo = dir.join(&name);
        if n % 4 == 0 {
            f.write(&repo, "file0", "changed");
            f.write(&repo, "new", "untracked");
        }
        if n % 9 == 0 {
            let tree = format!("../{name}-tree");
            f.git(&repo, &["worktree", "add", "-q", "-b", "side", &tree]);
        }
        if n % 12 == 0 {
            let allow = ["-c", "protocol.file.allow=always"];
            let add = ["submodule", "add", "-q", "../origin", "sub"];
            f.git(&repo, &[&allow[..], &add[..]].concat());
        }
    }
}
