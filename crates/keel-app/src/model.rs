//! The rows of the overview and the order they are shown in.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::Path;

use keel_git::{Action, Head, Outcome, Snapshot};

use crate::config::RepoEntry;

#[derive(Debug, Clone)]
pub enum Job {
    Idle,
    Queued,
    Running,
    Finished(Action, Outcome),
}

#[derive(Debug)]
pub struct Row {
    pub entry: RepoEntry,
    pub snapshot: Option<Result<Snapshot, String>>,
    pub job: Job,
    pub checked: bool,
}

impl Row {
    pub fn new(entry: RepoEntry) -> Self {
        Self {
            entry,
            snapshot: None,
            job: Job::Idle,
            checked: false,
        }
    }

    pub fn info(&self) -> Option<&Snapshot> {
        self.snapshot.as_ref()?.as_ref().ok()
    }

    pub fn branch(&self) -> String {
        match self.info().map(|info| &info.status.head) {
            Some(Head::Branch(name)) => name.clone(),
            Some(Head::Detached(oid)) => format!("({oid})"),
            None => String::new(),
        }
    }

    pub fn busy(&self) -> bool {
        matches!(self.job, Job::Queued | Job::Running)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Name,
    Branch,
    Sync,
    Changes,
    Fetched,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    /// Header of the repositories found in one scanned folder.
    Group(String),
    Repo(usize),
}

#[allow(
    clippy::indexing_slicing,
    reason = "`a` and `b` are row numbers, and `text` has one entry per row"
)]
/// `text` is each row's lowercased key for the columns that sort by one.
fn compare(rows: &[Row], text: &[String], a: usize, b: usize, column: Column) -> Ordering {
    let by_text = text[a].cmp(&text[b]);
    let (a, b) = (&rows[a], &rows[b]);
    let sync = |row: &Row| row.info().and_then(|i| i.status.ahead_behind);
    let changes = |row: &Row| {
        row.info().map(|i| {
            let other = i.status.changed + i.status.untracked;
            (i.status.conflicted, other)
        })
    };
    match column {
        Column::Name | Column::Branch => by_text,
        Column::Sync => sync(a).cmp(&sync(b)),
        Column::Changes => changes(a).cmp(&changes(b)),
        Column::Fetched => {
            let fetched = |row: &Row| row.info().and_then(|i| i.last_fetch);
            fetched(a).cmp(&fetched(b))
        }
    }
}

/// Filtered and sorted rows. Worktrees stay directly below their repository.
/// A conflict, an unfinished merge or the like, or commits not pushed.
fn needs_attention(info: &Snapshot) -> bool {
    info.status.conflicted > 0
        || info.operation.is_some()
        || info.status.ahead_behind.is_some_and(|(ahead, _)| ahead > 0)
}

