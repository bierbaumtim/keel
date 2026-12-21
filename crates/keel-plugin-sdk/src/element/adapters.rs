//! Builders for the components Keel adapts by hand.

use keel_plugin_protocol::MenuEntry;
use serde_json::{Value, json};

use super::{Element, IntoElement, Widget, strings};

widget!(
    IconButton
        NumberInput
        Textarea
        Editor
        Slider
        ColorPicker
        DatePicker
        OtpInput
        Combobox
        List
        Tree
        DropdownButton
        Popover
        DescriptionList
        TimeField
        Questionnaire
);

/// Methods that set one property.
macro_rules! props {
    ($name:ident { $($(#[$doc:meta])* $method:ident: $type:ty),* $(,)? }) => {
        impl<M: 'static> $name<M> {
            $($(#[$doc])* pub fn $method(self, value: $type) -> Self {
                Self(self.0.set(stringify!($method), value))
            })*
        }
    };
}

/// `on_change` with the value the element reports.
macro_rules! on_change {
    ($read:expr => $type:ty: $($name:ident)*) => {$(
        impl<M: 'static> $name<M> {
            pub fn on_change(self, msg: impl Fn($type) -> M + 'static) -> Self {
                Self(self.0.on("on_change", move |value| {
                    let read: fn(&Value) -> Option<$type> = $read;
                    read(&value).map(&msg)
                }))
            }
        }
    )*};
}

on_change!(|v| v.as_str().map(str::to_owned) => String:
    NumberInput Textarea Editor ColorPicker DatePicker OtpInput TimeField);
on_change!(Value::as_f64 => f64: Slider);
on_change!(strings => Vec<String>: Combobox);

/// A box that floats on the window's background, with a border and rounded
/// corners; Keel's pages put their toolbar and their content in one each.
pub fn panel<M: 'static>() -> Element<M> {
    Element::new("panel", "")
}

/// A button with an icon of Lucide by its name, such as `play`, and no text;
/// `label` is its tooltip and what a screen reader says. It is `ghost` unless
/// made `primary`.
pub fn icon_button<M: 'static>(
    id: impl Into<String>,
    icon: impl Into<String>,
    label: impl Into<String>,
) -> IconButton<M> {
    IconButton(
        Element::new("icon_button", id)
            .set("icon", icon.into())
            .set("label", label.into()),
    )
}

impl<M: 'static> IconButton<M> {
    /// A text next to the icon.
    pub fn text(self, text: impl Into<String>) -> Self {
        Self(self.0.set("text", text.into()))
    }

    /// Stays lit, for a way of viewing that is on.
    pub fn selected(self, selected: bool) -> Self {
        Self(self.0.set("selected", selected))
    }

    pub fn primary(self) -> Self {
        Self(self.0.set("variant", "primary"))
    }

    pub fn disabled(self, disabled: bool) -> Self {
        Self(self.0.set("disabled", disabled))
    }
}

impl<M: Clone + 'static> IconButton<M> {
    pub fn on_click(self, msg: M) -> Self {
        Self(self.0.on("on_click", move |_| Some(msg.clone())))
    }
}

/// Keel's bar of actions, the same one its own pages use. It never wraps: what
/// does not fit goes, from the end, into a menu; a search field (the one `input`
/// in it, `prefix` is its icon) becomes a button first. Its children are
/// [`icon_button`]s, `checkbox`es, `text`, a [`spacer`] and that input; others
/// are ignored.
pub fn action_bar<M: 'static>(id: impl Into<String>) -> Element<M> {
    Element::new("action_bar", id)
}

/// Takes the room that is left in a bar, so that what follows is at its end.
pub fn spacer<M: 'static>() -> Element<M> {
    Element::new("spacer", "")
}

