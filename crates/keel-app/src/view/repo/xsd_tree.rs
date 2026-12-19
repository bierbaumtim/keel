//! A schema as a tree to open and close.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::RepoView;
use super::render::indent;
use crate::view::style::{RowHover as _, Tone, tone};
use crate::view::xsd::{Kind, Mark, Row, Schema, rows};

const ROW_HEIGHT: f32 = 26.;

/// The letter that says what a node is, and its colour.
fn badge(kind: Kind) -> (&'static str, Option<Tone>) {
    match kind {
        Kind::Element => ("E", Some(Tone::Info)),
        Kind::Attribute => ("@", Some(Tone::Warn)),
        Kind::ComplexType => ("C", Some(Tone::Good)),
        Kind::SimpleType => ("S", Some(Tone::Good)),
        Kind::Group | Kind::AttributeGroup => ("G", Some(Tone::Bad)),
        Kind::Compositor => ("⋮", None),
        Kind::Value => ("=", None),
        Kind::Section | Kind::Other => ("", None),
    }
}

impl RepoView {
    pub(super) fn schema_tree(&self, schema: &Schema, cx: &mut Context<Self>) -> AnyElement {
        let file = self.file.clone().unwrap_or_else(|| self.shown_file());
        // shortcut: the rows are made anew on every draw; keep them if a huge
        // schema scrolls badly.
        let rows = Rc::new(rows(schema, &|id| {
            self.toggled.contains(&(file.clone(), id.to_string()))
        }));
        uniform_list(
            SharedString::from(format!("xsd-{}", file.display())),
            rows.len(),
            cx.processor(move |_, range: Range<usize>, _, cx| {
                range
                    .filter_map(|position| Some((position, rows.get(position)?)))
                    .map(|(position, row)| {
                        let key = (file.clone(), row.id.clone());
                        schema_row(position, row, cx).when(row.open.is_some(), |line| {
                            line.cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.toggled.remove(&key) {
                                        this.toggled.insert(key.clone());
                                    }
                                    cx.notify();
                                }))
                        })
                    })
                    .collect()
            }),
        )
        .size_full()
        .into_any_element()
    }
}

fn schema_row(position: usize, row: &Row, cx: &App) -> Stateful<Div> {
    let muted = cx.theme().muted_foreground;
    let mono = cx.theme().mono_font_family.clone();
    let (letter, shade) = badge(row.kind);
    let shade = shade.map_or(muted, |shade| tone(shade, cx));
    let (sign, marked) = match row.mark {
        Mark::Same => ("", None),
        Mark::Added => ("+", Some(Tone::Good)),
        Mark::Removed => ("−", Some(Tone::Bad)),
        Mark::Changed => ("~", Some(Tone::Warn)),
    };
    let marked = marked.map(|mark| tone(mark, cx));
    let name = div()
        .flex_none()
        .child(row.name.clone())
        .map(|name| match row.kind {
            Kind::Section => name.font_weight(FontWeight::BOLD),
            Kind::Compositor => name.italic().text_color(muted),
            _ => name.font_weight(FontWeight::MEDIUM),
        })
        .when(row.mark == Mark::Removed, |name| name.line_through());
    let doc = row.doc.clone();
    h_flex()
        .id(("xsd-row", position))
        .w_full()
        .h(px(ROW_HEIGHT))
        .gap_2()
        .rounded_md()
        .row_hover(false, cx)
        .when_some(marked, |line, color| line.bg(color.opacity(0.14)))
        .child(
            div()
                .w(px(10.))
                .flex_none()
                .when_some(marked, |sign, color| sign.text_color(color))
                .child(sign),
        )
        .child(
            h_flex()
                .flex_none()
                .gap_1()
                .pl(indent(row.depth))
                .child(
                    div()
                        .w(px(14.))
                        .text_color(muted)
                        .children(row.open.map(|open| if open { "▾" } else { "▸" })),
                )
                .children((!letter.is_empty()).then(|| {
                    h_flex()
                        .size(px(16.))
                        .justify_center()
                        .rounded_sm()
                        .text_xs()
                        .bg(shade.opacity(0.2))
                        .text_color(shade)
                        .child(letter)
                })),
        )
        .child(name)
        .when(!row.detail.is_empty(), |line| {
            line.child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .font_family(mono)
                    .text_sm()
                    .text_color(tone(Tone::Info, cx))
                    .child(row.detail.clone()),
            )
        })
        .when(!row.occurs.is_empty(), |line| {
            line.child(
                div()
                    .flex_none()
                    .px_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .text_color(muted)
                    .child(row.occurs.clone()),
            )
        })
        .children((row.dirty && row.open != Some(true)).then(|| {
            div()
                .flex_none()
                .text_color(tone(Tone::Warn, cx))
                .child("●")
        }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_sm()
                .text_color(muted)
                .child(doc.replace('\n', " ")),
        )
        .when(!doc.is_empty(), |line| {
            line.tooltip(move |window, cx| Tooltip::new(doc.clone()).build(window, cx))
        })
}
