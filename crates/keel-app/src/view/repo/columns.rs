//! The text of the three columns of the merge editor, and where its conflicts
//! are in each, in lines.

use std::ops::Range;

use keel_git::{Choice, Part};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Current,
    Result,
    Incoming,
}

struct Block {
    start: [usize; 3],
    len: [usize; 3],
    current: String,
    incoming: String,
    resolved: bool,
}

pub struct Columns {
    text: [String; 3],
    blocks: Vec<Block>,
}

fn count(text: &str) -> usize {
    text.matches('\n').count()
}

#[allow(
    clippy::indexing_slicing,
    reason = "`Column` is 0..3, block numbers are below `blocks()`, lines come from the texts they cut"
)]
impl Columns {
    /// `None` if a part is not UTF-8.
    pub fn new(parts: &[Part]) -> Option<Self> {
        let read = |bytes: &[u8]| Some(std::str::from_utf8(bytes).ok()?.replace("\r\n", "\n"));
        let mut text: [String; 3] = Default::default();
        let mut blocks = Vec::new();
        for part in parts {
            match part {
                Part::Text(bytes) => {
                    let bytes = read(bytes)?;
                    text.iter_mut().for_each(|column| column.push_str(&bytes));
                }
                Part::Conflict {
                    current,
                    base,
                    incoming,
                    ..
                } => {
                    let sides = [read(current)?, read(base)?, read(incoming)?];
                    blocks.push(Block {
                        start: std::array::from_fn(|i| count(&text[i])),
                        len: std::array::from_fn(|i| count(&sides[i])),
                        current: sides[0].clone(),
                        incoming: sides[2].clone(),
                        resolved: false,
                    });
                    for (column, side) in text.iter_mut().zip(&sides) {
                        column.push_str(side);
                    }
                }
            }
        }
        Some(Self { text, blocks })
    }

    pub fn text(&self, column: Column) -> &str {
        &self.text[column as usize]
    }

    pub fn blocks(&self) -> usize {
        self.blocks.len()
    }

    pub fn is_resolved(&self, block: usize) -> bool {
        self.blocks[block].resolved
    }

    pub fn resolved(&self) -> bool {
        self.blocks.iter().all(|block| block.resolved)
    }

    /// Whether anything was accepted or typed in a conflict.
    pub fn touched(&self) -> bool {
        self.blocks.iter().any(|block| block.resolved)
    }

    pub fn lines(&self, block: usize, column: Column) -> Range<usize> {
        let block = &self.blocks[block];
        let start = block.start[column as usize];
        start..start + block.len[column as usize]
    }

    /// The conflict a line of the result lies in.
    pub fn block_at(&self, line: usize) -> Option<usize> {
        (0..self.blocks.len()).find(|&block| {
            let lines = self.lines(block, Column::Result);
            line >= lines.start && line < lines.end.max(lines.start + 1)
        })
    }

    /// Takes over the result as typed: the changed lines move what follows,
    /// and a conflict they touch counts as resolved.
    pub fn edited(&mut self, new: &str) {
        let at = Column::Result as usize;
        if self.text[at] == new {
            return;
        }
        let before: Vec<&str> = self.text[at].split('\n').collect();
        let after: Vec<&str> = new.split('\n').collect();
        let most = before.len().min(after.len());
        let same = (0..most).take_while(|&i| before[i] == after[i]).count();
        let tail = (0..most - same)
            .take_while(|&i| before[before.len() - 1 - i] == after[after.len() - 1 - i])
            .count();
        let (end, new_end) = (before.len() - tail, after.len() - tail);
        let shift = |line: usize| line + new_end - end;
        // Lines typed between two adjacent conflicts belong to the first.
        let mut claimed = false;
        for block in &mut self.blocks {
            let (start, stop) = (block.start[at], block.start[at] + block.len[at]);
            let inserted = same == end && start <= same && same <= stop && !claimed;
            if inserted || (same < stop && end > start) {
                claimed = true;
                let first = start.min(same);
                block.start[at] = first;
                block.len[at] = shift(stop.max(end)) - first;
                block.resolved = true;
            } else if start >= end {
                block.start[at] = shift(start);
            }
        }
        self.text[at] = new.to_owned();
    }

    /// Puts a side, or both, in place of a conflict in the result.
    pub fn accept(&mut self, index: usize, choice: Choice) {
        let at = Column::Result as usize;
        let Some(block) = self.blocks.get(index) else {
            return;
        };
        let content = match choice {
            Choice::Current => block.current.clone(),
            Choice::Incoming => block.incoming.clone(),
            Choice::Both => format!("{}{}", block.current, block.incoming),
        };
        let (start, old) = (block.start[at], block.len[at]);
        let new = count(&content);
        let mut lines: Vec<&str> = self.text[at].split('\n').collect();
        lines.splice(start..start + old, content.split_terminator('\n'));
        self.text[at] = lines.join("\n");
        for later in &mut self.blocks[index + 1..] {
            later.start[at] = later.start[at] + new - old;
        }
        let block = &mut self.blocks[index];
        block.len[at] = new;
        block.resolved = true;
    }

