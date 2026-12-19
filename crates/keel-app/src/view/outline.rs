//! A rendered Markdown document with a sidebar of its headings.

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::text::editor_host::{BlockNode, parse_markdown};
use gpui_kit::component::h_flex;
use gpui_kit::component::sidebar::{
    Sidebar, SidebarCollapsible, SidebarMenu, SidebarMenuItem, SidebarToggleButton,
};
use gpui_kit::component::text::{TextView, TextViewState};
use gpui_kit::*;
use rust_i18n::t;

use super::viewer::document;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    level: u8,
    title: SharedString,
    /// The block of the rendered document it is in.
    // shortcut: a heading in a quote or list jumps to the top of that block;
    // use `reveal_range` with its span if long ones make that miss.
    block: usize,
}

/// The headings of `text`, found by the parser that renders it.
// shortcut: parses a second time and on the UI thread, once per text; move it
// to the background if opening a huge document stutters.
pub fn headings(text: &str) -> Rc<[Heading]> {
    fn collect(node: &BlockNode, block: usize, found: &mut Vec<Heading>) {
        match node {
            BlockNode::Heading {
                level, children, ..
            } => {
                let title: String = children.children().iter().map(|part| part.text()).collect();
                if !title.trim().is_empty() {
                    found.push(Heading {
                        level: *level,
                        title: title.into(),
                        block,
                    });
                }
            }
            BlockNode::Root { children, .. }
            | BlockNode::Blockquote { children, .. }
            | BlockNode::List { children, .. }
            | BlockNode::ListItem { children, .. } => {
                for child in children {
                    collect(child, block, found);
                }
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    // What cannot be parsed has no headings; the view says why.
    for (block, node) in parse_markdown(text, Default::default())
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        collect(node, block, &mut found);
    }
    found.into()
}

/// The headings as a sidebar; a click scrolls `state` to one. Nothing if there
/// are none.
pub fn sidebar(
    id: &'static str,
    headings: &[Heading],
    state: &Entity<TextViewState>,
) -> Option<Sidebar<SidebarMenu>> {
    if headings.is_empty() {
        return None;
    }
    let items = headings.iter().enumerate().map(|(index, heading)| {
        let (state, block) = (state.clone(), heading.block);
        SidebarMenuItem::new(heading.title.clone())
            .id(("heading", index))
            .cursor_pointer()
            .pl(px(8. + 12. * f32::from(heading.level.saturating_sub(1))))
            .on_click(move |_, _, cx| {
                state.update(cx, |state, cx| {
                    state.list_state().scroll_to(ListOffset {
                        item_ix: block,
                        offset_in_item: px(0.),
                    });
                    cx.notify();
                });
            })
    });
    Some(
        Sidebar::new(id)
            .collapsible(SidebarCollapsible::Offcanvas)
            .w(px(220.))
            .child(SidebarMenu::new().children(items)),
    )
}

/// How long the pointer has to rest on the button for the overlay.
const PEEK_DELAY: Duration = Duration::from_millis(300);

/// Whether the folded outline is shown over the document, as the app's hidden
/// sidebar is: from resting on its button until the pointer passes its side.
#[derive(Default)]
pub struct Peek {
    open: bool,
    /// Dropped, and so called off, when the pointer leaves in time.
    pending: Option<Task<()>>,
}

impl Peek {
    fn hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.pending = (hovered && !self.open).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(PEEK_DELAY).await;
                // Gone with its view: nothing to show.
                let _ = this.update(cx, |this, cx| {
                    this.open = true;
                    cx.notify();
                });
            })
        });
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.pending = None;
        if std::mem::take(&mut self.open) {
            cx.notify();
        }
    }
}

/// The button that folds the sidebar away and back; while it is folded,
/// resting on it opens `peek`.
pub fn fold_button(
    folded: bool,
    peek: &Entity<Peek>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (hovered_peek, clicked_peek) = (peek.clone(), peek.clone());
    div()
        .id("outline-toggle")
        .on_hover(move |hovered, _, cx| {
            hovered_peek.update(cx, |peek, cx| peek.hover(*hovered && folded, cx));
        })
        .child(
            SidebarToggleButton::new()
                .collapsed(folded)
                .accessibility_label(t!("toggle_outline").to_string())
                .on_click(move |event, window, cx| {
                    clicked_peek.update(cx, |peek, cx| peek.close(cx));
                    on_click(event, window, cx);
                }),
        )
        .into_any_element()
}

/// The folded sidebar over the left edge of its document, while `peek` is open.
/// The document has to be `relative`.
pub fn overlay(
    headings: &[Heading],
    state: &Entity<TextViewState>,
    peek: &Entity<Peek>,
    cx: &App,
) -> Option<impl IntoElement> {
    if !peek.read(cx).open {
        return None;
    }
    let outline = sidebar("markdown-outline-peek", headings, state)?;
    let peek = peek.clone();
    // Sees every move, also those the pointer makes past the overlay.
    let watch = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            window.on_mouse_event(move |event: &MouseMoveEvent, _, _, cx| {
                let margin = px(8.);
                let x = event.position.x;
                if x < bounds.left() - margin || x > bounds.right() + margin {
                    peek.update(cx, |peek, cx| peek.close(cx));
                }
            });
        },
    );
    Some(
        div()
            .id("outline-overlay")
            .test_support()
            .absolute()
            .top_0()
            .left_0()
            .bottom_0()
            .w(px(220.))
            .occlude()
            .rounded_xl()
            .shadow_lg()
            .child(outline.w_full().border_1().rounded_xl())
            .child(watch.absolute().size_full()),
    )
}

