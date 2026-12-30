//! Building a smaller patch from the diff of one file, to stage, unstage or
//! discard single hunks or lines. Works on bytes: content may not be UTF-8.

/// A changed line, by its line number on the side it exists on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Line {
    Removed(u32),
    Added(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    /// Changed lines in the order of the patch.
    pub lines: Vec<Line>,
}

struct Body<'a> {
    old_start: u32,
    new_start: u32,
    /// Each line with its leading marker, and whether `\ No newline` follows it.
    lines: Vec<(&'a [u8], bool)>,
}

fn split(patch: &[u8]) -> (Vec<&[u8]>, Vec<Body<'_>>) {
    let mut header = Vec::new();
    let mut hunks: Vec<Body> = Vec::new();
    let mut lines: Vec<&[u8]> = patch.split(|&byte| byte == b'\n').collect();
    if lines.last() == Some(&&b""[..]) {
        lines.pop();
    }
    for line in lines {
        if let Some((old_start, new_start)) = starts(line) {
            hunks.push(Body {
                old_start,
                new_start,
                lines: Vec::new(),
            });
        } else if let Some(hunk) = hunks.last_mut() {
            if line.first() == Some(&b'\\') {
                if let Some(previous) = hunk.lines.last_mut() {
                    previous.1 = true;
                }
            } else {
                hunk.lines.push((line, false));
            }
        } else {
            header.push(line);
        }
    }
    (header, hunks)
}

/// `@@ -12,3 +14,5 @@` gives (12, 14).
fn starts(line: &[u8]) -> Option<(u32, u32)> {
    let text = std::str::from_utf8(line.get(..line.len().min(64))?).map_or_else(
        |e| std::str::from_utf8(line.get(..e.valid_up_to())?).ok(),
        Some,
    )?;
    let mut parts = text.strip_prefix("@@ -")?.split(' ');
    let number = |part: &str| part.split(',').next()?.parse().ok();
    Some((
        number(parts.next()?)?,
        number(parts.next()?.strip_prefix('+')?)?,
    ))
}

/// The changed lines of each hunk.
pub fn hunks(patch: &[u8]) -> Vec<Hunk> {
    split(patch)
        .1
        .iter()
        .map(|body| {
            let (mut old, mut new) = (body.old_start, body.new_start);
            let mut lines = Vec::new();
            for (line, _) in &body.lines {
                match line.first() {
                    Some(b'-') => {
                        lines.push(Line::Removed(old));
                        old += 1;
                    }
                    Some(b'+') => {
                        lines.push(Line::Added(new));
                        new += 1;
                    }
                    _ => {
                        old += 1;
                        new += 1;
                    }
                }
            }
            Hunk { lines }
        })
        .collect()
}

/// The changed lines a selection from one line to another covers. A line stands
/// for its number on the old (`Removed`) or new (`Added`) side, changed or not.
/// Ends on the same side cover that side only; otherwise everything between them
/// in patch order.
pub fn lines_between(patch: &[u8], from: Line, to: Line) -> Vec<Line> {
    let all = hunks(patch).into_iter().flat_map(|hunk| hunk.lines);
    match (from, to) {
        (Line::Removed(a), Line::Removed(b)) => all
            .filter(|line| matches!(line, Line::Removed(n) if (a.min(b)..=a.max(b)).contains(n)))
            .collect(),
        (Line::Added(a), Line::Added(b)) => all
            .filter(|line| matches!(line, Line::Added(n) if (a.min(b)..=a.max(b)).contains(n)))
            .collect(),
        _ => {
            // Every line of the patch body: its change, and the numbers it has.
            let mut body = Vec::new();
            for hunk in split(patch).1 {
                let (mut old, mut new) = (hunk.old_start, hunk.new_start);
                for (line, _) in hunk.lines {
                    let marker = line.first().copied();
                    let before = (marker != Some(b'+')).then_some(old);
                    let after = (marker != Some(b'-')).then_some(new);
                    let change = match marker {
                        Some(b'-') => Some(Line::Removed(old)),
                        Some(b'+') => Some(Line::Added(new)),
                        _ => None,
                    };
                    old += u32::from(before.is_some());
                    new += u32::from(after.is_some());
                    body.push((change, before, after));
                }
            }
            let find = |end: Line| {
                body.iter().position(|&(_, before, after)| match end {
                    Line::Removed(n) => before == Some(n),
                    Line::Added(n) => after == Some(n),
                })
            };
            let (Some(a), Some(b)) = (find(from), find(to)) else {
                return Vec::new();
            };
            body.get(a.min(b)..=a.max(b))
                .unwrap_or_default()
                .iter()
                .filter_map(|line| line.0)
                .collect()
        }
    }
}

