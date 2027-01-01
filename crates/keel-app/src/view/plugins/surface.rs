//! Draws the tree a plugin sent, and holds what lives longer than one frame:
//! typed text, the chosen entry, ticked rows and scroll positions.

use std::collections::{BTreeSet, HashMap, HashSet};

#[cfg(test)]
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::table::{
    Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IndexPath, Selectable as _, Sizable as _, h_flex,
    v_flex,
};
use gpui_kit::*;
use keel_plugin_protocol::{MAX_DEPTH, MAX_NODES, MenuEntry, Node, Patch, TreeError, apply, check};
use rust_i18n::t;
use serde_json::{Map, Value, json};

mod adapters;

/// Lines of a log that are drawn.
// shortcut: older lines are dropped from view; virtualize as the server console
// does when a plugin's logs outgrow this.
/// Some components do work for every one of a number they are given.
/// shortcut: one cap for all counts; give a component its own if one needs more.
const MAX_COUNT: usize = 10_000;
const LOG_LINES: usize = 1000;

/// Something the plugin wants to hear about.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceEvent {
    pub node: String,
    pub name: &'static str,
    pub value: Value,
}

type Choices = SearchableVec<SharedString>;

struct Choice {
    state: Entity<SelectState<Choices>>,
    options: Vec<SharedString>,
    _changes: Subscription,
}

struct Grid {
    state: Entity<TableState<Rows>>,
    given: Map<String, Value>,
    _events: Subscription,
}

/// What is being dragged out of a plugin's surface.
#[derive(Clone)]
struct Dragged {
    /// The plugin: nothing is dropped into another one.
    owner: String,
    key: String,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .child(self.key.clone())
    }
}

fn menu_of(
    entries: &[MenuEntry],
    mut menu: PopupMenu,
    chosen: impl Fn(&str, &mut App) + Clone + 'static,
) -> PopupMenu {
    for entry in entries {
        if entry.id.is_empty() {
            menu = menu.separator();
            continue;
        }
        let (id, chosen) = (entry.id.clone(), chosen.clone());
        menu = menu.item(
            PopupMenuItem::new(entry.title.clone())
                .disabled(entry.disabled)
                .on_click(move |_, _, cx| chosen(&id, cx)),
        );
    }
    menu
}

#[derive(Default)]
pub struct Surface {
    /// The id of the plugin it shows.
    owner: String,
    /// Which of the plugin's trees is shown, for its events to say.
    pub version: u64,
    tree: Option<Node>,
    /// Why there is no tree: the plugin's was over a limit.
    refused: Option<TreeError>,
    held: HashMap<String, adapters::Held>,
    selects: HashMap<String, Choice>,
    tables: HashMap<String, Grid>,
    /// What each tree shows, to keep what the user opened.
    branches: HashMap<String, adapters::Branches>,
    logs: HashMap<String, (ScrollHandle, usize)>,
    /// Values the plugin set, until their elements are drawn next: that is where
    /// there is a window.
    pending: HashMap<String, Value>,
}

impl EventEmitter<SurfaceEvent> for Surface {}

impl Surface {
    pub fn new(owner: String) -> Self {
        Self {
            owner,
            ..Self::default()
        }
    }

    /// Its tree was over a limit and is not drawn.
    pub fn is_refused(&self) -> bool {
        self.refused.is_some()
    }

    #[cfg(test)]
    pub fn tree(&self) -> Option<&Node> {
        self.tree.as_ref()
    }

    pub fn set_tree(&mut self, tree: Node, cx: &mut Context<Self>) -> Result<(), TreeError> {
        let taken = check(&tree);
        self.tree = taken.is_ok().then_some(tree);
        self.refused = taken.clone().err();
        self.forget_gone(cx);
        taken
    }

    pub fn patch(&mut self, patches: Vec<Patch>, cx: &mut Context<Self>) -> Result<(), TreeError> {
        // They are for the tree that was not taken.
        if self.refused.is_some() {
            return Ok(());
        }
        let applied = match &mut self.tree {
            Some(tree) => apply(tree, patches),
            None => Err(TreeError::NoSuchNode(String::new())),
        };
        if let Err(error @ (TreeError::TooDeep | TreeError::TooLarge)) = &applied {
            self.tree = None;
            self.refused = Some(error.clone());
        }
        self.forget_gone(cx);
        applied
    }

    /// Nothing happens for an element the tree does not hold.
    #[cfg(test)]
    pub fn pending(&self, node: &str) -> Option<&Value> {
        self.pending.get(node)
    }

    pub fn set_value(&mut self, node: String, value: Value, cx: &mut Context<Self>) {
        fn holds(tree: &Node, id: &str) -> bool {
            tree.id == id || tree.children.iter().any(|child| holds(child, id))
        }
        if self.tree.as_ref().is_some_and(|tree| holds(tree, &node)) {
            self.pending.insert(node, value);
            cx.notify();
        }
    }

