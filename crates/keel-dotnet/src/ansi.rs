//! Console output as plain text: colors and every other escape sequence are dropped.

pub fn plain(raw: &str) -> String {
    let mut text = String::new();
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&c) {
                            break;
                        }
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
            '\t' => text.push_str("    "),
            c if c.is_control() => {}
            c => text.push(c),
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::plain;

    #[test]
    fn keeps_the_text_only() {
        assert_eq!(
            plain("\u{1b}[40m\u{1b}[32minfo\u{1b}[39m\u{1b}[49m: \u{1b}[1;93mé\u{1b}[0m!"),
            "info: é!"
        );
        assert_eq!(
            plain("\u{1b}[2K\u{1b}]0;title\u{7}a\u{1b}[38;5;200mb\r\td"),
            "ab    d"
        );
    }
}
