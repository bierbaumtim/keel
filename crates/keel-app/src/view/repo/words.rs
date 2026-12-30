//! Completion in the editor from the words the file already holds. The
//! component knows languages but has no completion of its own.

use std::collections::BTreeSet;

use gpui_kit::component::input::CompletionProvider;
use gpui_kit::component::{Rope, RopeExt as _};
use gpui_kit::*;
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit,
    Range, TextEdit,
};

/// Words offered at once.
const MOST: usize = 50;

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Where the word being typed starts, and the other words that begin like it.
fn complete(text: &str, offset: usize) -> (usize, Vec<&str>) {
    let before = text.get(..offset).unwrap_or_default();
    let start = before.trim_end_matches(is_word).len();
    let typed = before.get(start..).unwrap_or_default();
    if typed.is_empty() {
        return (start, Vec::new());
    }
    let words: BTreeSet<&str> = text
        .split(|c| !is_word(c))
        .filter(|word| *word != typed && word.starts_with(typed))
        .collect();
    (start, words.into_iter().take(MOST).collect())
}

pub(super) struct Words;

impl CompletionProvider for Words {
    fn completions(
        &self,
        rope: &Rope,
        offset: usize,
        _: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let rope = rope.clone();
        cx.background_spawn(async move {
            let text = rope.to_string();
            let (start, words) = complete(&text, offset);
            let range = Range {
                start: rope.offset_to_position(start),
                end: rope.offset_to_position(offset),
            };
            let items = words.into_iter().map(|word| CompletionItem {
                label: word.to_owned(),
                kind: Some(CompletionItemKind::TEXT),
                text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                    range,
                    new_text: word.to_owned(),
                })),
                ..Default::default()
            });
            Ok(CompletionResponse::Array(items.collect()))
        })
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        new_text.chars().next_back().is_some_and(is_word)
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui's `test` would shadow the standard one.
    use super::complete;

    #[test]
    fn offers_the_other_words_that_begin_like_the_typed_one() {
        let text = "count counter_2 cost\nco";
        let (start, words) = complete(text, text.len());
        assert_eq!((start, words), (21, vec!["cost", "count", "counter_2"]));
        assert_eq!(complete("für fü", "für fü".len()).1, ["für"]);
        assert!(complete("abc ", 4).1.is_empty());
    }
}