    fn forget_gone(&mut self, cx: &mut Context<Self>) {
        fn ids<'a>(node: &'a Node, into: &mut HashSet<&'a str>) {
            into.insert(&node.id);
            node.children.iter().for_each(|child| ids(child, into));
        }
        let mut there = HashSet::new();
        if let Some(tree) = &self.tree {
            ids(tree, &mut there);
        }
        self.held.retain(|id, _| there.contains(id.as_str()));
        self.selects.retain(|id, _| there.contains(id.as_str()));
        self.tables.retain(|id, _| there.contains(id.as_str()));
        self.branches.retain(|id, _| there.contains(id.as_str()));
        self.logs.retain(|id, _| there.contains(id.as_str()));
        self.pending.retain(|id, _| there.contains(id.as_str()));
        cx.notify();
    }

    fn element(&mut self, node: &Node, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match node.kind.as_str() {
            "div" => self.boxed(div(), node, window, cx),
            "v_flex" => self.boxed(v_flex(), node, window, cx),
            "h_flex" => self.boxed(h_flex(), node, window, cx),
            // Flat: the panel it would be is the one around the surface already.
            "panel" if node.flag("flat") => self.boxed(v_flex(), node, window, cx),
            "panel" => self.boxed(crate::view::style::panel(cx), node, window, cx),
            "text" => {
                let text = node.text("text").unwrap_or_default().to_owned();
                self.boxed(div().child(text), node, window, cx)
            }
            "spinner" => wrapped(node, Spinner::new()),
            "divider" => wrapped(node, div().w_full().h(px(1.)).bg(cx.theme().border)),
            "log" => self.log(node, cx),
            "select" => self.select(node, window, cx),
            "table" => self.table(node, window, cx),
            _ if let Some(element) = self.adapter(node, window, cx) => element,
            _ => match component(node, self, window, cx) {
                Some(element) => element,
                // From a newer plugin than this Keel.
                None => div()
                    .text_color(cx.theme().muted_foreground)
                    .child(t!("plugin_unknown_component", kind = node.kind).to_string())
                    .into_any_element(),
            },
        }
    }

    fn boxed(
        &mut self,
        mut element: Div,
        node: &Node,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        element.style().refine(&style(&node.style));
        let children: Vec<AnyElement> = node
            .children
            .iter()
            .map(|child| self.element(child, window, cx))
            .collect();
        let element = element.children(children);
        if node.events.is_empty()
            && node.hover.is_empty()
            && node.active.is_empty()
            && node.menu.is_empty()
            && node.drag.is_none()
        {
            return element.into_any_element();
        }
        let (hover, active) = (style(&node.hover), style(&node.active));
        let mut element = element
            .id(SharedString::from(node.id.clone()))
            .hover(move |mut style| {
                style.refine(&hover);
                style
            })
            .active(move |mut style| {
                style.refine(&active);
                style
            });
        if node.wants("on_click") {
            let id = node.id.clone();
            element = element.on_click(cx.listener(move |_, _, _, cx| {
                emit(cx, &id, "on_click", Value::Null);
            }));
        }
        if node.wants("on_hover") {
            let id = node.id.clone();
            element = element.on_hover(cx.listener(move |_, over: &bool, _, cx| {
                emit(cx, &id, "on_hover", (*over).into());
            }));
        }
        if let Some(key) = &node.drag {
            let dragged = Dragged {
                owner: self.owner.clone(),
                key: key.clone(),
            };
            element = element.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()));
        }
        if node.wants("on_drop") {
            let id = node.id.clone();
            element = element.on_drop(cx.listener(move |this, dragged: &Dragged, _, cx| {
                if dragged.owner == this.owner {
                    cx.stop_propagation();
                    emit(cx, &id, "on_drop", dragged.key.clone().into());
                }
            }));
        }
        if node.wants("on_drop_files") {
            let id = node.id.clone();
            element = element.on_drop(cx.listener(move |_, files: &ExternalPaths, _, cx| {
                // Or Keel would add them as repositories.
                cx.stop_propagation();
                let paths = files.paths().iter().map(|path| path.to_string_lossy());
                let paths: Vec<_> = paths.collect();
                emit(cx, &id, "on_drop_files", json!(paths));
            }));
        }
        if node.wants("on_key") {
            let id = node.id.clone();
            element = element.focusable().on_key_down(cx.listener(
                move |_, event: &KeyDownEvent, _, cx| {
                    emit(
                        cx,
                        &id,
                        "on_key",
                        event.keystroke.unparse(super::menus::host()).into(),
                    );
                },
            ));
        }
        // So that UI tests find it by the plugin's id.
        #[cfg(test)]
        let element = element.test_support();
        if node.menu.is_empty() {
            return element.into_any_element();
        }
        let (entries, id, surface) = (node.menu.clone(), node.id.clone(), cx.weak_entity());
        element
            .context_menu(move |menu, _, _| {
                let (id, surface) = (id.clone(), surface.clone());
                menu_of(&entries, menu, move |entry, cx| {
                    let value = Value::from(entry);
                    let _ = surface.update(cx, |_, cx| emit(cx, &id, "on_menu", value));
                })
            })
            .into_any_element()
    }

    fn log(&mut self, node: &Node, cx: &mut Context<Self>) -> AnyElement {
        let lines = strings(node, "lines");
        let (scroll, seen) = self.logs.entry(node.id.clone()).or_default();
        if *seen != lines.len() {
            *seen = lines.len();
            scroll.scroll_to_bottom();
        }
        let skip = lines.len().saturating_sub(LOG_LINES);
        let mut element = div()
            .id(SharedString::from(node.id.clone()))
            .track_scroll(scroll)
            .overflow_y_scroll()
            .w_full()
            .min_h(px(60.))
            .font_family(cx.theme().mono_font_family.clone())
            .text_size(cx.theme().mono_font_size)
            .children(lines.into_iter().enumerate().skip(skip).map(|(at, line)| {
                let marks = log_marks(node, at, &line, cx);
                div().child(StyledText::new(line).with_highlights(marks))
            }));
        element.style().refine(&style(&node.style));
        element.into_any_element()
    }

    fn select(&mut self, node: &Node, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let options: Vec<SharedString> = strings(node, "options")
            .into_iter()
            .map(SharedString::from)
            .collect();
        let set = self.pending.remove(&node.id);
        let before = self.selects.get(&node.id);
        if before.is_none_or(|choice| choice.options != options) {
            // New options leave what was chosen; a new list starts as told.
            let chosen = match before {
                Some(choice) => choice.state.read(cx).selected_value().cloned(),
                None => node.text("selected").map(|text| text.to_owned().into()),
            };
            let selected = row_of(&options, chosen.as_deref());
            let items = SearchableVec::new(options.clone());
            let state = cx.new(|cx| SelectState::new(items, selected, window, cx));
            let id = node.id.clone();
            let changes = cx.subscribe(&state, move |_, _, event: &SelectEvent<Choices>, cx| {
                let SelectEvent::Confirm(value) = event;
                if let Some(value) = value {
                    emit(cx, &id, "on_change", value.to_string().into());
                }
            });
            let choice = Choice {
                state,
                options,
                _changes: changes,
            };
            self.selects.insert(node.id.clone(), choice);
        }
        let Some(choice) = self.selects.get(&node.id) else {
            return div().into_any_element();
        };
        if let Some(value) = set {
            let selected = row_of(&choice.options, value.as_str());
            choice.state.update(cx, |state, cx| {
                state.set_selected_index(selected, window, cx)
            });
        }
        let mut element = Select::new(&choice.state);
        element.style().refine(&style(&node.style));
        element.into_any_element()
    }

    fn table(&mut self, node: &Node, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.tables.contains_key(&node.id) {
            let rows = Rows::new(cx.weak_entity(), self.owner.clone(), node.id.clone());
            let state = cx.new(|cx| TableState::new(rows, window, cx).col_movable(false));
            let id = node.id.clone();
            let events = cx.subscribe(&state, move |_, table, event: &TableEvent, cx| {
                if let TableEvent::DoubleClickedRow(row) = event
                    && let Some(row) = table.read(cx).delegate().rows.get(*row)
                {
                    emit(cx, &id, "on_open", row.0.clone().into());
                }
            });
            let grid = Grid {
                state,
                given: Map::new(),
                _events: events,
            };
            self.tables.insert(node.id.clone(), grid);
        }
        let Some(grid) = self.tables.get_mut(&node.id) else {
            return Empty.into_any_element();
        };
        if grid.state.read(cx).delegate().menu != node.menu {
            let menu = node.menu.clone();
            grid.state
                .update(cx, |table, _| table.delegate_mut().menu = menu);
        }
        if grid.given != node.props {
            let first = grid.given.is_empty();
            grid.given = node.props.clone();
            grid.state.update(cx, |table, cx| {
                table.delegate_mut().take(node, first);
                table.refresh(cx);
            });
        }
        if let Some(Value::Array(keys)) = self.pending.remove(&node.id) {
            grid.state.update(cx, |table, cx| {
                table.delegate_mut().tick(&keys);
                table.refresh(cx);
            });
        }
        let mut element = div()
            .id(SharedString::from(node.id.clone()))
            .size_full()
            .min_h(px(120.))
            .child(DataTable::new(&grid.state));
        element.style().refine(&style(&node.style));
        #[cfg(test)]
        let element = element.test_support();
        element.into_any_element()
    }
}