/// The patch reduced to the selected changes. `reverse` is for a patch that will
/// be applied backwards (unstage, discard). `None` if nothing is selected.
/// To be applied with `git apply --recount`.
pub fn select(patch: &[u8], reverse: bool, selected: impl Fn(Line) -> bool) -> Option<Vec<u8>> {
    let (header, bodies) = split(patch);
    let mut out = Vec::new();
    let mut push = |line: &[u8], no_newline: bool| {
        out.extend_from_slice(line);
        out.push(b'\n');
        if no_newline {
            out.extend_from_slice(b"\\ No newline at end of file\n");
        }
    };
    // Applied backwards, a rename in the header would be undone with any line.
    let moved = |line: &[u8]| line.starts_with(b"rename ") || line.starts_with(b"copy ");
    let new_path = header
        .iter()
        .find_map(|line| line.strip_prefix(b"+++ "))
        .filter(|_| reverse && header.iter().any(|line| moved(line)));
    match new_path {
        Some(new) => {
            // `b/path`, or `"b/path"` with quotes.
            let mut old = new.to_vec();
            if let Some(side) = old.iter_mut().find(|byte| **byte == b'b') {
                *side = b'a';
            }
            let trimmed = |path: &[u8]| path.strip_suffix(b"\t").unwrap_or(path).to_vec();
            push(
                &[b"diff --git ", &*trimmed(&old), b" ", &*trimmed(new)].concat(),
                false,
            );
            for &line in &header {
                if moved(line) || line.starts_with(b"similarity ") || line.starts_with(b"diff ") {
                    continue;
                }
                if line.starts_with(b"--- ") {
                    push(&[b"--- ", &*old].concat(), false);
                } else {
                    push(line, false);
                }
            }
        }
        None => {
            for line in header {
                push(line, false);
            }
        }
    }
    let mut any = false;
    // Lines the earlier hunks added or removed, to place the later ones.
    let mut shift: i64 = 0;
    for body in bodies {
        let (mut old, mut new) = (body.old_start, body.new_start);
        let mut kept: Vec<(Vec<u8>, bool)> = Vec::new();
        let (mut old_count, mut new_count, mut changed) = (0i64, 0i64, false);
        for (line, no_newline) in &body.lines {
            let (marker, content) = line.split_first().unwrap_or((&b' ', &[]));
            let wanted = match marker {
                b'-' => {
                    old += 1;
                    selected(Line::Removed(old - 1))
                }
                b'+' => {
                    new += 1;
                    selected(Line::Added(new - 1))
                }
                _ => {
                    old += 1;
                    new += 1;
                    false
                }
            };
            // An unselected change is context where the target already has the
            // line, and absent where it does not.
            let marker = match marker {
                b'-' | b'+' if wanted => *marker,
                b'-' if !reverse => b' ',
                b'+' if reverse => b' ',
                b'-' | b'+' => continue,
                _ => b' ',
            };
            changed |= marker != b' ';
            old_count += i64::from(marker != b'+');
            new_count += i64::from(marker != b'-');
            let mut full = vec![marker];
            full.extend_from_slice(content);
            kept.push((full, *no_newline));
        }
        if !changed {
            continue;
        }
        keep_line_ends(&mut kept);
        any = true;
        // The side the patch is matched against keeps its position.
        let (old_start, new_start) = if reverse {
            (i64::from(body.new_start) - shift, i64::from(body.new_start))
        } else {
            (i64::from(body.old_start), i64::from(body.old_start) + shift)
        };
        shift += new_count - old_count;
        push(
            format!(
                "@@ -{},{old_count} +{},{new_count} @@",
                old_start.max(0),
                new_start.max(0)
            )
            .as_bytes(),
            false,
        );
        for (line, no_newline) in kept {
            push(&line, no_newline);
        }
    }
    any.then_some(out)
}