macro_rules! constructors {
    ($($(#[$doc:meta])* $function:ident: $name:ident),* $(,)?) => {$(
        $(#[$doc])*
        pub fn $function<M: 'static>(id: impl Into<String>) -> $name<M> {
            $name(Element::new(stringify!($function), id))
        }
    )*};
}

constructors!(
    /// A field for a number with buttons to step it.
    number_input: NumberInput,
    /// A field of several lines.
    textarea: Textarea,
    /// Code with line numbers and highlighting.
    editor: Editor,
    slider: Slider,
    /// The value is a color such as `#ff0000`.
    color_picker: ColorPicker,
    /// The value is a day such as `2026-12-20`.
    date_picker: DatePicker,
    /// Boxes for a one-time code.
    otp_input: OtpInput,
    /// A list to pick several entries from, with a search field.
    combobox: Combobox,
    /// Rows with a title and a detail line.
    list: List,
    /// Entries that open and close.
    tree: Tree,
    /// A button with a menu beside it.
    dropdown_button: DropdownButton,
    /// A button that opens a box holding the children.
    popover: Popover,
    /// The value is a time such as `09:30`.
    time_field: TimeField,
    /// Questions answered one after another.
    questionnaire: Questionnaire,
);

/// [`color_picker`] as a field to choose in.
pub fn color_select<M: 'static>(id: impl Into<String>) -> ColorPicker<M> {
    ColorPicker(Element::new("color_select", id))
}

/// The children as messages: only those in view are drawn, and it stays at the
/// end as they arrive.
pub fn message_scroller<M: 'static>(id: impl Into<String>) -> Element<M> {
    Element::new("message_scroller", id)
}

/// One question of a [`questionnaire`].
#[derive(Debug, Clone)]
pub struct Question {
    key: String,
    title: String,
    choices: Vec<(String, String)>,
    required: bool,
    multiple: bool,
    text: bool,
}

impl Question {
    pub fn new(key: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            title: title.into(),
            choices: Vec::new(),
            required: false,
            multiple: false,
            text: false,
        }
    }

    pub fn choice(mut self, key: impl Into<String>, title: impl Into<String>) -> Self {
        self.choices.push((key.into(), title.into()));
        self
    }

    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }

    pub fn multiple(mut self) -> Self {
        self.multiple = true;
        self
    }

    /// Adds a field to answer in one's own words.
    pub fn text(mut self) -> Self {
        self.text = true;
        self
    }

    fn json(&self) -> Value {
        let choices = self.choices.iter();
        let choices: Vec<Value> = choices
            .map(|(key, title)| json!({"key": key, "title": title}))
            .collect();
        json!({"key": self.key, "title": self.title, "choices": choices,
            "required": self.required, "multiple": self.multiple, "text": self.text})
    }
}

impl<M: 'static> Questionnaire<M> {
    pub fn questions(self, questions: impl IntoIterator<Item = Question>) -> Self {
        let questions: Vec<Value> = questions.into_iter().map(|q| q.json()).collect();
        Self(self.0.set("questions", questions))
    }

    /// The answers by the question's key: chosen keys and typed text.
    pub fn on_submit(
        self,
        msg: impl Fn(std::collections::BTreeMap<String, Vec<String>>) -> M + 'static,
    ) -> Self {
        Self(self.0.on("on_submit", move |value| {
            let answers = value.as_object()?.iter();
            let answers = answers.map(|(key, given)| Some((key.clone(), strings(given)?)));
            Some(msg(answers.collect::<Option<_>>()?))
        }))
    }
}

/// A month to pick a day from; `value` and `on_change` as [`date_picker`].
pub fn calendar<M: 'static>(id: impl Into<String>) -> DatePicker<M> {
    DatePicker(Element::new("calendar", id))
}

props!(NumberInput {
    min: f64,
    max: f64,
    step: f64
});
props!(Slider {
    value: f64,
    min: f64,
    max: f64,
    step: f64
});
props!(Textarea { rows: usize });
props!(OtpInput {
    length: usize,
    masked: bool
});
props!(List { searchable: bool });
props!(DescriptionList { columns: usize });

/// Methods that set a text.
macro_rules! texts {
    ($name:ident { $($method:ident),* }) => {
        impl<M: 'static> $name<M> {
            $(pub fn $method(self, text: impl Into<String>) -> Self {
                Self(self.0.set(stringify!($method), text.into()))
            })*
        }
    };
}

texts!(NumberInput { value, placeholder });
texts!(Textarea { value, placeholder });
texts!(Editor { value, language });
texts!(ColorPicker { value });
texts!(DatePicker { value });
texts!(OtpInput { value });
texts!(DropdownButton { label, variant });
texts!(Popover { label });
texts!(TimeField { value });