impl Render for Surface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(tree) = self.tree.take() else {
            return match &self.refused {
                Some(TreeError::TooDeep) => refusal(t!("plugin_tree_too_deep", limit = MAX_DEPTH)),
                Some(_) => refusal(t!("plugin_tree_too_large", limit = MAX_NODES)),
                None => Spinner::new().into_any_element(),
            };
        };
        let element = self.element(&tree, window, cx);
        self.tree = Some(tree);
        element
    }
}

fn row_of(options: &[SharedString], chosen: Option<&str>) -> Option<IndexPath> {
    let row = options.iter().position(|option| Some(&**option) == chosen);
    row.map(|row| IndexPath::default().row(row))
}

fn refusal(text: impl Into<SharedString>) -> AnyElement {
    div().p_2().child(text.into()).into_any_element()
}

fn emit(cx: &mut Context<Surface>, node: &str, name: &'static str, value: Value) {
    cx.emit(SurfaceEvent {
        node: node.to_owned(),
        name,
        value,
    });
}

/// The strings of a property that is a list.
/// The colored parts of line `at` of a log, as far as they fit the text.
fn log_marks(
    node: &Node,
    at: usize,
    line: &str,
    cx: &App,
) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    let theme = cx.theme();
    // The 8 colors of a terminal; the bright ones look like the others.
    let palette = [
        theme.muted_foreground,
        theme.red,
        theme.green,
        theme.yellow,
        theme.blue,
        theme.magenta,
        theme.cyan,
        theme.foreground,
    ];
    let parts = node
        .props
        .get("spans")
        .and_then(Value::as_array)
        .and_then(|lines| lines.get(at))
        .and_then(Value::as_array);
    let mut marks = Vec::new();
    for part in parts.into_iter().flatten() {
        let number = |index: usize| part.get(index).and_then(Value::as_u64);
        let (Some(from), Some(to)) = (number(0), number(1)) else {
            continue;
        };
        let (from, to) = (from as usize, (to as usize).min(line.len()));
        if from >= to || !line.is_char_boundary(from) || !line.is_char_boundary(to) {
            continue;
        }
        let bold = part.get(3).and_then(Value::as_bool) == Some(true);
        marks.push((
            from..to,
            HighlightStyle {
                color: number(2).and_then(|color| palette.get((color % 8) as usize).copied()),
                font_weight: bold.then_some(FontWeight::BOLD),
                ..Default::default()
            },
        ));
    }
    // Keeps them in order and apart, as the highlighter needs.
    marks.sort_by_key(|(range, _)| range.start);
    let mut end = 0;
    marks.retain(|(range, _)| {
        let keep = range.start >= end;
        end = end.max(range.end);
        keep
    });
    marks
}

fn strings(node: &Node, name: &str) -> Vec<String> {
    let list = node.props.get(name).and_then(Value::as_array);
    list.into_iter()
        .flatten()
        .filter_map(|value| value.as_str().map(str::to_owned))
        .collect()
}

/// The style as GPUI takes it. A field it cannot read is left out, so that one
/// bad value does not lose the rest.
pub(super) fn style(map: &Map<String, Value>) -> StyleRefinement {
    if map.is_empty() {
        return StyleRefinement::default();
    }
    if let Ok(style) = serde_json::from_value(Value::Object(map.clone())) {
        return style;
    }
    let good: Map<String, Value> = map
        .iter()
        .filter(|(key, value)| {
            serde_json::from_value::<StyleRefinement>(json!({ key.as_str(): value })).is_ok()
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    serde_json::from_value(Value::Object(good)).unwrap_or_default()
}

/// For what cannot take a style itself.
fn wrapped(node: &Node, child: impl IntoElement) -> AnyElement {
    let mut element = div().child(child);
    element.style().refine(&style(&node.style));
    element.into_any_element()
}

/// An icon of Lucide by its name; all of them are among Keel's assets.
pub(in crate::view) fn lucide(name: Option<&str>) -> Icon {
    let name = name.unwrap_or_default();
    let fine = |c: char| c.is_ascii_alphanumeric() || c == '-';
    let name = if name.chars().all(fine) { name } else { "" };
    Icon::empty().path(format!("icons/{name}.svg"))
}

macro_rules! construct {
    (id $path:ty, $node:ident) => {
        <$path>::new(SharedString::from($node.id.clone()))
    };
    (text $path:ty, $node:ident) => {
        <$path>::new($node.text("text").unwrap_or_default().to_owned())
    };
    (id_text $path:ty, $node:ident) => {
        <$path>::new(
            SharedString::from($node.id.clone()),
            $node.text("text").unwrap_or_default().to_owned(),
        )
    };
    (icon_name $path:ty, $node:ident) => {
        <$path>::new(lucide($node.text("text")))
    };
    (none $path:ty, $node:ident) => {
        <$path>::new()
    };
}

/// Gives a child of a certain type to its parent.
macro_rules! adds {
    (value $element:ident $add:ident $built:ident) => {
        $element.$add($built)
    };
    (make $element:ident $add:ident $built:ident) => {
        $element.$add(move |_| $built)
    };
}

/// What a component with any children gets as one of them.
macro_rules! adopt {
    (ParentElement $surface:ident $element:ident $child:ident $window:ident $cx:ident) => {
        $element.extend([$surface.element($child, $window, $cx)]);
    };
    ($other:ident $($rest:ident)*) => {};
}

macro_rules! apply_trait {
    // Children are given one by one, styles come last.
    (ParentElement $element:ident $node:ident) => {};
    (Styled $element:ident $node:ident) => {
        $element.style().refine(&style(&$node.style));
    };
    (Disableable $element:ident $node:ident) => {
        $element = $element.disabled($node.flag("disabled"));
    };
    (Selectable $element:ident $node:ident) => {
        $element = $element.selected($node.flag("selected"));
    };
    (Sizable $element:ident $node:ident) => {
        $element = match $node.text("size") {
            Some("xsmall") => $element.xsmall(),
            Some("small") => $element.small(),
            Some("large") => $element.large(),
            _ => $element,
        };
    };
    (ButtonVariants $element:ident $node:ident) => {
        $element = match $node.text("variant") {
            Some("primary") => $element.primary(),
            Some("secondary") => $element.secondary(),
            Some("danger") => $element.danger(),
            Some("warning") => $element.warning(),
            Some("success") => $element.success(),
            Some("info") => $element.info(),
            Some("ghost") => $element.ghost(),
            Some("link") => $element.link(),
            _ => $element,
        };
    };
}

macro_rules! apply_event {
    ($element:ident $node:ident $cx:ident $method:ident click) => {
        apply_event!(@ $element $node $cx $method, |_: &ClickEvent| Value::Null);
    };
    ($element:ident $node:ident $cx:ident $method:ident unit) => {
        if $node.wants(stringify!($method)) {
            let id = $node.id.clone();
            let send = $cx.listener(move |_, _: &(), _, cx| {
                emit(cx, &id, stringify!($method), Value::Null);
            });
            $element = $element.$method(move |window, cx| send(&(), window, cx));
        }
    };
    ($element:ident $node:ident $cx:ident $method:ident bool) => {
        apply_event!(@ $element $node $cx $method, |value: &bool| Value::from(*value));
    };
    ($element:ident $node:ident $cx:ident $method:ident count) => {
        apply_event!(@ $element $node $cx $method, |value: &usize| Value::from(*value));
    };
    ($element:ident $node:ident $cx:ident $method:ident counts) => {
        apply_event!(@ $element $node $cx $method, |value: &[usize]| Value::from(value.to_vec()));
    };
    ($element:ident $node:ident $cx:ident $method:ident text) => {
        apply_event!(@ $element $node $cx $method, |value: &SharedString| Value::from(value.to_string()));
    };
    (@ $element:ident $node:ident $cx:ident $method:ident, $value:expr) => {
        if $node.wants(stringify!($method)) {
            let id = $node.id.clone();
            let value = $value;
            $element = $element.$method($cx.listener(move |_, payload, _, cx| {
                emit(cx, &id, stringify!($method), value(payload));
            }));
        }
    };
}

/// Draws the generated components.
macro_rules! components {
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
    })*) => {
        /// The component itself, for a parent that takes only this type. One
        /// function each: a single one for all would need a stack frame as large
        /// as all of them together.
        mod build {
            use super::*;

            $(
                #[allow(
                    unused_mut,
                    unused_variables,
                    reason = "not every component takes properties or the window"
                )]
                pub fn $function(
                    node: &Node,
                    surface: &mut Surface,
                    window: &mut Window,
                    cx: &mut Context<Surface>,
                ) -> gpui_kit::component::$($path)::+ {
                    let mut element =
                        construct!($ctor gpui_kit::component::$($path)::+, node);
                    $(if let Some(value) = node.text(stringify!($text)) {
                        element = element.$text(value.to_owned());
                    })*
                    $(if let Some(value) = node.props.get(stringify!($bool)).and_then(Value::as_bool) {
                        element = element.$bool(value);
                    })*
                    $(if node.flag(stringify!($flag)) {
                        element = element.$flag();
                    })*
                    $(if let Some(value) = node.number(stringify!($float)) {
                        element = element.$float(value as f32);
                    })*
                    $(if let Some(value) = node.number(stringify!($count)) {
                        element = element.$count((value as usize).min(MAX_COUNT));
                    })*
                    $(if let Some(value) = node.number(stringify!($some)) {
                        element = element.$some(Some((value as usize).min(MAX_COUNT)));
                    })*
                    $(if let Some(value) = node.text(stringify!($icon)) {
                        element = element.$icon(lucide(Some(value)));
                    })*
                    for child in &node.children {
                        $(if child.kind == stringify!($kind) {
                            let built = super::build::$kind(child, surface, window, cx);
                            element = adds!($how element $add built);
                            continue;
                        })*
                        $(adopt!($trait surface element child window cx);)*
                    }
                    $(apply_trait!($trait element node);)*
                    $(apply_event!(element node cx $event $payload);)*
                    element
                }
            )*
        }

        mod draw {
            use super::*;

            $(
                pub fn $function(
                    node: &Node,
                    surface: &mut Surface,
                    window: &mut Window,
                    cx: &mut Context<Surface>,
                ) -> AnyElement {
                    let element = super::build::$function(node, surface, window, cx);
                    let styled = [$(stringify!($trait)),*].contains(&"Styled");
                    finish(node, element.into_any_element(), styled)
                }
            )*
        }

        fn component(
            node: &Node,
            surface: &mut Surface,
            window: &mut Window,
            cx: &mut Context<Surface>,
        ) -> Option<AnyElement> {
            $(if node.kind == stringify!($function) {
                return Some(draw::$function(node, surface, window, cx));
            })*
            None
        }
    };
}