    /// The rows a conflict takes in every column: one for its buttons and
    /// those of its longest side.
    fn height(block: &Block) -> usize {
        1 + block.len.into_iter().max().unwrap_or_default()
    }

    /// The screen row of the buttons of a conflict, counted from the top.
    pub fn button_row(&self, index: usize, column: Column) -> usize {
        let before: usize = self.blocks[..index]
            .iter()
            .map(|block| Self::height(block) - block.len[column as usize])
            .sum();
        self.blocks[index].start[column as usize] + before
    }

    /// Blank rows: the line, the rows, and whether they stand above it. One
    /// above each conflict for its buttons, and what keeps the columns level.
    pub fn padding(&self, column: Column) -> Vec<(usize, usize, bool)> {
        let at = column as usize;
        let mut padding: Vec<(usize, usize, bool)> = Vec::new();
        for block in &self.blocks {
            let (start, own) = (block.start[at], block.len[at]);
            let short = Self::height(block) - 1 - own;
            // Without lines of its own, the padding stands with the buttons.
            let above = if own == 0 { 1 + short } else { 1 };
            match padding
                .iter_mut()
                .find(|(line, _, up)| *line == start && *up)
            {
                Some((_, rows, _)) => *rows += above,
                None => padding.push((start, above, true)),
            }
            if own > 0 && short > 0 {
                padding.push((start + own - 1, short, false));
            }
        }
        padding
    }
}

#[cfg(test)]
mod tests {
    use keel_git::{Choice, parse_conflicts};

    use super::{Column, Columns};

    /// Two conflicts; the second has two incoming lines.
    fn columns() -> Columns {
        let text = b"a\n<<<<<<< x\nmine\n||||||| o\nbase\n=======\ntheirs\n>>>>>>> y\nb\n\
<<<<<<< x\nm\n||||||| o\n=======\nt1\nt2\n>>>>>>> y\nc\n";
        Columns::new(&parse_conflicts(text).unwrap()).unwrap()
    }

    #[test]
    fn starts_with_the_base_in_the_result() {
        let c = columns();
        assert_eq!(c.text(Column::Current), "a\nmine\nb\nm\nc\n");
        assert_eq!(c.text(Column::Result), "a\nbase\nb\nc\n");
        assert_eq!(c.text(Column::Incoming), "a\ntheirs\nb\nt1\nt2\nc\n");
        assert!(!c.resolved() && !c.touched());
    }

    #[test]
    fn accepting_replaces_the_conflict_again_and_again() {
        let mut c = columns();
        c.accept(0, Choice::Both);
        assert_eq!(c.text(Column::Result), "a\nmine\ntheirs\nb\nc\n");
        c.accept(1, Choice::Incoming);
        c.accept(0, Choice::Current);
        assert_eq!(c.text(Column::Result), "a\nmine\nb\nt1\nt2\nc\n");
        assert_eq!(c.lines(1, Column::Result), 3..5);
        assert!(c.resolved());
    }

    #[test]
    fn typing_in_a_conflict_resolves_it_and_elsewhere_moves_it() {
        let mut c = columns();
        c.edited("new\na\nbase\nb\nc\n");
        assert_eq!(c.lines(0, Column::Result), 2..3);
        assert_eq!(c.lines(1, Column::Result), 4..4);
        assert!(!c.touched());
        c.edited("new\na\nbased\nmore\nb\nc\n");
        assert_eq!(c.lines(0, Column::Result), 2..4);
        assert!(c.touched() && !c.resolved());
        // Into the conflict that is empty.
        c.edited("new\na\nbased\nmore\nb\ntyped\nc\n");
        assert_eq!(c.lines(1, Column::Result), 5..6);
        assert!(c.resolved());
        assert_eq!(c.block_at(5), Some(1));
        assert_eq!(c.block_at(1), None);
    }

    #[test]
    fn keeps_a_row_above_each_conflict_and_pads_the_shorter_columns() {
        let c = columns();
        // Both conflicts start with one row for their buttons.
        assert_eq!(
            c.padding(Column::Current),
            [(1, 1, true), (3, 1, true), (3, 1, false)]
        );
        // Empty in the result: the padding joins the row above.
        assert_eq!(c.padding(Column::Result), [(1, 1, true), (3, 3, true)]);
        assert_eq!(c.padding(Column::Incoming), [(1, 1, true), (3, 1, true)]);
        // The button rows stand level.
        for column in [Column::Current, Column::Result, Column::Incoming] {
            assert_eq!(c.button_row(0, column), 1);
            assert_eq!(c.button_row(1, column), 4);
        }
    }
}