impl<M: 'static> Combobox<M> {
    pub fn options(self, options: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let options: Vec<Value> = options.into_iter().map(|o| o.into().into()).collect();
        Self(self.0.set("options", options))
    }

    pub fn selected(self, options: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let options: Vec<Value> = options.into_iter().map(|o| o.into().into()).collect();
        Self(self.0.set("selected", options))
    }
}

impl<M: 'static> List<M> {
    /// Each row is a key that names it, its title and a second line, which may
    /// be empty.
    pub fn items<K: Into<String>, T: Into<String>, D: Into<String>>(
        self,
        items: impl IntoIterator<Item = (K, T, D)>,
    ) -> Self {
        let items: Vec<Value> = items
            .into_iter()
            .map(|(key, title, detail)| {
                json!({"key": key.into(), "title": title.into(), "detail": detail.into()})
            })
            .collect();
        Self(self.0.set("items", items))
    }

    /// The row the arrow keys or a click chose.
    pub fn on_select(self, msg: impl Fn(String) -> M + 'static) -> Self {
        Self(self.0.on("on_select", move |value| {
            value.as_str().map(|key| msg(key.into()))
        }))
    }

    /// The row was clicked or Enter was pressed on it.
    pub fn on_open(self, msg: impl Fn(String) -> M + 'static) -> Self {
        Self(self.0.on("on_open", move |value| {
            value.as_str().map(|key| msg(key.into()))
        }))
    }
}

/// One entry of a [`tree`] with those below it.
#[derive(Debug, Clone)]
pub struct Branch {
    key: String,
    title: String,
    expanded: bool,
    children: Vec<Branch>,
}

impl Branch {
    pub fn new(key: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            title: title.into(),
            expanded: false,
            children: Vec::new(),
        }
    }

    pub fn expanded(mut self) -> Self {
        self.expanded = true;
        self
    }

    pub fn child(mut self, child: Branch) -> Self {
        self.children.push(child);
        self
    }

    fn json(&self) -> Value {
        json!({
            "key": self.key,
            "title": self.title,
            "expanded": self.expanded,
            "children": self.children.iter().map(Branch::json).collect::<Vec<_>>(),
        })
    }
}

impl<M: 'static> Tree<M> {
    pub fn items(self, items: impl IntoIterator<Item = Branch>) -> Self {
        let items: Vec<Value> = items.into_iter().map(|b| b.json()).collect();
        Self(self.0.set("items", items))
    }

    pub fn on_select(self, msg: impl Fn(String) -> M + 'static) -> Self {
        Self(self.0.on("on_select", move |value| {
            value.as_str().map(|key| msg(key.into()))
        }))
    }
}

impl<M: 'static> DropdownButton<M> {
    pub fn on_click(self, msg: M) -> Self
    where
        M: Clone,
    {
        Self(self.0.on("on_click", move |_| Some(msg.clone())))
    }

    pub fn menu(
        mut self,
        entries: impl IntoIterator<Item = MenuEntry>,
        msg: impl Fn(String) -> M + 'static,
    ) -> Self {
        self.0 = self.0.menu(entries, msg);
        self
    }
}

impl<M: 'static> DescriptionList<M> {
    pub fn item(mut self, label: impl Into<String>, value: impl Into<String>) -> Self {
        let item = json!({"label": label.into(), "value": value.into()});
        let items = self.0.node.props.entry("items").or_insert(json!([]));
        if let Some(items) = items.as_array_mut() {
            items.push(item);
        }
        self
    }
}

pub fn description_list<M: 'static>() -> DescriptionList<M> {
    DescriptionList(Element::new("description_list", ""))
}

/// A patch in unified format, as `git diff` writes it.
pub fn diff<M: 'static>(id: impl Into<String>, patch: impl Into<String>) -> Element<M> {
    Element::new("diff", id).set("patch", patch.into())
}

/// The children, one at a time.
pub fn carousel<M: 'static>(id: impl Into<String>) -> Element<M> {
    Element::new("carousel", id)
}

/// Keys as a key cap, written as in `cmd-shift-d`.
pub fn kbd<M: 'static>(keys: impl Into<String>) -> Element<M> {
    Element::new("kbd", "").set("keys", keys.into())
}