/// The styles a component cannot take itself go around it.
fn finish(node: &Node, element: AnyElement, styled: bool) -> AnyElement {
    let element = if styled {
        element
    } else {
        wrapped(node, element)
    };
    if node.hover.is_empty() {
        return element;
    }
    let hover = style(&node.hover);
    div()
        .id(SharedString::from(format!("hover {}", node.id)))
        .hover(move |mut style| {
            style.refine(&hover);
            style
        })
        .child(element)
        .into_any_element()
}

keel_plugin_protocol::for_each_component!(components);

/// The rows of a plugin's table.
pub struct Rows {
    surface: WeakEntity<Surface>,
    node: String,
    owner: String,
    menu: Vec<MenuEntry>,
    draggable: bool,
    columns: Vec<Column>,
    pub rows: Vec<(String, Vec<String>)>,
    ticked: BTreeSet<String>,
    selectable: bool,
    sorted: Option<(usize, ColumnSort)>,
}

impl Rows {
    fn new(surface: WeakEntity<Surface>, owner: String, node: String) -> Self {
        Self {
            surface,
            owner,
            menu: Vec::new(),
            draggable: false,
            node,
            columns: Vec::new(),
            rows: Vec::new(),
            ticked: BTreeSet::new(),
            selectable: false,
            sorted: None,
        }
    }

    /// `first`: the rows ticked at the start are the tree's to say.
    fn take(&mut self, node: &Node, first: bool) {
        self.selectable = node.flag("selectable");
        self.draggable = node.flag("draggable");
        let names = strings(node, "columns");
        self.columns = self
            .selectable
            .then(|| Column::new("tick", "").width(px(36.)).resizable(false))
            .into_iter()
            .chain(names.into_iter().enumerate().map(|(at, name)| {
                Column::new(SharedString::from(format!("c{at}")), name)
                    .width(px(200.))
                    .sortable()
            }))
            .collect();
        let rows = node.props.get("rows").and_then(Value::as_array);
        self.rows = rows
            .into_iter()
            .flatten()
            .filter_map(|row| {
                let cells = row.get("cells")?.as_array()?;
                let cells = cells
                    .iter()
                    .map(|cell| cell.as_str().unwrap_or_default().to_owned());
                Some((row.get("key")?.as_str()?.to_owned(), cells.collect()))
            })
            .collect();
        if first {
            self.ticked = strings(node, "selected").into_iter().collect();
        }
        self.drop_gone_ticks();
        self.sort();
    }

    fn tick(&mut self, keys: &[Value]) {
        let keys = keys.iter().filter_map(Value::as_str);
        self.ticked = keys.map(str::to_owned).collect();
        self.drop_gone_ticks();
    }

    fn drop_gone_ticks(&mut self) {
        let keys: HashSet<&str> = self.rows.iter().map(|row| row.0.as_str()).collect();
        self.ticked.retain(|key| keys.contains(key.as_str()));
    }

    fn sort(&mut self) {
        let Some((column, sort)) = self.sorted else {
            return;
        };
        let cell = column.saturating_sub(self.selectable as usize);
        match sort {
            ColumnSort::Ascending => self.rows.sort_by(|a, b| a.1.get(cell).cmp(&b.1.get(cell))),
            ColumnSort::Descending => self.rows.sort_by(|a, b| b.1.get(cell).cmp(&a.1.get(cell))),
            // The plugin's order comes back with its next rows.
            ColumnSort::Default => {}
        }
    }
}