/// `\ No newline` may only stand at the end of a side. A selection can leave
/// more lines after such a line; it then has to get its line break.
#[allow(
    clippy::indexing_slicing,
    reason = "`index < len` in the loop, and every line starts with its marker"
)]
fn keep_line_ends(lines: &mut Vec<(Vec<u8>, bool)>) {
    let mut index = 0;
    while index < lines.len() {
        let (line, no_newline) = &lines[index];
        if *no_newline {
            let later = &lines[index + 1..];
            let old = later.iter().any(|(line, _)| line[0] != b'+');
            let new = later.iter().any(|(line, _)| line[0] != b'-');
            match line[0] {
                // Only one side goes on: the line differs between the two now.
                b' ' if old != new => {
                    let mut removed = line.clone();
                    removed[0] = b'-';
                    let mut added = line.clone();
                    added[0] = b'+';
                    lines.splice(index..=index, [(removed, !old), (added, !new)]);
                    index += 1;
                }
                b' ' => lines[index].1 = !old,
                b'-' => lines[index].1 = !old,
                _ => lines[index].1 = !new,
            }
        }
        index += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &[u8] = b"--- a/f\n+++ b/f\n@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n@@ -10,2 +10,3 @@ fn x\n j\n+new\n k\n";

    #[test]
    fn lists_changed_lines_per_hunk() {
        let hunks = hunks(PATCH);
        assert_eq!(hunks[0].lines, [Line::Removed(2), Line::Added(2)]);
        assert_eq!(hunks[1].lines, [Line::Added(11)]);
    }

    #[test]
    fn covers_only_what_was_selected() {
        use Line::{Added, Removed};
        // An earlier hunk must not be pulled into a selection further down.
        let patch = b"@@ -1,1 +1,2 @@\n+first\n a\n@@ -9,3 +10,3 @@\n x\n-old\n+new\n y\n";
        assert_eq!(
            lines_between(patch, Removed(10), Added(11)),
            [Removed(10), Added(11)]
        );
        assert_eq!(
            lines_between(patch, Added(11), Removed(10)),
            [Removed(10), Added(11)]
        );
        // From a context line down to a removed one.
        assert_eq!(lines_between(patch, Added(10), Removed(10)), [Removed(10)]);
        assert_eq!(
            lines_between(patch, Added(1), Added(11)),
            [Added(1), Added(11)]
        );
        assert_eq!(lines_between(patch, Removed(99), Added(1)), []);
    }

    #[test]
    fn gives_a_line_its_break_when_others_follow_it() {
        let patch =
            b"--- a/f\n+++ b/f\n@@ -1,2 +1,4 @@\n a\n-b\n\\ No newline at end of file\n+b\n+c\n+d\n";
        let staged = select(patch, false, |l| matches!(l, Line::Added(3 | 4))).unwrap();
        assert_eq!(
            staged,
            b"--- a/f\n+++ b/f\n@@ -1,2 +1,4 @@\n a\n-b\n\\ No newline at end of file\n+b\n+c\n+d\n"
        );
        // Only putting the removed line back, in front of what is there.
        let unstaged = select(patch, true, |l| l == Line::Removed(2)).unwrap();
        assert_eq!(
            unstaged,
            b"--- a/f\n+++ b/f\n@@ -1,5 +1,4 @@\n a\n-b\n b\n c\n d\n"
        );
    }

    #[test]
    fn keeps_only_the_selection() {
        let forward = select(PATCH, false, |l| l == Line::Added(2)).unwrap();
        assert_eq!(
            forward,
            b"--- a/f\n+++ b/f\n@@ -1,3 +1,4 @@\n a\n b\n+B\n c\n"
        );
        let backward = select(PATCH, true, |l| l == Line::Removed(2)).unwrap();
        assert_eq!(
            backward,
            b"--- a/f\n+++ b/f\n@@ -1,4 +1,3 @@\n a\n-b\n B\n c\n"
        );
        assert_eq!(select(PATCH, false, |_| false), None);
    }
}

#[cfg(test)]
mod fuzz {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn any_bytes_are_taken_without_panic(patch in proptest::collection::vec(proptest::sample::select(vec!["@@ -1,2 +1,2 @@", "@@ -", "+++ b/x", "--- a/x", "rename from x", "-", "+", " ", "\\", "\n", "9999999999", "é"]), 0..40).prop_map(|p: Vec<&str>| p.concat().into_bytes()), reverse: bool) {
            let lines: Vec<Line> = hunks(&patch).into_iter().flat_map(|h| h.lines).collect();
            select(&patch, reverse, |_| true);
            if let [first, .., last] = lines[..] {
                lines_between(&patch, first, last);
            }
        }
    }
}
