//! A changed file rendered, its two versions side by side.

use std::cell::Cell;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::text::{RangeHighlight, TextView, TextViewState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use rust_i18n::t;
use similar::{ChangeTag, TextDiff};

use super::RepoView;
use crate::view::outline::{self, Heading, Outlined, headings};
use crate::view::peek::Peek;
use crate::view::style::{Tone, tone};
use crate::view::viewer::{Rendered, document};

/// Both versions, parsed once per diff, and how far each was last scrolled.
pub(super) struct Preview {
    sides: [Option<(Entity<TextViewState>, Subscription)>; 2],
    seen: Rc<Cell<[f32; 2]>>,
    /// The side the outline lists and scrolls, the new one if there is one,
    /// and its headings; the other side follows by synced scrolling.
    outline: (usize, Rc<[Heading]>),
}

impl Preview {
    pub(super) fn new(rendered: &[Option<SharedString>; 2], cx: &mut Context<RepoView>) -> Self {
        // The rendered texts are compared, not the files: of a schema or an
        // API they are not the same.
        let [removed, added] = changed_lines(rendered);
        let [old, new] = rendered;
        let outline = match new {
            Some(new) => (1, headings(new)),
            None => (0, headings(old.as_deref().unwrap_or_default())),
        };
        let side = |text: &Option<SharedString>,
                    lines: Vec<u32>,
                    kind: Tone,
                    cx: &mut Context<RepoView>| {
            let text = text.as_ref()?;
            let state = cx.new(|cx| TextViewState::markdown(text, cx));
            let color = tone(kind, cx).opacity(0.25);
            // The text is parsed in the background: mark it when it is there.
            let mut marked = None;
            let mut mark = move |state: Entity<TextViewState>, cx: &mut Context<RepoView>| {
                let text = state.read(cx).rendered_text();
                if marked.as_ref() == Some(&text) {
                    return;
                }
                let highlights: Vec<_> = line_ranges(text.source(), &lines)
                    .into_iter()
                    .filter_map(|range| text.range_for_source(range))
                    .map(|range| RangeHighlight::new(range, color))
                    .collect();
                marked = Some(text);
                state.update(cx, |state, cx| {
                    // Ranges of this very text cannot be out of it.
                    let _ = state.set_range_highlights(highlights, cx);
                });
            };
            mark(state.clone(), cx);
            let marking = cx.observe(&state, move |_, state, cx| mark(state, cx));
            Some((state, marking))
        };
        Self {
            sides: [
                side(old, removed, Tone::Bad, cx),
                side(new, added, Tone::Good, cx),
            ],
            seen: Default::default(),
            outline,
        }
    }

    /// Whether the new side can mark the first line that has `part`.
    #[cfg(test)]
    pub(super) fn marks(&self, cx: &App, part: &str) -> bool {
        self.sides[1].as_ref().is_some_and(|(state, _)| {
            let text = state.read(cx).rendered_text();
            let number = (1..)
                .zip(text.source().lines())
                .find_map(|(number, line)| line.contains(part).then_some(number));
            number
                .and_then(|number| line_ranges(text.source(), &[number]).pop())
                .is_some_and(|line| text.range_for_source(line).is_some())
        })
    }

    /// The scroll positions of the two sides, if there are two.
    pub(super) fn lists(&self, cx: &App) -> Option<[ListState; 2]> {
        match &self.sides {
            [Some((old, _)), Some((new, _))] => {
                Some([old, new].map(|state| state.read(cx).list_state().clone()))
            }
            _ => None,
        }
    }

    fn side_by_side(&self, sync: bool, folded: bool, peek: &Entity<Peek>, cx: &App) -> AnyElement {
        let column = |title: String, state: &Entity<TextViewState>| {
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .gap_1()
                .child(title)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(document(TextView::new(state)).size_full()),
                )
        };
        let [old, new] = &self.sides;
        let lists = self.lists(cx).filter(|_| sync);
        let seen = self.seen.clone();
        let (side, headings) = &self.outline;
        let shown = self.sides.get(*side).and_then(Option::as_ref);
        let sidebar = shown
            .and_then(|(state, _)| outline::sidebar("markdown-outline", headings, state))
            .map(|sidebar| sidebar.collapsed(folded));
        let overlay = shown.and_then(|(state, _)| outline::overlay(headings, state, peek, cx));
        h_flex()
            .relative()
            .size_full()
            .gap_2()
            .children(sidebar)
            .children(
                old.as_ref()
                    .map(|(state, _)| column(t!("old").into(), state)),
            )
            .children(
                new.as_ref()
                    .map(|(state, _)| column(t!("new").into(), state)),
            )
            // Drawn after both sides, so it sees where they are scrolled to.
            .children(lists.map(|lists| {
                canvas(
                    move |_, window, _| {
                        let at = || {
                            lists
                                .each_ref()
                                .map(|list| -f32::from(list.scroll_px_offset_for_scrollbar().y))
                        };
                        let max = lists
                            .each_ref()
                            .map(|list| f32::from(list.max_offset_for_scrollbar().y));
                        if let Some((side, to)) = follow(at(), max, seen.get())
                            && let Some(list) = lists.get(side)
                        {
                            list.set_offset_from_scrollbar(point(px(0.), px(-to)));
                            window.request_animation_frame();
                        }
                        seen.set(at());
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_0()
            }))
            // Last, so that it lies over both sides.
            .children(overlay)
            .into_any_element()
    }
}

/// Which side has to move, and where to, after the other one was scrolled.
// shortcut: keeps both at the same fraction of their height, so a long
// insertion shifts them apart; align by changed lines if that gets in the way.
#[allow(clippy::indexing_slicing, reason = "both sides are 0 or 1")]
fn follow(at: [f32; 2], max: [f32; 2], seen: [f32; 2]) -> Option<(usize, f32)> {
    let leader = (0..2).find(|&side| (at[side] - seen[side]).abs() > 0.5)?;
    let other = 1 - leader;
    if max[leader] <= 0. {
        return None;
    }
    let to = (at[leader] / max[leader]).clamp(0., 1.) * max[other];
    ((to - at[other]).abs() > 0.5).then_some((other, to))
}

/// The numbers, counted from 1, of the lines only the old and only the new
/// text have.
#[allow(clippy::indexing_slicing, reason = "the side is 0 or 1")]
fn changed_lines([old, new]: &[Option<SharedString>; 2]) -> [Vec<u32>; 2] {
    let [old, new] = [old, new].map(|side| side.as_deref().unwrap_or(""));
    let mut lines: [Vec<u32>; 2] = Default::default();
    // Runs while the diff is put on screen: better rough than late.
    let diff = TextDiff::configure()
        .timeout(Duration::from_millis(200))
        .diff_lines(old, new);
    for change in diff.iter_all_changes() {
        let (side, index) = match change.tag() {
            ChangeTag::Delete => (0, change.old_index()),
            ChangeTag::Insert => (1, change.new_index()),
            ChangeTag::Equal => continue,
        };
        lines[side].extend(index.map(|index| index as u32 + 1));
    }
    lines
}

/// Where the lines with these numbers, counted from 1, are in `source`.
fn line_ranges(source: &str, numbers: &[u32]) -> Vec<Range<usize>> {
    let mut start = 0;
    let mut ranges = Vec::new();
    for (number, line) in (1..).zip(source.split_inclusive('\n')) {
        let text = line.trim_end_matches(['\r', '\n']);
        if !text.is_empty() && numbers.binary_search(&number).is_ok() {
            ranges.push(start..start + text.len());
        }
        start += line.len();
    }
    ranges
}

impl RepoView {
    /// The file whose diff is on screen.
    pub(super) fn shown_file(&self) -> PathBuf {
        let selected = self.shown.selected.as_ref().map(|(path, _)| path.clone());
        selected
            .or_else(|| self.history.shown_path())
            .unwrap_or_default()
    }

    /// The rendered file of a diff: the new version, or both side by side.
    pub(super) fn rendered(&self, rendered: &Rendered, cx: &mut Context<Self>) -> AnyElement {
        let sides = match rendered {
            Rendered::Markdown(sides) => sides,
            Rendered::Schema(schema) => return self.schema_tree(schema, cx),
        };
        if self.shown.split
            && let Some(preview) = self
                .shown
                .text
                .as_ref()
                .and_then(|text| text.preview.as_ref())
        {
            return preview.side_by_side(
                self.rendering.sync_scroll,
                self.rendering.outline_folded,
                &self.rendering.outline_peek,
                cx,
            );
        }
        let [old, new] = sides;
        let Some(text) = new.as_ref().or(old.as_ref()) else {
            return self.note(t!("diff_too_large").into(), cx);
        };
        let path = self.shown_file();
        Outlined::new(
            format!("diff-md-{}", path.display()),
            text.clone(),
            self.rendering.outline_folded,
            self.rendering.outline_peek.clone(),
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{changed_lines, follow, line_ranges};

    #[test]
    fn finds_changed_lines_and_follows_the_scrolled_side() {
        assert_eq!(line_ranges("a\n\nbc\r\nd", &[2, 3, 4]), [3..5, 7..8]);
        let sides = [Some("a\nb\n".into()), Some("a\nc\nd\n".into())];
        assert_eq!(changed_lines(&sides), [vec![2], vec![2, 3]]);
        // The new side was scrolled halfway.
        assert_eq!(follow([0., 50.], [200., 100.], [0., 0.]), Some((0, 100.)));
        assert_eq!(follow([100., 50.], [200., 100.], [100., 50.]), None);
    }
}
