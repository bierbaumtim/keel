//! A schema as a tree to open and close.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::text::TextView;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::RepoView;
use super::render::indent;
use crate::view::style::{RowHover as _, Tone, tone};
use crate::view::viewer::document;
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
            line.hoverable_tooltip(move |window, cx| documentation(&doc, window, cx))
        })
}

/// The hover text of a row: stays while the pointer is on it, so that its links
/// can be followed and its text copied.
fn documentation(doc: &str, window: &mut Window, cx: &mut App) -> AnyView {
    // Tags named in the text would be read as HTML and vanish.
    // Its lines stay lines.
    let text = SharedString::from(doc.replace('<', "&lt;").replace('\n', "  \n"));
    Tooltip::element(move |_, _| {
        div()
            .id("xsd-doc")
            .debug_selector(|| "xsd-doc".into())
            // A click here must not fold the row underneath.
            .occlude()
            .w(px(420.))
            .child(v_flex().max_h(px(320.)).overflow_y_scrollbar().child(
                // Room for the scrollbar beside the text.
                div().pr_3().child(
                    document(TextView::markdown("xsd-doc-text", text.clone())).scrollable(false),
                ),
            ))
    })
    .build(window, cx)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui_kit::component::Root;
    use gpui_kit::{
        AppContext as _, Context, IntoElement, Modifiers, MouseButton, ParentElement as _, Render,
        StatefulInteractiveElement as _, Styled as _, TestAppContext, VisualTestContext, Window,
        div, point, px,
    };

    use super::{Kind, Mark, Row, schema_row};

    struct Tree(usize);

    impl Render for Tree {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let row = Row {
                id: "a".into(),
                depth: 0,
                open: Some(false),
                kind: Kind::Element,
                name: "a".into(),
                detail: String::new(),
                occurs: String::new(),
                doc: "See https://example.com".into(),
                mark: Mark::Same,
                dirty: false,
            };
            div()
                .size_full()
                .child(schema_row(0, &row, cx).on_click(cx.listener(|this, _, _, _| this.0 += 1)))
        }
    }

    #[gpui_kit::test]
    fn the_documentation_stays_under_the_pointer(cx: &mut TestAppContext) {
        cx.update(gpui_kit::component::init);
        let mut tree = None;
        let window = cx.add_window(|window, cx| {
            let view = cx.new(|_| Tree(0));
            tree = Some(view.clone());
            Root::new(view, window, cx)
        });
        let cx = &mut VisualTestContext::from_window(*window, cx);
        let wait = |cx: &mut VisualTestContext| {
            cx.executor().advance_clock(Duration::from_secs(2));
            cx.run_until_parked();
        };

        cx.simulate_mouse_move(point(px(200.), px(13.)), None, Modifiers::default());
        wait(cx);
        let shown = cx.debug_bounds("xsd-doc").expect("no documentation");

        cx.simulate_mouse_move(shown.center(), None, Modifiers::default());
        wait(cx);
        assert!(
            cx.debug_bounds("xsd-doc").is_some(),
            "gone under the pointer"
        );
        cx.simulate_click(shown.center(), Modifiers::default());
        assert_eq!(cx.read(|cx| tree.as_ref().unwrap().read(cx).0), 0);

        // Inside the first line of the text, at its start and on the address.
        let start = point(shown.left() + px(1.), shown.top() + px(8.));
        let address = start + point(px(80.), px(0.));
        cx.simulate_click(address, Modifiers::default());
        assert_eq!(cx.opened_url().as_deref(), Some("https://example.com"));

        let end = start + point(px(400.), px(0.));
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        cx.simulate_keystrokes("secondary-c");
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(
            copied.as_deref().map(str::trim),
            Some("See https://example.com")
        );

        cx.simulate_mouse_move(point(px(5.), px(700.)), None, Modifiers::default());
        wait(cx);
        assert!(cx.debug_bounds("xsd-doc").is_none(), "stayed after leaving");
    }
}
