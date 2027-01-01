//! Buttons, and the bar of actions they are in.

use super::super::{lucide, wrapped};
use super::*;

/// A button of `icon_button`, which tells the plugin when it is clicked.
pub(super) fn bar_button(node: &Node, surface: &WeakEntity<Surface>) -> Btn {
    let (surface, id) = (surface.clone(), node.id.clone());
    let wants = node.wants("on_click");
    let click: Click = Rc::new(move |_, cx| {
        if wants {
            let _ = surface.update(cx, |_, cx| emit(cx, &id, "on_click", Value::Null));
        }
    });
    let mut button = Btn::new(node.id.clone(), click)
        .disabled(node.flag("disabled"))
        .selected(node.flag("selected"));
    if let Some(name) = node.text("icon") {
        button = button.icon(lucide(Some(name)));
    }
    if let Some(text) = node.text("text") {
        button = button.text(text);
    }
    if let Some(label) = node.text("label") {
        button = button.tip(label);
    }
    match node.text("variant") {
        Some("primary") => button.primary(),
        Some("ghost") | None if node.text("text").is_none() => button.ghost(),
        _ => button,
    }
}

impl Surface {
    pub(super) fn action_bar(
        &mut self,
        node: &Node,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = SharedString::from(node.id.clone());
        let surface = cx.weak_entity();
        let size = match node.text("size") {
            Some("small") => gpui_kit::component::Size::Small,
            Some("xsmall") => gpui_kit::component::Size::XSmall,
            _ => gpui_kit::component::Size::Medium,
        };
        let mut bar = ActionBar::new(id.clone()).size(size);
        for child in &node.children {
            match child.kind.as_str() {
                "icon_button" => bar = bar.button(bar_button(child, &surface)),
                "input" => {
                    bar = bar.search(SearchField {
                        state: self.line(child, window, cx),
                        icon: lucide(Some(child.text("prefix").unwrap_or("search"))),
                        label: child.text("placeholder").unwrap_or_default().to_owned(),
                    });
                }
                "checkbox" => {
                    let (node_id, surface) = (child.id.clone(), surface.clone());
                    let event = if child.wants("on_click") {
                        "on_click"
                    } else {
                        "on_change"
                    };
                    let change: Change = Rc::new(move |checked, _, cx| {
                        let _ = surface
                            .update(cx, |_, cx| emit(cx, &node_id, event, Value::from(checked)));
                    });
                    let label = child.text("label").unwrap_or_default();
                    let checked = child.props.get("checked").and_then(Value::as_bool);
                    let tick = Tick::new(child.id.clone(), label, checked == Some(true), change)
                        .disabled(child.flag("disabled"));
                    bar = bar.tick(tick);
                }
                "text" => {
                    let text = child.text("text").unwrap_or_default().to_owned();
                    bar = bar.custom(None, move |_, cx| {
                        div()
                            .whitespace_nowrap()
                            .text_color(cx.theme().muted_foreground)
                            .child(text.clone())
                            .into_any_element()
                    });
                }
                "select" => {
                    // The list is built as a page's is; the bar draws it
                    // in a width of its own.
                    let state = self.select_state(child, window, cx);
                    let options = strings(child, "options");
                    let (node_id, owner) = (child.id.clone(), surface.clone());
                    let pick: crate::view::bar::Pick = Rc::new(move |value, _, cx| {
                        let _ =
                            owner.update(cx, |_, cx| emit(cx, &node_id, "on_change", value.into()));
                    });
                    let title = child.text("label").unwrap_or_default().to_owned();
                    bar = bar.choice(
                        crate::view::bar::Choice {
                            title: if title.is_empty() {
                                child.id.clone()
                            } else {
                                title
                            },
                            options,
                            selected: state
                                .read(cx)
                                .selected_value()
                                .map(|value| value.to_string()),
                            pick,
                        },
                        move |_, _| {
                            gpui_kit::component::select::Select::new(&state).into_any_element()
                        },
                    );
                }
                "spacer" => bar = bar.spacer(),
                _ => {}
            }
        }
        wrapped(node, bar)
    }
}
