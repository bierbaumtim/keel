//! The tree a plugin describes, and the builders for it.

use std::collections::HashMap;
use std::rc::Rc;

use keel_plugin_protocol::{MenuEntry, Node};
use serde_json::{Value, json};

use crate::style::Styled;

type Handler<M> = Rc<dyn Fn(Value) -> Option<M>>;

/// What a rendered tree does with its events, by element id and event name.
pub(crate) type Handlers<M> = HashMap<(String, String), Handler<M>>;

/// One element with its children. `M` is the plugin's message type; it never
/// leaves the plugin.
pub struct Element<M> {
    node: Node,
    handlers: Vec<(&'static str, Handler<M>)>,
    children: Vec<Element<M>>,
}

pub trait IntoElement<M> {
    fn into_element(self) -> Element<M>;
}

/// What every element can do: take an id, style and children.
pub trait Widget<M>: IntoElement<M> + Sized {
    fn element_mut(&mut self) -> &mut Element<M>;

    /// Keeps an element apart from its siblings across updates; needed for
    /// anything with state, such as inputs and tables.
    fn id(mut self, id: impl Into<String>) -> Self {
        self.element_mut().node.id = id.into();
        self
    }

    fn child(mut self, child: impl IntoElement<M>) -> Self {
        self.element_mut().children.push(child.into_element());
        self
    }

    fn children<E: IntoElement<M>>(mut self, children: impl IntoIterator<Item = E>) -> Self {
        let children = children.into_iter().map(IntoElement::into_element);
        self.element_mut().children.extend(children);
        self
    }
}

impl<M> IntoElement<M> for Element<M> {
    fn into_element(self) -> Element<M> {
        self
    }
}

impl<M> Widget<M> for Element<M> {
    fn element_mut(&mut self) -> &mut Element<M> {
        self
    }
}

impl<M: 'static, W: Widget<M>> Styled<M> for W {
    fn style_map(&mut self) -> &mut serde_json::Map<String, Value> {
        &mut self.element_mut().node.style
    }

    fn hover_map(&mut self) -> &mut serde_json::Map<String, Value> {
        &mut self.element_mut().node.hover
    }

    fn active_map(&mut self) -> &mut serde_json::Map<String, Value> {
        &mut self.element_mut().node.active
    }
}

impl<M: 'static> Element<M> {
    pub(crate) fn new(kind: &str, id: impl Into<String>) -> Self {
        Self {
            node: Node {
                id: id.into(),
                kind: kind.into(),
                ..Node::default()
            },
            handlers: Vec::new(),
            children: Vec::new(),
        }
    }

    pub(crate) fn set(mut self, name: &str, value: impl Into<Value>) -> Self {
        self.node.props.insert(name.into(), value.into());
        self
    }

    pub(crate) fn on(
        mut self,
        event: &'static str,
        handler: impl Fn(Value) -> Option<M> + 'static,
    ) -> Self {
        self.node.events.push(event.into());
        self.handlers.push((event, Rc::new(handler)));
        self
    }

    /// For boxes and text; components have their own handlers.
    pub fn on_click(self, msg: M) -> Self
    where
        M: Clone,
    {
        self.on("on_click", move |_| Some(msg.clone()))
    }

    /// The pointer came over a box or text (`true`) or left it.
    pub fn on_hover(self, msg: impl Fn(bool) -> M + 'static) -> Self {
        self.on("on_hover", move |value| value.as_bool().map(&msg))
    }

    /// A context menu for a box or text; `msg` gets the id of the entry.
    pub fn menu(
        mut self,
        entries: impl IntoIterator<Item = MenuEntry>,
        msg: impl Fn(String) -> M + 'static,
    ) -> Self {
        self.node.menu = entries.into_iter().collect();
        self.on("on_menu", move |value| {
            value.as_str().map(|id| msg(id.into()))
        })
    }

    /// Lets a box or text be dragged; `key` is what [`Element::on_drop`] gets.
    pub fn draggable(mut self, key: impl Into<String>) -> Self {
        self.node.drag = Some(key.into());
        self
    }

    /// Something draggable of this plugin was dropped here.
    pub fn on_drop(self, msg: impl Fn(String) -> M + 'static) -> Self {
        self.on("on_drop", move |value| {
            value.as_str().map(|key| msg(key.into()))
        })
    }

    /// Files from outside Keel were dropped here.
    pub fn on_drop_files(self, msg: impl Fn(Vec<String>) -> M + 'static) -> Self {
        self.on("on_drop_files", move |value| strings(&value).map(&msg))
    }

    /// For a [`panel`](crate::panel): draws no panel of its own, only what is in
    /// it, so that panels do not nest on a page Keel shows inside a panel already.
    pub fn flat(self, flat: bool) -> Self {
        self.set("flat", flat)
    }

    /// A key was pressed while a box had the focus, which a click gives it.
    /// The keys are written as in `cmd-shift-d`.
    pub fn on_key(self, msg: impl Fn(String) -> M + 'static) -> Self {
        self.on("on_key", move |value| {
            value.as_str().map(|keys| msg(keys.into()))
        })
    }

    /// The tree to send; elements without an id get one from their place.
    pub(crate) fn render(mut self, path: &str, handlers: &mut Handlers<M>) -> Node {
        if self.node.id.is_empty() {
            self.node.id = path.into();
        }
        for (event, handler) in self.handlers {
            handlers.insert((self.node.id.clone(), event.into()), handler);
        }
        self.node.children = self
            .children
            .into_iter()
            .enumerate()
            .map(|(at, child)| child.render(&format!("{path}.{at}"), handlers))
            .collect();
        self.node
    }
}

