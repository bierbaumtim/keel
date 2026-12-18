//! Console output as plain text and its colors. Only the SGR codes for the 16
//! colors and bold count; every other escape sequence is dropped.

use std::ops::Range;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Style {
    /// 0–7, and 8–15 for the bright ones.
    pub color: Option<u8>,
    pub bold: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    /// Where the text is not in the default style.
    pub spans: Vec<(Range<usize>, Style)>,
}

#[derive(Default)]
struct State {
    color: Option<u8>,
    back: Option<u8>,
    bold: bool,
}

impl State {
    fn style(&self) -> Style {
        // Black or white on a colored ground, as in .NET's `fail:` and `crit:`,
        // keeps the color that says something.
        let color = match (self.color, self.back) {
            (Some(0 | 7 | 15), Some(back)) if back != 0 => Some(back),
            (color, _) => color,
        };
        Style {
            color,
            bold: self.bold,
        }
    }

    fn apply(&mut self, parameters: &str) {
        let mut codes = parameters
            .split(';')
            .map(|code| code.parse::<u16>().unwrap_or(0));
        while let Some(code) = codes.next() {
            match code {
                0 => *self = Self::default(),
                1 => self.bold = true,
                22 => self.bold = false,
                30..=37 => self.color = Some((code - 30) as u8),
                90..=97 => self.color = Some((code - 90 + 8) as u8),
                39 => self.color = None,
                40..=47 => self.back = Some((code - 40) as u8),
                49 => self.back = None,
                // 256 colors and true color: skipped with their arguments.
                38 | 48 => {
                    let arguments = match codes.next() {
                        Some(5) => 1,
                        Some(2) => 3,
                        _ => 0,
                    };
                    codes.by_ref().take(arguments).for_each(drop);
                    if code == 38 {
                        self.color = None;
                    }
                }
                _ => {}
            }
        }
    }
}

pub fn parse(raw: &str) -> Line {
    let mut line = Line::default();
    let mut state = State::default();
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                Some('[') => {
                    let mut parameters = String::new();
                    for c in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&c) {
                            if c == 'm' {
                                state.apply(&parameters);
                            }
                            break;
                        }
                        parameters.push(c);
                    }
                }
                // A title or link: up to the bell or `ESC \`.
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' || c == '\u{1b}' && chars.next().is_some() {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\t' => push(&mut line, "    ", state.style()),
            c if c.is_control() => {}
            c => push(&mut line, c.encode_utf8(&mut [0; 4]), state.style()),
        }
    }
    line
}

fn push(line: &mut Line, text: &str, style: Style) {
    let start = line.text.len();
    line.text.push_str(text);
    if style == Style::default() {
        return;
    }
    match line.spans.last_mut() {
        Some((range, last)) if range.end == start && *last == style => range.end = line.text.len(),
        _ => line.spans.push((start..line.text.len(), style)),
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui's `test` would shadow the standard one.
    use super::{Line, Style, parse};

    #[test]
    fn keeps_colors_and_drops_other_sequences() {
        let style = |color, bold| Style { color, bold };
        let line = parse("\u{1b}[40m\u{1b}[32minfo\u{1b}[39m\u{1b}[49m: \u{1b}[1;93mé\u{1b}[0m!");
        assert_eq!(line.text, "info: é!");
        assert_eq!(
            line.spans,
            [(0..4, style(Some(2), false)), (6..8, style(Some(11), true))]
        );
        // Black on red is shown red.
        let fail = parse("\u{1b}[41m\u{1b}[30mfail\u{1b}[0m");
        assert_eq!(fail.spans, [(0..4, style(Some(1), false))]);
        let crit = parse("\u{1b}[41m\u{1b}[1m\u{1b}[37mcrit\u{1b}[0m");
        assert_eq!(crit.spans, [(0..4, style(Some(1), true))]);
        assert_eq!(
            parse("\u{1b}[2K\u{1b}]0;title\u{7}a\u{1b}[38;5;200mb\u{1b}[38;2;1;2;3mc\r\td"),
            Line {
                text: "abc    d".into(),
                spans: Vec::new()
            }
        );
    }
}