impl TableDelegate for Rows {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    #[allow(
        clippy::indexing_slicing,
        reason = "the table only asks for columns below `columns_count`"
    )]
    fn column(&self, column: usize, _: &App) -> Column {
        self.columns[column].clone()
    }

    fn perform_sort(
        &mut self,
        column: usize,
        sort: ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.sorted = Some((column, sort));
        self.sort();
        cx.notify();
    }

    fn render_tr(
        &mut self,
        row: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        let element = div().id(("row", row));
        match self.rows.get(row) {
            Some((key, _)) if self.draggable => {
                let dragged = Dragged {
                    owner: self.owner.clone(),
                    key: key.clone(),
                };
                element.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
            }
            _ => element,
        }
    }

    fn context_menu(
        &mut self,
        row: usize,
        menu: PopupMenu,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let Some((key, _)) = self.rows.get(row) else {
            return menu;
        };
        let (key, node, surface) = (key.clone(), self.node.clone(), self.surface.clone());
        menu_of(&self.menu, menu, move |entry, cx| {
            let value = json!({"id": entry, "row": key});
            let _ = surface.update(cx, |_, cx| emit(cx, &node, "on_menu", value));
        })
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some((key, cells)) = self.rows.get(row) else {
            return Empty.into_any_element();
        };
        if self.selectable && column == 0 {
            let key = key.clone();
            return Checkbox::new(SharedString::from(format!("tick {key}")))
                .checked(self.ticked.contains(&key))
                .on_click(cx.listener(move |table, ticked: &bool, _, cx| {
                    let rows = table.delegate_mut();
                    if *ticked {
                        rows.ticked.insert(key.clone());
                    } else {
                        rows.ticked.remove(&key);
                    }
                    let keys = json!(rows.ticked);
                    let node = rows.node.clone();
                    let _ = rows
                        .surface
                        .update(cx, |_, cx| emit(cx, &node, "on_select", keys));
                    cx.notify();
                }))
                .into_any_element();
        }
        let cell = column - self.selectable as usize;
        div()
            .truncate()
            .child(cells.get(cell).cloned().unwrap_or_default())
            .into_any_element()
    }
}

/// Also what a button of a plugin's dialog looks like.
pub(super) fn dialog_button(id: &'static str, label: String, primary: bool) -> Button {
    let button = Button::new(id).label(label);
    if primary { button.primary() } else { button }
}