fn strings(value: &Value) -> Option<Vec<String>> {
    let list = value.as_array()?.iter();
    Some(list.filter_map(|v| v.as_str().map(str::to_owned)).collect())
}

/// A builder that wraps an element.
macro_rules! widget {
    ($($name:ident)*) => {$(
        pub struct $name<M>(Element<M>);

        impl<M> IntoElement<M> for $name<M> {
            fn into_element(self) -> Element<M> {
                self.0
            }
        }

        impl<M> Widget<M> for $name<M> {
            fn element_mut(&mut self) -> &mut Element<M> {
                &mut self.0
            }
        }
    )*};
}

/// A box without a direction of its own.
pub fn div<M: 'static>() -> Element<M> {
    Element::new("div", "")
}

pub fn v_flex<M: 'static>() -> Element<M> {
    Element::new("v_flex", "")
}

pub fn h_flex<M: 'static>() -> Element<M> {
    Element::new("h_flex", "")
}

pub fn text<M: 'static>(text: impl Into<String>) -> Element<M> {
    Element::new("text", "").set("text", text.into())
}

pub fn spinner<M: 'static>() -> Element<M> {
    Element::new("spinner", "")
}

pub fn divider<M: 'static>() -> Element<M> {
    Element::new("divider", "")
}

/// Lines in the code font that scroll, following the end.
pub fn log<M: 'static>(
    id: impl Into<String>,
    lines: impl IntoIterator<Item = impl Into<String>>,
) -> Element<M> {
    let lines: Vec<Value> = lines.into_iter().map(|l| l.into().into()).collect();
    Element::new("log", id).set("lines", lines)
}

/// Like [`log`], with colors: each line is its text and the parts of it that
/// are not plain. A part is a byte range of the text, a color of the 16 of a
/// terminal (0 to 15) and whether it is bold. Ranges off a character are dropped.
pub fn colored_log<M: 'static>(
    id: impl Into<String>,
    lines: impl IntoIterator<Item = (String, Vec<(usize, usize, u8, bool)>)>,
) -> Element<M> {
    let (mut texts, mut spans) = (Vec::new(), Vec::new());
    for (line, parts) in lines {
        let parts: Vec<Value> = parts
            .into_iter()
            .filter(|&(from, to, _, _)| {
                from < to
                    && line.is_char_boundary(from)
                    && line.is_char_boundary(to.min(line.len()))
            })
            .map(|(from, to, color, bold)| json!([from, to, color, bold]))
            .collect();
        texts.push(Value::from(line));
        spans.push(Value::from(parts));
    }
    Element::new("log", id)
        .set("lines", texts)
        .set("spans", spans)
}

