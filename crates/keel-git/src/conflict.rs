//! Conflict markers in a file, taken apart and put together byte for byte.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Text(Vec<u8>),
    Conflict {
        /// The upper side: what HEAD has.
        current: Vec<u8>,
        /// The common ancestor; empty unless the markers carry it.
        base: Vec<u8>,
        incoming: Vec<u8>,
        /// The whole block with its markers, to leave it as it is.
        raw: Vec<u8>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Current,
    Incoming,
    Both,
}

/// Whether a line, with or without its ending, is a marker of `sign`.
pub fn is_marker(line: &[u8], sign: u8) -> bool {
    line.get(..7)
        .is_some_and(|start| start.iter().all(|&byte| byte == sign))
        && line.get(7).is_none_or(|&next| b" \r\n".contains(&next))
}

/// Whether a line opens or closes a conflict, parsed or not.
pub fn has_conflict_markers(content: &[u8]) -> bool {
    content
        .split(|&byte| byte == b'\n')
        .any(|line| is_marker(line, b'<') || is_marker(line, b'>'))
}

/// `None` if there is no conflict in the file, or a block is not closed.
pub fn parse_conflicts(content: &[u8]) -> Option<Vec<Part>> {
    #[derive(PartialEq)]
    enum In {
        Text,
        Current,
        Base,
        Incoming,
    }
    let mut parts = Vec::new();
    let (mut text, mut current, mut incoming, mut raw) = (vec![], vec![], vec![], vec![]);
    let mut base = vec![];
    let mut state = In::Text;
    for line in content.split_inclusive(|&byte| byte == b'\n') {
        if state == In::Text {
            if is_marker(line, b'<') {
                if !text.is_empty() {
                    parts.push(Part::Text(std::mem::take(&mut text)));
                }
                raw.extend_from_slice(line);
                state = In::Current;
            } else {
                text.extend_from_slice(line);
            }
            continue;
        }
        raw.extend_from_slice(line);
        match state {
            // The common ancestor, shown with `merge.conflictStyle=diff3`.
            In::Current if is_marker(line, b'|') => state = In::Base,
            In::Current | In::Base if is_marker(line, b'=') => state = In::Incoming,
            In::Current => current.extend_from_slice(line),
            // A second separator, such as a Markdown underline: which one
            // divides the sides cannot be told.
            In::Incoming if is_marker(line, b'=') => return None,
            In::Incoming if is_marker(line, b'>') => {
                parts.push(Part::Conflict {
                    current: std::mem::take(&mut current),
                    base: std::mem::take(&mut base),
                    incoming: std::mem::take(&mut incoming),
                    raw: std::mem::take(&mut raw),
                });
                state = In::Text;
            }
            In::Incoming => incoming.extend_from_slice(line),
            In::Base => base.extend_from_slice(line),
            In::Text => {}
        }
    }
    if !text.is_empty() {
        parts.push(Part::Text(text));
    }
    let found = parts
        .iter()
        .any(|part| matches!(part, Part::Conflict { .. }));
    (state == In::Text && found).then_some(parts)
}

/// The file with the chosen sides; blocks without a choice stay as they are.
/// `choices` is indexed by conflict, in order.
pub fn resolve(parts: &[Part], choices: &[Option<Choice>]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut conflict = 0;
    for part in parts {
        match part {
            Part::Text(text) => out.extend_from_slice(text),
            Part::Conflict {
                current,
                incoming,
                raw,
                ..
            } => {
                match choices.get(conflict).copied().flatten() {
                    Some(Choice::Current) => out.extend_from_slice(current),
                    Some(Choice::Incoming) => out.extend_from_slice(incoming),
                    Some(Choice::Both) => {
                        out.extend_from_slice(current);
                        out.extend_from_slice(incoming);
                    }
                    None => out.extend_from_slice(raw),
                }
                conflict += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_sides_and_leaves_the_rest_untouched() {
        let file = b"a\r\n<<<<<<< HEAD\r\nmine\r\n||||||| base\r\nold\r\n=======\r\ntheirs\r\n>>>>>>> x\r\nz\n<<<<<<< HEAD\n=======\nnew\n>>>>>>> x";
        let parts = parse_conflicts(file).unwrap();
        assert_eq!(resolve(&parts, &[]), file);
        assert_eq!(
            resolve(&parts, &[Some(Choice::Current), Some(Choice::Incoming)]),
            b"a\r\nmine\r\nz\nnew\n"
        );
        assert_eq!(
            resolve(&parts, &[Some(Choice::Both), Some(Choice::Current)]),
            b"a\r\nmine\r\ntheirs\r\nz\n"
        );
        assert_eq!(parse_conflicts(b"plain\n"), None);
        assert_eq!(parse_conflicts(b"<<<<<<< HEAD\nx\n"), None);
        let underline = b"<<<<<<< HEAD\nTitle\n=======\nmine\n=======\ntheirs\n>>>>>>> x\n";
        assert_eq!(parse_conflicts(underline), None);
        assert!(has_conflict_markers(underline));
        assert!(!has_conflict_markers(b"Title\n=======\n"));
    }
}

#[cfg(test)]
mod fuzz {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn unresolved_parts_give_the_file_back(file in proptest::collection::vec(proptest::sample::select(vec!["<<<<<<< a\n", "||||||| b\n", "=======\n", ">>>>>>> c\n", "x", "\r\n", "\n"]), 0..40).prop_map(|p: Vec<&str>| p.concat().into_bytes())) {
            if let Some(parts) = parse_conflicts(&file) {
                prop_assert_eq!(resolve(&parts, &[]), file);
            }
        }
    }
}
