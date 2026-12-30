//! Where the dots and lines of the commit graph go.

use keel_git::Commit;

/// A line through half a row, between two columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Segment {
    pub from: usize,
    pub to: usize,
    /// Upper half (towards the dot) or lower half (away from it).
    pub top: bool,
    /// The column whose color it takes.
    pub color: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub column: usize,
    pub lines: Vec<Segment>,
}

/// `commits` must list children before parents (`--topo-order`).
pub fn layout(commits: &[Commit]) -> Vec<Row> {
    // The commit each column is waiting for.
    let mut lanes: Vec<Option<&str>> = Vec::new();
    let free = |lanes: &mut Vec<Option<&str>>| {
        lanes.iter().position(Option::is_none).unwrap_or_else(|| {
            lanes.push(None);
            lanes.len() - 1
        })
    };
    commits
        .iter()
        .map(|commit| {
            let oid = commit.oid.as_str();
            let column = lanes
                .iter()
                .position(|lane| *lane == Some(oid))
                .unwrap_or_else(|| free(&mut lanes));
            let mut lines = Vec::new();
            for (index, lane) in lanes.iter_mut().enumerate() {
                let Some(awaited) = *lane else { continue };
                let ends = awaited == oid;
                let to = if ends { column } else { index };
                let mut segment = |from, to, top| {
                    lines.push(Segment {
                        from,
                        to,
                        top,
                        color: index,
                    });
                };
                segment(index, to, true);
                if ends {
                    *lane = None;
                } else {
                    segment(index, index, false);
                }
            }
            for (number, parent) in commit.parents.iter().enumerate() {
                let to = match lanes.iter().position(|lane| *lane == Some(parent.as_str())) {
                    Some(waiting) => waiting,
                    None => {
                        let lane = if number == 0 {
                            column
                        } else {
                            free(&mut lanes)
                        };
                        if lane == lanes.len() {
                            lanes.push(None);
                        }
                        if let Some(slot) = lanes.get_mut(lane) {
                            *slot = Some(parent.as_str());
                        }
                        lane
                    }
                };
                lines.push(Segment {
                    from: column,
                    to,
                    top: false,
                    color: to,
                });
            }
            Row { column, lines }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(oid: &str, parents: &[&str]) -> Commit {
        Commit {
            oid: oid.into(),
            parents: parents.iter().map(|p| (*p).to_owned()).collect(),
            author: String::new(),
            email: String::new(),
            time: 0,
            subject: String::new(),
        }
    }

    #[test]
    fn a_merge_opens_a_column_that_joins_again() {
        // m merges a (main) and b (side); both come from r.
        let rows = layout(&[
            commit("m", &["a", "b"]),
            commit("a", &["r"]),
            commit("b", &["r"]),
            commit("r", &[]),
        ]);
        let columns: Vec<usize> = rows.iter().map(|row| row.column).collect();
        assert_eq!(columns, [0, 0, 1, 0]);
        let line = |from, to, top, color| Segment {
            from,
            to,
            top,
            color,
        };
        assert_eq!(rows[0].lines, [line(0, 0, false, 0), line(0, 1, false, 1)]);
        // b's parent is already awaited on the left, so its line joins there.
        assert!(rows[2].lines.contains(&line(1, 0, false, 0)));
        assert_eq!(rows[3].lines, [line(0, 0, true, 0)]);
    }
}