widget!(Input Select Table);

/// A text field. Keel holds what is typed and reports it.
pub fn input<M: 'static>(id: impl Into<String>) -> Input<M> {
    Input(Element::new("input", id))
}

impl<M: 'static> Input<M> {
    /// Replaces the text whenever it differs from what was typed.
    pub fn value(self, value: impl Into<String>) -> Self {
        Self(self.0.set("value", value.into()))
    }

    pub fn placeholder(self, text: impl Into<String>) -> Self {
        Self(self.0.set("placeholder", text.into()))
    }

    /// An icon of Lucide before the text, such as `search`.
    pub fn prefix(self, icon: impl Into<String>) -> Self {
        Self(self.0.set("prefix", icon.into()))
    }

    /// Hides what is typed, for passwords.
    pub fn masked(self) -> Self {
        Self(self.0.set("masked", true))
    }

    pub fn on_change(self, msg: impl Fn(String) -> M + 'static) -> Self {
        Self(self.0.on("on_change", move |value| {
            value.as_str().map(|text| msg(text.into()))
        }))
    }
}

/// A list to pick one entry from.
pub fn select<M: 'static>(id: impl Into<String>) -> Select<M> {
    Select(Element::new("select", id))
}

impl<M: 'static> Select<M> {
    pub fn options(self, options: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let options: Vec<Value> = options.into_iter().map(|o| o.into().into()).collect();
        Self(self.0.set("options", options))
    }

    pub fn selected(self, option: impl Into<String>) -> Self {
        Self(self.0.set("selected", option.into()))
    }

    /// The name in the menu of an action bar, where the list moves to when
    /// there is no room for it.
    pub fn label(self, label: impl Into<String>) -> Self {
        Self(self.0.set("label", label.into()))
    }

    pub fn on_change(self, msg: impl Fn(String) -> M + 'static) -> Self {
        Self(self.0.on("on_change", move |value| {
            value.as_str().map(|text| msg(text.into()))
        }))
    }
}

/// Rows under column headers. Give it a height, or a parent that has one.
pub fn table<M: 'static>(id: impl Into<String>) -> Table<M> {
    Table(Element::new("table", id))
}

impl<M: 'static> Table<M> {
    pub fn columns(self, columns: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let columns: Vec<Value> = columns.into_iter().map(|c| c.into().into()).collect();
        Self(self.0.set("columns", columns))
    }

    /// Each row is a key that names it and the text of its cells.
    pub fn rows<K: Into<String>, C: Into<String>>(
        self,
        rows: impl IntoIterator<Item = (K, Vec<C>)>,
    ) -> Self {
        let rows: Vec<Value> = rows
            .into_iter()
            .map(|(key, cells)| {
                let cells: Vec<String> = cells.into_iter().map(Into::into).collect();
                json!({"key": key.into(), "cells": cells})
            })
            .collect();
        Self(self.0.set("rows", rows))
    }

    /// Adds a box to tick before every row.
    pub fn selectable(self) -> Self {
        Self(self.0.set("selectable", true))
    }

    /// The ticked rows; without this Keel alone holds them.
    pub fn selected(self, keys: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let keys: Vec<Value> = keys.into_iter().map(|k| k.into().into()).collect();
        Self(self.0.set("selected", keys))
    }

    /// The keys of the ticked rows.
    pub fn on_select(self, msg: impl Fn(Vec<String>) -> M + 'static) -> Self {
        Self(self.0.on("on_select", move |value| {
            let keys = value.as_array()?;
            let keys = keys.iter().filter_map(|k| k.as_str().map(str::to_owned));
            Some(msg(keys.collect()))
        }))
    }

    /// A context menu for each row; `msg` gets the entry's id and the row's key.
    pub fn menu(
        mut self,
        entries: impl IntoIterator<Item = MenuEntry>,
        msg: impl Fn(String, String) -> M + 'static,
    ) -> Self {
        self.0.node.menu = entries.into_iter().collect();
        Self(self.0.on("on_menu", move |value| {
            let text = |name: &str| value.get(name)?.as_str().map(str::to_owned);
            Some(msg(text("id")?, text("row")?))
        }))
    }

    /// Lets rows be dragged; a drop gets the row's key.
    pub fn draggable(self) -> Self {
        Self(self.0.set("draggable", true))
    }

    /// A row was double clicked.
    pub fn on_open(self, msg: impl Fn(String) -> M + 'static) -> Self {
        Self(self.0.on("on_open", move |value| {
            value.as_str().map(|key| msg(key.into()))
        }))
    }
}