#[allow(
    clippy::indexing_slicing,
    reason = "every index is from `0..rows.len()`, and `groups` has one entry per row"
)]
pub fn lines(
    rows: &[Row],
    filter: &str,
    column: Column,
    descending: bool,
    grouped: bool,
    attention: bool,
) -> Vec<Line> {
    let filter = filter.to_lowercase();
    let by_path: HashMap<&Path, usize> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| (row.entry.path.as_path(), index))
        .collect();
    // The row that decides where a family goes: the main repository if listed.
    let head = |index: usize| {
        by_path
            .get(rows[index].entry.family())
            .copied()
            .unwrap_or(index)
    };
    // Built once: sorting compares each row many times.
    let groups: Vec<String> = (0..rows.len())
        .map(|index| {
            rows[head(index)]
                .entry
                .root
                .as_ref()
                .filter(|_| grouped)
                .map(|root| root.display().to_string())
                .unwrap_or_default()
        })
        .collect();
    let text: Vec<String> = rows
        .iter()
        .map(|row| match column {
            Column::Name => row.entry.name().to_lowercase(),
            Column::Branch => row.branch().to_lowercase(),
            _ => String::new(),
        })
        .collect();

    let mut shown: Vec<usize> = (0..rows.len())
        .filter(|&index| {
            let row = &rows[index];
            if attention && !row.info().is_some_and(needs_attention) {
                return false;
            }
            filter.is_empty()
                || row
                    .entry
                    .path
                    .to_string_lossy()
                    .to_lowercase()
                    .contains(&filter)
                || row.branch().to_lowercase().contains(&filter)
        })
        .collect();
    shown.sort_by(|&a, &b| {
        let (head_a, head_b) = (head(a), head(b));
        let order = compare(rows, &text, head_a, head_b, column);
        groups[a]
            .cmp(&groups[b])
            .then(if descending { order.reverse() } else { order })
            .then_with(|| rows[a].entry.family().cmp(rows[b].entry.family()))
            .then_with(|| (a != head_a).cmp(&(b != head_b)))
            .then_with(|| rows[a].entry.path.cmp(&rows[b].entry.path))
    });

    let mut lines = Vec::new();
    let mut current = None;
    for index in shown {
        if grouped {
            let name = &groups[index];
            if current != Some(name) {
                lines.push(Line::Group(name.clone()));
                current = Some(name);
            }
        }
        lines.push(Line::Repo(index));
    }
    lines
}

#[cfg(test)]
mod tests {
    use keel_git::{Head, Operation, Status};

    use super::*;

    fn row(path: &str, main: Option<&str>, root: &str) -> Row {
        Row::new(RepoEntry {
            path: path.into(),
            main: main.map(Into::into),
            root: Some(root.into()),
        })
    }

    #[test]
    fn keeps_worktrees_below_their_repository_and_groups_by_folder() {
        let rows = [
            row("/w/zeta", None, "/w"),
            row("/w/aaa-tree", Some("/w/zeta"), "/w"),
            row("/w/beta", None, "/w"),
            row("/o/gamma", None, "/o"),
        ];
        let repos = |lines: Vec<Line>| -> Vec<usize> {
            lines
                .iter()
                .filter_map(|line| match line {
                    Line::Repo(index) => Some(*index),
                    Line::Group(_) => None,
                })
                .collect()
        };
        assert_eq!(
            repos(lines(&rows, "", Column::Name, false, false, false)),
            [2, 3, 0, 1]
        );
        assert_eq!(
            repos(lines(&rows, "", Column::Name, true, false, false)),
            [0, 1, 3, 2]
        );
        assert_eq!(
            repos(lines(&rows, "GAM", Column::Name, false, false, false)),
            [3]
        );
        let grouped = lines(&rows, "", Column::Name, false, true, false);
        assert_eq!(grouped[0], Line::Group("/o".into()));
        assert_eq!(grouped[2], Line::Group("/w".into()));
        assert_eq!(repos(grouped), [3, 2, 0, 1]);
    }

    #[test]
    fn attention_keeps_what_has_something_to_finish_or_push() {
        let snapshot = |conflicted, ahead, operation| Snapshot {
            status: Status {
                head: Head::Branch("main".into()),
                upstream: None,
                ahead_behind: Some((ahead, 3)),
                changed: 1,
                untracked: 1,
                conflicted,
                blocking: 1,
                changed_submodules: Vec::new(),
            },
            operation,
            last_fetch: None,
            submodules_missing: 0,
            submodules_changed: 0,
        };
        assert!(!needs_attention(&snapshot(0, 0, None)));
        assert!(needs_attention(&snapshot(1, 0, None)));
        assert!(needs_attention(&snapshot(0, 2, None)));
        assert!(needs_attention(&snapshot(0, 0, Some(Operation::Merge))));
        // A row that was not read yet is not listed either.
        let rows = [row("/w/zeta", None, "/w")];
        assert!(lines(&rows, "", Column::Name, false, false, true).is_empty());
    }
}
