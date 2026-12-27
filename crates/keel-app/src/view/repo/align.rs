//! The text side of the editor: what can be edited without damage, and how two
//! versions line up beside each other.

use std::ops::Range;
use std::time::Duration;

use similar::{Algorithm, DiffOp, TextDiff};

/// Larger files are not opened for editing.
pub const MAX_EDIT: usize = 2 * 1024 * 1024;

/// A file as the editor holds it, and what it takes to write it back unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    /// Lines separated by `\n` only.
    pub text: String,
    crlf: bool,
    bom: bool,
}

const BOM: &str = "\u{feff}";

impl Document {
    /// `None` if saving could not give the same bytes back: not UTF-8, binary,
    /// too large, or line endings of more than one kind.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_EDIT || bytes.contains(&0) {
            return None;
        }
        let all = std::str::from_utf8(bytes).ok()?;
        let (bom, all) = match all.strip_prefix(BOM) {
            Some(rest) => (true, rest),
            None => (false, all),
        };
        let returns = all.matches('\r').count();
        let pairs = all.matches("\r\n").count();
        let crlf = returns > 0;
        if crlf && (returns != pairs || pairs != all.matches('\n').count()) {
            return None;
        }
        Some(Self {
            text: all.replace("\r\n", "\n"),
            crlf,
            bom,
        })
    }

    pub fn bom(&self) -> bool {
        self.bom
    }

    pub fn encode(&self, text: &str) -> Vec<u8> {
        let mut out = String::new();
        if self.bom {
            out.push_str(BOM);
        }
        if self.crlf {
            // Pasted text may bring its own returns.
            out.push_str(&text.replace("\r\n", "\n").replace('\n', "\r\n"));
        } else {
            out.push_str(text);
        }
        out.into_bytes()
    }
}

/// Blank rows beside a line, so that the other side's longer block fits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gap {
    pub line: usize,
    pub rows: usize,
    pub above: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Side {
    /// Lines that differ from the other side, zero-based.
    pub changed: Vec<usize>,
    pub gaps: Vec<Gap>,
}

/// Lines up `old` and `new`, line by line as an editor shows them.
pub fn align(old: &str, new: &str) -> (Side, Side) {
    let diff = TextDiff::configure()
        .algorithm(Algorithm::Patience)
        .timeout(Duration::from_millis(200))
        .diff_lines(old, new);
    let (mut left, mut right) = (Side::default(), Side::default());
    // An editor shows one line more than there are line breaks.
    let count = |text: &str| text.split('\n').count();
    let (old_lines, new_lines) = (count(old), count(new));
    let pad = |side: &mut Side, range: Range<usize>, other: usize, lines: usize| {
        let rows = other.saturating_sub(range.len());
        if rows == 0 {
            return;
        }
        let gap = if !range.is_empty() {
            (range.end - 1, false)
        } else if range.start < lines {
            (range.start, true)
        } else {
            (lines - 1, false)
        };
        side.gaps.push(Gap {
            line: gap.0,
            rows,
            above: gap.1,
        });
    };
    for op in diff.ops() {
        if matches!(op, DiffOp::Equal { .. }) {
            continue;
        }
        let (before, after) = (op.old_range(), op.new_range());
        left.changed.extend(before.clone());
        right.changed.extend(after.clone());
        pad(&mut left, before.clone(), after.len(), old_lines);
        pad(&mut right, after, before.len(), new_lines);
    }
    (left, right)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_back_what_it_read() {
        for bytes in [
            &b"a\nb\n"[..],
            b"a\r\nb",
            b"\xef\xbb\xbfa\r\n",
            b"",
            b"\t x  \n\n",
        ] {
            let document = Document::decode(bytes).unwrap();
            assert!(!document.text.contains('\r'));
            assert_eq!(document.encode(&document.text), bytes);
        }
        assert_eq!(Document::decode(b"a\r\nb\n"), None);
        assert_eq!(Document::decode(b"a\rb"), None);
        assert_eq!(Document::decode(b"\xff"), None);
        assert_eq!(Document::decode(b"a\0"), None);
    }

    #[test]
    fn pads_the_shorter_block() {
        let gap = |line, rows, above| Gap { line, rows, above };
        let (old, new) = align("a\nb\nc\n", "a\nB\nB2\nc\n");
        assert_eq!((old.changed, new.changed), (vec![1], vec![1, 2]));
        assert_eq!((old.gaps, new.gaps), (vec![gap(1, 1, false)], vec![]));
        // Only inserted: the gap stands above the line that follows.
        let (old, new) = align("a\nc\n", "a\nb\nc\n");
        assert_eq!(old.gaps, [gap(1, 1, true)]);
        assert_eq!(new.gaps, []);
        let (old, new) = align("a\nb\n", "b\n");
        assert_eq!((old.changed, new.gaps), (vec![0], vec![gap(0, 1, true)]));
        assert_eq!(align("same", "same"), Default::default());
    }
}