macro_rules! constructor {
    (id_text $function:ident $name:ident) => {
        pub fn $function<M: 'static>(id: impl Into<String>, text: impl Into<String>) -> $name<M> {
            $name(Element::new(stringify!($function), id).set("text", text.into()))
        }
    };
    (icon_name $function:ident $name:ident) => {
        /// An icon of Lucide by its name, such as `git-branch`.
        pub fn $function<M: 'static>(name: impl Into<String>) -> $name<M> {
            $name(Element::new(stringify!($function), "").set("text", name.into()))
        }
    };
    (id $function:ident $name:ident) => {
        pub fn $function<M: 'static>(id: impl Into<String>) -> $name<M> {
            $name(Element::new(stringify!($function), id))
        }
    };
    (text $function:ident $name:ident) => {
        pub fn $function<M: 'static>(text: impl Into<String>) -> $name<M> {
            $name(Element::new(stringify!($function), "").set("text", text.into()))
        }
    };
    (none $function:ident $name:ident) => {
        pub fn $function<M: 'static>() -> $name<M> {
            $name(Element::new(stringify!($function), ""))
        }
    };
}

/// The methods a trait of the component library adds.
macro_rules! traits {
    // `child` and `children` are on every element.
    (ParentElement $name:ident) => {};
    // Style methods are on every element.
    (Styled $name:ident) => {};
    (Disableable $name:ident) => {
        impl<M: 'static> $name<M> {
            pub fn disabled(self, disabled: bool) -> Self {
                Self(self.0.set("disabled", disabled))
            }
        }
    };
    (Selectable $name:ident) => {
        impl<M: 'static> $name<M> {
            pub fn selected(self, selected: bool) -> Self {
                Self(self.0.set("selected", selected))
            }
        }
    };
    (Sizable $name:ident) => {
        impl<M: 'static> $name<M> {
            pub fn xsmall(self) -> Self {
                Self(self.0.set("size", "xsmall"))
            }

            pub fn small(self) -> Self {
                Self(self.0.set("size", "small"))
            }

            pub fn large(self) -> Self {
                Self(self.0.set("size", "large"))
            }
        }
    };
    (ButtonVariants $name:ident) => {
        impl<M: 'static> $name<M> {
            pub fn primary(self) -> Self {
                Self(self.0.set("variant", "primary"))
            }

            pub fn secondary(self) -> Self {
                Self(self.0.set("variant", "secondary"))
            }

            pub fn danger(self) -> Self {
                Self(self.0.set("variant", "danger"))
            }

            pub fn warning(self) -> Self {
                Self(self.0.set("variant", "warning"))
            }

            pub fn success(self) -> Self {
                Self(self.0.set("variant", "success"))
            }

            pub fn info(self) -> Self {
                Self(self.0.set("variant", "info"))
            }

            pub fn ghost(self) -> Self {
                Self(self.0.set("variant", "ghost"))
            }

            pub fn link(self) -> Self {
                Self(self.0.set("variant", "link"))
            }
        }
    };
}