/// Real clicks, keys and drags, from the widget to the event.
#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui_kit::test::{ClickOptions, TestWindowExt as _};
    use gpui_kit::{
        AnyWindowHandle, App, AppContext as _, Entity, MouseButton, TestAppContext, Window,
        WindowOptions, point, px,
    };
    use serde_json::{Value, json};

    use gpui_kit::Subscription;
    use gpui_kit::component::input::InputMode;
    use gpui_kit::component::slider::{SliderState, SliderValue};
    use keel_plugin_protocol::{MAX_DEPTH, TreeError};

    use super::adapters::Entries;
    use super::{Choices, Surface, SurfaceEvent};
    use gpui_kit::component::combobox::ComboboxState;
    use gpui_kit::component::list::ListState;
    use gpui_kit::component::tree::{TreeItem, TreeState};

    fn node(id: &str, kind: &str, extra: Value) -> Value {
        let mut node = json!({"id": id, "kind": kind,
            "style": {"size": {"width": "200px", "height": "30px"}}});
        node.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        node
    }

    /// Keel's own frame around a page: it scrolls and gives no height.
    struct Host(Entity<Surface>);

    impl gpui_kit::Render for Host {
        fn render(
            &mut self,
            _: &mut Window,
            _: &mut gpui_kit::Context<Self>,
        ) -> impl gpui_kit::IntoElement {
            use gpui_kit::{
                InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _,
                Styled as _,
            };
            gpui_kit::div()
                .id("plugin-page")
                .size_full()
                .overflow_y_scroll()
                .p_2()
                .child(self.0.clone())
        }
    }

    type Seen = Rc<RefCell<Vec<(String, &'static str, Value)>>>;

    async fn show(
        cx: &mut TestAppContext,
        tree: Value,
    ) -> (AnyWindowHandle, Entity<Surface>, Seen) {
        cx.update(gpui_kit::init);
        let (window, host) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                    cx.new(|cx| Host(cx.new(|_| Surface::new("demo".into()))))
                })
            })
            .await
            .unwrap();
        let surface = host.read_with(cx, |host, _| host.0.clone());
        let seen = Seen::default();
        let into = seen.clone();
        cx.update(|cx| {
            cx.subscribe(&surface, move |_, event: &SurfaceEvent, _| {
                into.borrow_mut()
                    .push((event.node.clone(), event.name, event.value.clone()));
            })
            .detach();
        });
        surface.update(cx, |surface, cx| {
            surface
                .set_tree(serde_json::from_value(tree).unwrap(), cx)
                .unwrap();
        });
        (window, surface, seen)
    }

    /// Does something to the window and lets the next frame be drawn.
    fn act(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        what: impl FnOnce(&mut Window, &mut App),
    ) {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            what(window, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn took(seen: &Seen) -> Vec<(String, &'static str, Value)> {
        seen.borrow_mut().drain(..).collect()
    }

    /// A `div` in a `div` and so on, with text at the bottom.
    fn nested(levels: usize) -> Value {
        let mut tree = json!({"id": "bottom", "kind": "text", "props": {"text": "bottom"}});
        for at in 1..levels {
            tree = json!({"id": at.to_string(), "kind": "div", "children": [tree]});
        }
        tree
    }

    #[gpui_kit::test]
    async fn draws_a_tree_at_the_depth_limit_and_refuses_a_deeper_one(cx: &mut TestAppContext) {
        let (window, surface, _) = show(cx, nested(MAX_DEPTH)).await;
        act(cx, window, |_, _| {});
        let take = |cx: &mut TestAppContext, levels| {
            let tree = serde_json::from_value(nested(levels)).unwrap();
            surface.update(cx, |surface, cx| surface.set_tree(tree, cx))
        };
        assert_eq!(take(cx, MAX_DEPTH + 1), Err(TreeError::TooDeep));
        assert_eq!(
            surface.read_with(cx, |surface, _| surface.tree().cloned()),
            None
        );
        // Patches for the tree it did not take are no news.
        let patched = surface.update(cx, |surface, cx| surface.patch(Vec::new(), cx));
        assert_eq!(patched, Ok(()));
        act(cx, window, |_, _| {});
        assert_eq!(take(cx, 2), Ok(()));
        act(cx, window, |_, _| {});
    }

    #[gpui_kit::test]
    async fn a_value_is_set_by_saying_so(cx: &mut TestAppContext) {
        let form = |late: bool| {
            let mut children = vec![
                json!({"id": "name", "kind": "input", "props": {"value": "start"}}),
                json!({"id": "color", "kind": "select",
                    "props": {"options": ["red", "blue"], "selected": "red"}}),
                json!({"id": "size", "kind": "slider", "props": {"value": 10}}),
                json!({"id": "notes", "kind": "table", "props": {"columns": ["N"],
                    "rows": [{"key": "a", "cells": ["a"]}], "selectable": true}}),
            ];
            if late {
                children.push(json!({"id": "late", "kind": "input", "props": {"value": "x"}}));
            }
            json!({"id": "r", "kind": "v_flex", "children": children})
        };
        let (window, surface, _) = show(cx, form(false)).await;
        act(cx, window, |_, _| {});
        let typed = |cx: &mut TestAppContext, id: &str| {
            surface.update(cx, |surface, cx| {
                let field = surface.field_of::<InputMode>(id).unwrap();
                field.state.read(cx).value().to_string()
            })
        };
        let update = |cx: &mut TestAppContext, late| {
            let tree = serde_json::from_value(form(late)).unwrap();
            surface.update(cx, |surface, cx| surface.set_tree(tree, cx).unwrap());
        };
        let set = |cx: &mut TestAppContext, id: &str, value: Value| {
            surface.update(cx, |surface, cx| surface.set_value(id.into(), value, cx));
        };
        assert_eq!(typed(cx, "name"), "start");
        act(cx, window, |window, cx| {
            surface.update(cx, |surface, cx| {
                let state = surface.field_of::<InputMode>("name").unwrap().state.clone();
                state.update(cx, |state, cx| state.set_value("abc", window, cx));
            });
        });
        // The same value again says nothing about what has been typed.
        update(cx, false);
        act(cx, window, |_, _| {});
        assert_eq!(typed(cx, "name"), "abc");

        set(cx, "name", "".into());
        set(cx, "color", "blue".into());
        set(cx, "size", 40.into());
        set(cx, "notes", json!(["a"]));
        update(cx, true);
        set(cx, "late", "y".into());
        act(cx, window, |_, _| {});
        assert_eq!(typed(cx, "name"), "");
        assert_eq!(typed(cx, "late"), "y");
        surface.read_with(cx, |surface, cx| {
            let chosen = surface.selects["color"].state.read(cx).selected_value();
            assert_eq!(chosen.map(|v| v.as_ref()), Some("blue"));
            let size = surface.held["size"]
                .state
                .downcast_ref::<(Entity<SliderState>, Subscription)>()
                .unwrap();
            assert_eq!(size.0.read(cx).value(), SliderValue::Single(40.));
            let ticked = &surface.tables["notes"].state.read(cx).delegate().ticked;
            assert_eq!(ticked.iter().collect::<Vec<_>>(), ["a"]);
        });
    }

    #[gpui_kit::test]
    async fn clicks_keys_drags_and_menus_reach_the_plugin(cx: &mut TestAppContext) {
        let tree = json!({"id": "~", "kind": "v_flex", "children": [
            node("press", "button", json!({"events": ["on_click"], "props": {"label": "Press"}})),
            node("tick", "checkbox", json!({"events": ["on_click"]})),
            node("from", "div", json!({"drag": "milk"})),
            node("to", "div", json!({"events": ["on_drop"]})),
            node("keys", "div", json!({"events": ["on_key"]})),
            node("menu", "div", json!({"events": ["on_menu"],
                "menu": [{"id": "rename", "title": "Rename"}]})),
            node("name", "input", json!({"events": ["on_change"]})),
        ]});
        let (window, surface, seen) = show(cx, tree).await;
        let event =
            |node: &str, name: &'static str, value: Value| vec![(node.to_owned(), name, value)];

        act(cx, window, |window, cx| window.click("press", cx));
        assert_eq!(took(&seen), event("press", "on_click", Value::Null));
        act(cx, window, |window, cx| window.click("tick", cx));
        assert_eq!(took(&seen), event("tick", "on_click", true.into()));

        act(cx, window, |window, cx| window.drag_to("from", "to", cx));
        assert_eq!(took(&seen), event("to", "on_drop", "milk".into()));

        act(cx, window, |window, cx| window.click("keys", cx));
        act(cx, window, |window, cx| window.press("secondary-j", cx));
        let key = if cfg!(target_os = "macos") {
            "cmd-j"
        } else {
            "ctrl-j"
        };
        assert_eq!(took(&seen), event("keys", "on_key", key.into()));

        act(cx, window, |window, cx| window.right_click("menu", cx));
        act(cx, window, |window, cx| window.press("down", cx));
        act(cx, window, |window, cx| window.press("enter", cx));
        assert_eq!(took(&seen), event("menu", "on_menu", "rename".into()));

        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let state = surface.update(cx, |surface, _| {
                let field = surface.field_of::<gpui_kit::component::input::InputMode>("name");
                field.unwrap().state.clone()
            });
            state.update(cx, |state, cx| state.focus(window, cx));
        })
        .unwrap();
        act(cx, window, |window, cx| window.input("hi", cx));
        let typed = took(&seen);
        assert_eq!(
            typed.last(),
            event("name", "on_change", "hi".into()).last(),
            "{typed:?}"
        );
    }

    /// A child of a certain type is built as one, not as any element.
    #[gpui_kit::test]
    async fn typed_children_report_through_their_parent(cx: &mut TestAppContext) {
        let tree = json!({"id": "~", "kind": "v_flex", "children": [
            {"id": "group", "kind": "radio_group", "events": ["on_click"], "children": [
                {"id": "first", "kind": "radio", "props": {"label": "A"}},
                {"id": "second", "kind": "radio", "props": {"label": "B"}},
            ]},
        ]});
        let (window, _, seen) = show(cx, tree).await;
        act(cx, window, |window, cx| window.click("second", cx));
        assert_eq!(took(&seen), [("group".to_owned(), "on_click", json!(1))]);
    }

    #[gpui_kit::test]
    async fn adapters_report_what_is_done_with_them(cx: &mut TestAppContext) {
        let tree = json!({"id": "~", "kind": "v_flex", "children": [
            node("number", "number_input", json!({"props": {"value": "3", "max": 4}})),
            {"id": "rows", "kind": "list",
             "style": {"size": {"width": "300px", "height": "150px"}},
             "props": {"items": [{"key": "milk", "title": "Milk"}]}},
            node("run", "dropdown_button",
                json!({"events": ["on_click"], "props": {"label": "Run"}})),
        ]});
        let (window, surface, seen) = show(cx, tree).await;
        act(cx, window, |_, _| {});

        // The arrow key steps up to the upper bound and no further.
        cx.update_window(window, |_, window, cx| {
            let state = surface.update(cx, |surface, _| {
                let field = surface.field_of::<gpui_kit::base::input::InputMode>("number");
                field.unwrap().state.clone()
            });
            state.update(cx, |state, cx| state.focus(window, cx));
        })
        .unwrap();
        act(cx, window, |window, cx| window.press("up", cx));
        act(cx, window, |window, cx| window.press("up", cx));
        let typed = took(&seen);
        assert!(!typed.is_empty(), "nothing reported");
        assert!(
            typed.iter().all(|e| e.1 == "on_change" && e.2 == "4"),
            "{typed:?}"
        );

        act(cx, window, |window, cx| window.click("item milk", cx));
        let chosen = took(&seen);
        assert!(
            chosen.contains(&("rows".to_owned(), "on_open", "milk".into())),
            "{chosen:?}"
        );

        act(cx, window, |window, cx| window.click("action run", cx));
        assert_eq!(took(&seen), [("run".to_owned(), "on_click", Value::Null)]);
    }

    /// What opens over the page, or is drawn only when it is in view.
    #[gpui_kit::test]
    async fn popups_trees_and_messages_work(cx: &mut TestAppContext) {
        let sized = |id: &str, kind: &str, height: &str, extra: Value| {
            let mut node = node(id, kind, extra);
            node["style"]["size"] = json!({"width": "300px", "height": height});
            node
        };
        let button = |id: &str| json!({"id": id, "kind": "button", "events": ["on_click"], "props": {"label": id}});
        let tree = json!({"id": "~", "kind": "v_flex", "children": [
            sized("more", "popover", "30px",
                json!({"props": {"label": "More"}, "children": [button("inside")]})),
            sized("run", "dropdown_button", "30px", json!({"events": ["on_menu"],
                "props": {"label": "Run"}, "menu": [{"id": "again", "title": "Again"}]})),
            // No size: what a plugin writes when it does not care.
            {"id": "folder", "kind": "v_flex", "menu": [{"id": "x", "title": "x"}],
             "style": {"flex_shrink": 0.0},
             "children": [{"id": "files", "kind": "tree", "props": {"items": [
                {"key": "src", "title": "src",
                 "children": [{"key": "lib", "title": "lib"}]}]}}]},
            {"id": "picks", "kind": "v_flex", "menu": [{"id": "x", "title": "x"}],
             "style": {"flex_shrink": 0.0},
             "children": [{"id": "rows", "kind": "list", "events": ["on_select"], "props":
                {"items": [{"key": "milk", "title": "Milk", "detail": "Cold"}]}}]},
            {"id": "changes", "kind": "v_flex", "menu": [{"id": "x", "title": "x"}],
             "style": {"flex_shrink": 0.0},
             "children": [{"id": "patch", "kind": "diff", "props": {"patch":
                "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n"}}]},
            sized("chat", "message_scroller", "100px",
                json!({"children": [button("message")]})),
        ]});
        let (window, _, seen) = show(cx, tree).await;
        act(cx, window, |_, _| {});
        act(cx, window, |_, _| {});
        let clicked = |id: &str| (id.to_owned(), "on_click", Value::Null);

        act(cx, window, |window, cx| window.click("message", cx));
        assert_eq!(took(&seen), [clicked("message")]);

        act(cx, window, |window, cx| window.click("open more", cx));
        act(cx, window, |window, cx| window.click("inside", cx));
        assert_eq!(took(&seen), [clicked("inside")]);
        act(cx, window, |window, cx| window.press("escape", cx));

        // The part beside the button opens the menu.
        act(cx, window, |window, cx| {
            let button = window.find("action run").bounds();
            let beside = point(button.right() + px(10.), button.center().y);
            window.drag(beside, beside, cx);
        });
        act(cx, window, |window, cx| window.press("down", cx));
        act(cx, window, |window, cx| window.press("enter", cx));
        let chosen = ("run".to_owned(), "on_menu", Value::from("again"));
        assert_eq!(took(&seen), [chosen]);

        // Opening the folder shows what is in it.
        let row = |at: f32| point(px(40.), px(at));
        for offset in [row(12.), row(38.)] {
            act(cx, window, |window, cx| {
                let options = ClickOptions::new().with_offset(offset);
                window.click_with_options("folder", options, cx);
            });
        }
        let selected: Vec<_> = took(&seen).into_iter().map(|e| e.2).collect();
        assert_eq!(selected, [json!("src"), json!("lib")]);

        // A list and a diff with no size of their own still show something.
        act(cx, window, |window, cx| {
            let options = ClickOptions::new().with_offset(point(px(40.), px(12.)));
            window.click_with_options("picks", options, cx);
        });
        let picked: Vec<_> = took(&seen).into_iter().map(|e| e.2).collect();
        assert_eq!(picked, [json!("milk")]);
        let height = cx
            .update_window(window, |_, window, _| {
                window.find("changes").bounds().size.height
            })
            .unwrap();
        assert!(height >= px(100.), "{height:?}");
    }

    #[gpui_kit::test]
    async fn files_dropped_on_a_box_reach_the_plugin(cx: &mut TestAppContext) {
        let mut target = node(
            "trash",
            "div",
            json!({"events": ["on_drop", "on_drop_files"], "children": [
                {"id": "~t", "kind": "text", "props": {"text": "Drop here"}}]}),
        );
        target["style"]["size"] = json!({"width": "300px", "height": "80px"});
        let tree = json!({"id": "~", "kind": "v_flex", "children": [target]});
        let (window, _, seen) = show(cx, tree).await;
        act(cx, window, |window, cx| {
            let position = window.find("trash").bounds().center();
            let paths = gpui_kit::ExternalPaths(vec!["/dropped".into()].into());
            for event in [
                gpui_kit::FileDropEvent::Entered { position, paths },
                gpui_kit::FileDropEvent::Submit { position },
            ] {
                let event = gpui_kit::InputEvent::to_platform_input(event);
                window.dispatch_event(event, cx);
                window.render_frame(cx);
            }
        });
        let dropped = ("trash".to_owned(), "on_drop_files", json!(["/dropped"]));
        assert_eq!(took(&seen), [dropped]);
    }

    #[gpui_kit::test]
    async fn a_questionnaire_reports_its_answers(cx: &mut TestAppContext) {
        use gpui_kit::{Subscription, component::questionnaire::QuestionnaireState};

        let ask = node(
            "ask",
            "questionnaire",
            json!({"events": ["on_submit"], "props": {
            "questions": [{"key": "why", "title": "Why?", "text": true,
                "choices": [{"key": "a", "title": "A"}]}]}}),
        );
        let tree = json!({"id": "~", "kind": "v_flex", "children": [ask]});
        let (window, surface, seen) = show(cx, tree).await;
        act(cx, window, |_, _| {});
        cx.update_window(window, |_, window, cx| {
            let state = surface.update(cx, |surface, _| {
                let held = surface.held["ask"]
                    .state
                    .downcast_ref::<(Entity<QuestionnaireState>, Subscription)>();
                held.unwrap().0.clone()
            });
            state.update(cx, |state, cx| {
                state.activate_choice("why", "a", cx).unwrap();
                state.submit(window, cx)
            });
        })
        .unwrap();
        act(cx, window, |_, _| {});
        let answers = ("ask".to_owned(), "on_submit", json!({"why": ["a"]}));
        assert_eq!(took(&seen), [answers]);
    }

    #[gpui_kit::test]
    async fn collapsible_boxes_and_tabs_report_clicks(cx: &mut TestAppContext) {
        let sized = |mut node: Value| {
            node["style"]["size"] = json!({"width": "300px", "height": "100px"});
            node
        };
        let tree = json!({"id": "~", "kind": "v_flex", "children": [
            {"id": "box", "kind": "v_flex", "menu": [{"id": "x", "title": "x"}],
             "style": {"size": {"width": "300px", "height": "100px"}}, "children": [
                {"id": "folds", "kind": "accordion", "events": ["on_toggle_click"],
                 "children": [{"id": "~a", "kind": "accordion_item",
                               "props": {"title": "Title"}}]}]},
            sized(node("tabs", "v_flex", json!({"menu": [{"id": "x", "title": "x"}], "children": [
                {"id": "bar", "kind": "tab_bar", "events": ["on_click"],
                 "children": [{"id": "~t", "kind": "tab", "props": {"label": "Only"}}]}]}))),
        ]});
        let (window, _, seen) = show(cx, tree).await;
        act(cx, window, |_, _| {});
        for name in ["box", "tabs"] {
            act(cx, window, |window, cx| {
                let options = ClickOptions::new().with_offset(point(px(20.), px(12.)));
                window.click_with_options(name, options, cx);
            });
        }
        assert_eq!(
            took(&seen),
            [
                ("folds".to_owned(), "on_toggle_click", json!([0])),
                ("bar".to_owned(), "on_click", json!(0)),
            ]
        );
    }

    #[gpui_kit::test]
    async fn table_rows_have_a_menu_and_can_be_dragged(cx: &mut TestAppContext) {
        let tree = json!({"id": "~", "kind": "v_flex", "children": [
            {"id": "notes", "kind": "table",
             "style": {"size": {"width": "400px", "height": "200px"}},
             "events": ["on_menu"], "menu": [{"id": "remove", "title": "Remove"}],
             "props": {"columns": ["Name"], "draggable": true,
                       "rows": [{"key": "milk", "cells": ["milk"]}]}},
            node("to", "div", json!({"events": ["on_drop"]})),
        ]});
        let (window, _, seen) = show(cx, tree).await;
        act(cx, window, |_, _| {});
        // Below the header, in the first row.
        let row = point(px(40.), px(48.));
        act(cx, window, |window, cx| {
            let options = ClickOptions::new()
                .with_button(MouseButton::Right)
                .with_offset(row);
            window.click_with_options("notes", options, cx);
        });
        act(cx, window, |window, cx| window.press("down", cx));
        act(cx, window, |window, cx| window.press("enter", cx));
        let chosen = json!({"id": "remove", "row": "milk"});
        assert_eq!(took(&seen), [("notes".to_owned(), "on_menu", chosen)]);

        act(cx, window, |window, cx| {
            let from = window.find("notes").bounds().origin + row;
            let to = window.find("to").bounds().center();
            window.drag(from, to, cx);
        });
        assert_eq!(took(&seen), [("to".to_owned(), "on_drop", "milk".into())]);
    }

    #[gpui_kit::test]
    async fn a_field_keeps_its_text_when_it_is_built_anew(cx: &mut TestAppContext) {
        let form = |placeholder: &str, options: &[&str]| {
            json!({"id": "r", "kind": "v_flex", "children": [
                {"id": "name", "kind": "input", "props": {"placeholder": placeholder}},
                {"id": "tags", "kind": "combobox",
                    "props": {"options": options, "selected": ["a"]}},
            ]})
        };
        let (window, surface, _) = show(cx, form("Name", &["a", "b"])).await;
        act(cx, window, |_, _| {});
        act(cx, window, |window, cx| {
            surface.update(cx, |surface, cx| {
                let state = surface.field_of::<InputMode>("name").unwrap().state.clone();
                state.update(cx, |state, cx| state.set_value("abc", window, cx));
            });
        });
        let tree = serde_json::from_value(form("Your name", &["b", "a"])).unwrap();
        surface.update(cx, |surface, cx| surface.set_tree(tree, cx).unwrap());
        act(cx, window, |_, _| {});
        surface.update(cx, |surface, cx| {
            let field = surface.field_of::<InputMode>("name").unwrap();
            assert_eq!(field.state.read(cx).value(), "abc");
            let tags = surface.held["tags"]
                .state
                .downcast_ref::<(Entity<ComboboxState<Choices>>, Subscription)>()
                .unwrap();
            assert_eq!(tags.0.read(cx).selected_values(), ["a"]);
        });
    }

    #[gpui_kit::test]
    async fn a_folder_stays_as_the_user_left_it_until_the_plugin_says_otherwise(
        cx: &mut TestAppContext,
    ) {
        let form = |title: &str, expanded: bool| {
            json!({"id": "tree", "kind": "tree", "props": {"items": [
                {"key": "folder", "title": title, "expanded": expanded, "children": [
                    {"key": "child", "title": "Child"}]}]}})
        };
        let (window, surface, _) = show(cx, form("1", true)).await;
        act(cx, window, |_, _| {});
        let open = |cx: &mut TestAppContext| {
            surface.read_with(cx, |surface, _| {
                surface.branches["tree"]["folder"].1.is_expanded()
            })
        };
        let send = |cx: &mut TestAppContext, tree: Value| {
            let tree = serde_json::from_value(tree).unwrap();
            surface.update(cx, |surface, cx| surface.set_tree(tree, cx).unwrap());
            act(cx, window, |_, _| {});
        };

        // A clone shares whether it is open, so this closes the folder shown.
        surface.read_with(cx, |surface, _| {
            let folder = surface.branches["tree"]["folder"].1.clone();
            let _ = folder.expanded(false);
        });
        send(cx, form("2", true));
        assert!(!open(cx), "the user closed it");
        send(cx, form("3", false));
        send(cx, form("4", true));
        assert!(open(cx), "the plugin opened it");
    }

    #[gpui_kit::test]
    async fn new_items_keep_what_the_user_opened_and_chose(cx: &mut TestAppContext) {
        let form = |status: &str, first: bool| {
            let mut items = vec![json!({"key": "b", "title": format!("B {status}")})];
            if first {
                items.insert(0, json!({"key": "a", "title": "A"}));
            }
            json!({"id": "r", "kind": "v_flex", "children": [
                {"id": "tree", "kind": "tree", "props": {"items": [
                    {"key": "folder", "title": format!("Folder {status}"), "children": [
                        {"key": "child", "title": "Child"}]}]}},
                {"id": "list", "kind": "list", "props": {"items": items}},
            ]})
        };
        let (window, surface, _) = show(cx, form("stopped", false)).await;
        act(cx, window, |_, _| {});
        let tree = |surface: &Surface| {
            let held = surface.held["tree"]
                .state
                .downcast_ref::<(Entity<TreeState>, Subscription)>();
            held.unwrap().0.clone()
        };
        surface.update(cx, |surface, cx| {
            // Choosing the child opens its folder, as the user does.
            tree(surface).update(cx, |tree, cx| {
                tree.set_selected_item(Some(&TreeItem::new("child", "Child")), cx)
            });
            surface.set_value("list".into(), "b".into(), cx);
        });
        act(cx, window, |_, _| {});
        let next = serde_json::from_value(form("running", true)).unwrap();
        surface.update(cx, |surface, cx| surface.set_tree(next, cx).unwrap());
        act(cx, window, |_, _| {});
        surface.read_with(cx, |surface, cx| {
            let tree = tree(surface);
            let chosen = tree
                .read(cx)
                .selected_item()
                .map(|item| item.id.to_string());
            assert_eq!(chosen.as_deref(), Some("child"), "the folder stays open");
            let list = surface.held["list"]
                .state
                .downcast_ref::<(Entity<ListState<Entries>>, Subscription)>()
                .unwrap()
                .0
                .read(cx);
            let row = list.selected_index().unwrap().row;
            assert_eq!(
                list.delegate().key(row).map(|k| k.to_string()).as_deref(),
                Some("b")
            );
        });
    }
}