/// One document with its outline, keeping its parse and scroll position under
/// `id`.
#[derive(IntoElement)]
pub struct Outlined {
    id: SharedString,
    text: SharedString,
    folded: bool,
    peek: Entity<Peek>,
}

impl Outlined {
    pub fn new(
        id: impl Into<SharedString>,
        text: SharedString,
        folded: bool,
        peek: Entity<Peek>,
    ) -> Self {
        Self {
            id: id.into(),
            text,
            folded,
            peek,
        }
    }
}

struct Parsed {
    text: SharedString,
    state: Entity<TextViewState>,
    headings: Rc<[Heading]>,
}

impl RenderOnce for Outlined {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let text = self.text.clone();
        let parsed = window.use_keyed_state(self.id, cx, |_, cx| Parsed {
            state: cx.new(|cx| TextViewState::markdown(&text, cx)),
            headings: headings(&text),
            text,
        });
        if parsed.read(cx).text != self.text {
            parsed.update(cx, |parsed, cx| {
                parsed
                    .state
                    .update(cx, |state, cx| state.set_text(&self.text, cx));
                parsed.headings = headings(&self.text);
                parsed.text = self.text;
            });
        }
        let parsed = parsed.read(cx);
        h_flex()
            .relative()
            .size_full()
            .gap_2()
            .children(
                sidebar("markdown-outline", &parsed.headings, &parsed.state)
                    .map(|sidebar| sidebar.collapsed(self.folded)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(document(TextView::new(&parsed.state)).size_full()),
            )
            // Last, so that it lies over the document.
            .children(overlay(&parsed.headings, &parsed.state, &self.peek, cx))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::button::Button;
    use gpui_kit::component::h_flex;
    use gpui_kit::component::text::{TextView, TextViewState};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Context, ElementId, Entity, IntoElement, ParentElement as _, Render,
        Styled as _, TestAppContext, Window, WindowOptions,
    };

    use super::{Heading, Peek, document, fold_button, headings, overlay, sidebar};

    struct Document(
        std::rc::Rc<[Heading]>,
        Entity<TextViewState>,
        bool,
        Entity<Peek>,
    );

    impl Render for Document {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            h_flex()
                .relative()
                .size_full()
                .child(fold_button(
                    self.2,
                    &self.3,
                    cx.listener(|this, _, _, cx| {
                        this.2 = !this.2;
                        cx.notify();
                    }),
                ))
                .children(
                    sidebar("markdown-outline", &self.0, &self.1)
                        .map(|sidebar| sidebar.collapsed(self.2)),
                )
                .child(document(TextView::new(&self.1)).size_full())
                .child(Button::new("elsewhere").label("x"))
                .children(overlay(&self.0, &self.1, &self.3, cx))
        }
    }

    #[gpui_kit::test]
    async fn a_click_scrolls_to_the_heading(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let text = format!("# Top\n\n{}## End\n\n{0}", "line\n\n".repeat(100));
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let filled = slot.clone();
        let (window, _) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, move |_, cx| {
                    let parsed = cx.new(|cx| TextViewState::markdown(&text, cx));
                    *filled.borrow_mut() = Some(parsed.clone());
                    let peek = cx.new(|_| Peek::default());
                    cx.new(|_| Document(headings(&text), parsed, false, peek))
                })
            })
            .await
            .unwrap();
        let state = slot.borrow().clone().unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            // The menu names its rows after the item and the position.
            let second =
                ElementId::NamedChild(std::sync::Arc::new(("heading", 1usize).into()), "0".into());
            window.click(second, cx);
            window.render_frame(cx);
        })
        .unwrap();
        let top = cx.update(|cx| state.read(cx).list_state().logical_scroll_top().item_ix);
        assert_eq!(top, 101);
        // Folded away, the document gets the room.
        let width = |cx: &mut TestAppContext| {
            cx.update(|cx| state.read(cx).list_state().viewport_bounds().size.width)
        };
        let beside = width(cx);
        cx.update_window(window, |_, window, cx| {
            window.click("collapse", cx);
            window.render_frame(cx);
        })
        .unwrap();
        // The sidebar slides out over a moment.
        // The sidebar slides out over a moment, on the test's clock.
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(400));
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
        assert!(width(cx) > beside + gpui_kit::px(200.));
        // Passing over the button is not enough; resting on it shows the
        // outline over the document, until the pointer passes its side.
        let shown = |cx: &mut TestAppContext, after| {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(after));
            cx.run_until_parked();
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("outline-overlay").is_some()
            })
            .unwrap()
        };
        let hover = |cx: &mut TestAppContext, id: &'static str| {
            cx.update_window(window, |_, window, cx| window.hover(id, cx))
                .unwrap();
        };
        // The click left the pointer on the button: take it away first.
        hover(cx, "elsewhere");
        hover(cx, "collapse");
        assert!(!shown(cx, 100));
        hover(cx, "elsewhere");
        assert!(!shown(cx, 400));
        hover(cx, "collapse");
        assert!(shown(cx, 400));
        assert_eq!(width(cx), beside + gpui_kit::px(220.));
        hover(cx, "elsewhere");
        assert!(!shown(cx, 0));
    }

    #[test]
    fn lists_headings_outside_code_with_their_blocks() {
        let text = "Setext\n===\n\n```sh\n# not one\n```\n\n~~~\n## nor this\n~~~\n\n    # nor indented\n\n## **bold** `code`\n\n> ###### quoted\n\n####### seven\n";
        let found: Vec<_> = headings(text)
            .iter()
            .map(|heading| (heading.level, heading.title.to_string(), heading.block))
            .collect();
        assert_eq!(
            found,
            [
                (1, "Setext".into(), 0),
                (2, "bold code".into(), 4),
                (6, "quoted".into(), 5),
            ]
        );
    }
}