macro_rules! event {
    ($name:ident $method:ident click) => {
        impl<M: Clone + 'static> $name<M> {
            pub fn $method(self, msg: M) -> Self {
                Self(self.0.on(stringify!($method), move |_| Some(msg.clone())))
            }
        }
    };
    ($name:ident $method:ident unit) => {
        event!($name $method click);
    };
    ($name:ident $method:ident bool) => {
        impl<M: 'static> $name<M> {
            pub fn $method(self, msg: impl Fn(bool) -> M + 'static) -> Self {
                Self(self.0.on(stringify!($method), move |value| value.as_bool().map(&msg)))
            }
        }
    };
    ($name:ident $method:ident counts) => {
        impl<M: 'static> $name<M> {
            pub fn $method(self, msg: impl Fn(Vec<usize>) -> M + 'static) -> Self {
                Self(self.0.on(stringify!($method), move |value| {
                    let counts = value.as_array()?.iter();
                    let counts = counts.map(|n| n.as_u64().map(|n| n as usize));
                    Some(msg(counts.collect::<Option<_>>()?))
                }))
            }
        }
    };
    ($name:ident $method:ident count) => {
        impl<M: 'static> $name<M> {
            pub fn $method(self, msg: impl Fn(usize) -> M + 'static) -> Self {
                Self(self.0.on(stringify!($method), move |value| {
                    value.as_u64().map(|n| msg(n as usize))
                }))
            }
        }
    };
    ($name:ident $method:ident text) => {
        impl<M: 'static> $name<M> {
            pub fn $method(self, msg: impl Fn(String) -> M + 'static) -> Self {
                Self(self.0.on(stringify!($method), move |value| {
                    value.as_str().map(|text| msg(text.into()))
                }))
            }
        }
    };
}

/// The builders of the generated components.
macro_rules! builders {
    ($($function:ident: $name:ident @ $($path:ident)::+ ($ctor:ident) {
        text: [$($text:ident)*],
        bool: [$($bool:ident)*],
        flag: [$($flag:ident)*],
        float: [$($float:ident)*],
        count: [$($count:ident)*],
        some_count: [$($some:ident)*],
        icon: [$($icon:ident)*],
        takes: [$($add:ident $kind:ident $how:ident)*],
        traits: [$($trait:ident)*],
        events: [$($event:ident: $payload:ident)*],
    })*) => {$(
        widget!($name);
        constructor!($ctor $function $name);
        $(traits!($trait $name);)*
        $(event!($name $event $payload);)*

        impl<M: 'static> $name<M> {
            $(pub fn $text(self, value: impl Into<String>) -> Self {
                Self(self.0.set(stringify!($text), value.into()))
            })*
            $(pub fn $bool(self, value: bool) -> Self {
                Self(self.0.set(stringify!($bool), value))
            })*
            $(pub fn $flag(self) -> Self {
                Self(self.0.set(stringify!($flag), true))
            })*
            $(pub fn $float(self, value: f32) -> Self {
                Self(self.0.set(stringify!($float), value))
            })*
            $(pub fn $count(self, value: usize) -> Self {
                Self(self.0.set(stringify!($count), value))
            })*
            $(pub fn $some(self, value: usize) -> Self {
                Self(self.0.set(stringify!($some), value))
            })*
            // The name of an icon of Lucide, such as `git-branch`.
            $(pub fn $icon(self, name: impl Into<String>) -> Self {
                Self(self.0.set(stringify!($icon), name.into()))
            })*
        }
    )*};
}

keel_plugin_protocol::for_each_component!(builders);

mod adapters;
pub use adapters::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_report_clicks_and_hover() {
        let mut handlers = Handlers::new();
        let node = div::<&str>()
            .on_click("clicked")
            .on_hover(|over| if over { "over" } else { "left" })
            .render("~", &mut handlers);
        assert_eq!(node.events, ["on_click", "on_hover"]);
        #[allow(clippy::indexing_slicing, reason = "a missing handler fails the test")]
        let send = |name: &str, value| handlers[&("~".into(), name.into())](value);
        assert_eq!(send("on_click", Value::Null), Some("clicked"));
        assert_eq!(send("on_hover", true.into()), Some("over"));
    }
}
