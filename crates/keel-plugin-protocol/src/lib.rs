//! What Keel and a plugin say to each other: one JSON message per line.
//!
//! Within a major version only optional fields and new message, component and
//! property names are added. Unknown ones are ignored.

mod components;

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The version of this protocol, independent of Keel's and of `gpui-kit`'s.
pub const VERSION: &str = "0.2";

/// The surface of the one dialog; every other surface is a page.
pub const DIALOG: &str = "dialog";

/// Longest line either side reads.
pub const MAX_LINE: usize = 8 * 1024 * 1024;

/// Whether the other side's version can be talked to: the major version has to
/// be the same, and below 1.0 the minor one too.
pub fn compatible(version: &str) -> bool {
    let numbers = |version: &str| {
        let mut parts = version.split('.').map(|part| part.parse::<u32>().ok());
        let major = parts.next()??;
        let minor = parts.next().flatten();
        Some((major, if major == 0 { minor } else { None }))
    };
    numbers(version).is_some() && numbers(version) == numbers(VERSION)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToPlugin {
    /// The first message.
    Hello { protocol: String, language: String },
    /// The plugin was accepted; `data` is what it saved last.
    Ready { data: Value },
    /// The answer to the `secret` of this number: the value of a `get` that
    /// found one, the values of a `get_many` by their keys, or why it failed.
    SecretResult {
        request: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Secret>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        values: BTreeMap<String, Secret>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The user asked to stop a task that says it can be.
    CancelTask { id: String },
    /// Keel did not do what the plugin asked; for its author.
    Rejected { what: String, reason: String },
    /// Keel is shown in another language now. The plugin answers with `register`
    /// and everything else again.
    Language { language: String },
    /// One of its commands was chosen.
    Command { command: String },
    /// A page of it is shown for the first time.
    Show { page: String },
    /// Its tab was closed: it need not be drawn until the next `show`.
    Hide { page: String },
    Event {
        surface: String,
        /// The id of the element; empty for `ok` and `cancel` of a dialog.
        node: String,
        name: String,
        #[serde(default)]
        value: Value,
        /// The id of the dialog, for events of one.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        dialog: String,
        /// The version of the tree it happened in.
        #[serde(default)]
        version: u64,
    },
    /// A folder chosen after `pick_folder`.
    Folder { id: String, path: String },
    /// The user folded or unfolded a section of the sidebar, named by its id;
    /// `collapsed` is what it should be now. The plugin keeps it and says so in
    /// its next `update`.
    Section { section: String, collapsed: bool },
    /// The user changed a setting of the plugin: its id and the new value, a
    /// string, a number or a boolean as the setting's kind says.
    Setting { id: String, value: Value },
    #[serde(other)]
    Unknown,
}

/// How a page is marked in the sidebar and its tab, drawn as a colored dot.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Good,
    Warn,
    Bad,
    #[serde(other)]
    Info,
}

/// A part of the sidebar with entries the plugin fills in while it runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Section {
    pub id: String,
    pub title: String,
    /// The name of a Lucide icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Whether the user can fold it; `update` says whether it is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collapsible: bool,
}

impl Section {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            icon: None,
            collapsible: false,
        }
    }

    pub fn icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub fn collapsible(mut self) -> Self {
        self.collapsible = true;
        self
    }
}

/// A page that is always there, or a side of the Overview.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub id: String,
    pub title: String,
}

impl Page {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
        }
    }
}

/// An entry of the command center.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Command {
    pub id: String,
    pub title: String,
    /// Keys that run it, such as `secondary-shift-d`; `secondary` is Cmd on macOS
    /// and Ctrl elsewhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<String>,
}

impl Command {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            shortcut: None,
        }
    }

    pub fn shortcut(mut self, keys: impl Into<String>) -> Self {
        self.shortcut = Some(keys.into());
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    Text,
    Number,
    Flag,
    /// One of a newer protocol, which Keel leaves out.
    #[serde(other)]
    Unknown,
}

/// A setting a plugin adds to Keel's settings page, under its name. Keel keeps
/// nothing: the plugin says what it is in `update`, is told each change and keeps
/// the value (`save`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub id: String,
    pub label: String,
    pub kind: FieldKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Shown in an empty text field, such as what is used without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
}

impl Field {
    fn new(id: impl Into<String>, label: impl Into<String>, kind: FieldKind) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            kind,
            description: None,
            placeholder: None,
            min: None,
            max: None,
        }
    }

    pub fn text(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(id, label, FieldKind::Text)
    }

    pub fn number(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(id, label, FieldKind::Number)
    }

    pub fn flag(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(id, label, FieldKind::Flag)
    }

    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = Some(text.into());
        self
    }

    pub fn description(mut self, text: impl Into<String>) -> Self {
        self.description = Some(text.into());
        self
    }

    pub fn range(mut self, min: f64, max: f64) -> Self {
        self.min = Some(min);
        self.max = Some(max);
        self
    }
}

/// A page listed in a section.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<Tone>,
    /// A short text after the title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// A button after the title; it runs the command of this id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ItemAction>,
}

/// A button of a page in the sidebar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ItemAction {
    /// The name of a Lucide icon.
    pub icon: String,
    /// What it is called for those who cannot see the icon.
    pub label: String,
    /// The id of the command it runs.
    pub command: String,
}

impl Entry {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            tone: None,
            detail: None,
            action: None,
        }
    }

    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = Some(tone);
        self
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn action(
        mut self,
        icon: impl Into<String>,
        label: impl Into<String>,
        command: impl Into<String>,
    ) -> Self {
        self.action = Some(ItemAction {
            icon: icon.into(),
            label: label.into(),
            command: command.into(),
        });
        self
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SectionContent {
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default)]
    pub entries: Vec<Entry>,
}

/// What a fixed page or side of the Overview shows besides its title.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<Tone>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// What changes while a plugin runs. Every part is named by an id of `register`;
/// a part that is not sent stays as it was.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Content {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sections: BTreeMap<String, SectionContent>,
    /// By fixed page or side of the Overview.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub marks: BTreeMap<String, Mark>,
    /// What each setting is now, as a JSON string, number or boolean.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub settings: BTreeMap<String, Value>,
    /// The commands that depend on what there is, all of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commands: Option<Vec<Command>>,
}

/// A value that must not show in logs: serialized as its text, hidden in
/// `Debug` output.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(…)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretOp {
    Get,
    GetMany,
    Set,
    Delete,
}

/// Long work of a plugin, listed by Keel while it runs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// From 0 to 1; without it Keel shows that it works.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<f32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancellable: bool,
}

impl Task {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            ..Self::default()
        }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn progress(mut self, progress: f32) -> Self {
        self.progress = Some(progress);
        self
    }

    /// Keel shows a button that sends `cancel_task`.
    pub fn cancellable(mut self) -> Self {
        self.cancellable = true;
        self
    }
}

/// One line of a context menu; without an id it is a separator.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MenuEntry {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
}

impl MenuEntry {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            disabled: false,
        }
    }

    pub fn separator() -> Self {
        Self::default()
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Success,
    Error,
    #[default]
    #[serde(other)]
    Info,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(
    clippy::large_enum_variant,
    reason = "few at a time, and moved at once"
)]
pub enum FromPlugin {
    /// The answer to `hello`: what the plugin has, whatever it holds right now.
    /// Keel takes only the first one.
    Register {
        protocol: String,
        name: String,
        /// The plugin's own, as its author names it.
        #[serde(default)]
        version: String,
        #[serde(default)]
        sections: Vec<Section>,
        #[serde(default)]
        pages: Vec<Page>,
        /// Sides it adds to the Overview, next to Git. Each is shown like a page
        /// (`show`, `view`, events) under its id, which must not be the id of a
        /// page; `title` is the label of the switch.
        #[serde(default)]
        overview: Vec<Page>,
        /// Settings for Keel's settings page, under the plugin's name.
        #[serde(default)]
        settings: Vec<Field>,
        /// The commands that are always there.
        #[serde(default)]
        commands: Vec<Command>,
    },
    /// What the parts of `register` hold now.
    Update(Content),
    /// The whole tree of a surface.
    View {
        surface: String,
        #[serde(default)]
        title: String,
        /// The label of a dialog's confirming button; none shows no button.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ok: Option<String>,
        /// The id of a dialog; another id is another dialog.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        dialog: String,
        /// The confirming button of a dialog shows that the plugin works.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        busy: bool,
        /// Counts the trees of a surface; events say which one they came from.
        #[serde(default)]
        version: u64,
        tree: Node,
    },
    /// Changes to the tree last sent.
    Patch {
        surface: String,
        patches: Vec<Patch>,
        #[serde(default)]
        version: u64,
    },
    CloseDialog {
        id: String,
    },
    /// Asks Keel to keep a secret of the plugin in the system's keychain.
    /// Keel answers each `request` once.
    Secret {
        request: u64,
        op: SecretOp,
        /// Of every request but `get_many`, which names its `keys`.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        key: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        keys: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Secret>,
    },
    /// Long work: a new id starts a task, a known one says how far it is.
    Task(Task),
    TaskDone {
        id: String,
    },
    /// The plugin has dealt with OK and keeps the dialog.
    DialogAnswered {
        id: String,
    },
    /// Puts a value into the field, list or table with this id on one surface: a
    /// page, a side, or [`DIALOG`]. The `value` or
    /// `selected` of a tree only says what one starts with; this changes what
    /// the user sees of one that is there already.
    SetValue {
        surface: String,
        node: String,
        value: Value,
    },
    /// Replaces the plugin's stored data.
    Save {
        data: Value,
    },
    Notify {
        #[serde(default)]
        level: Level,
        text: String,
    },
    OpenPage {
        page: String,
    },
    /// How many things the plugin keeps running that must be stopped in an
    /// orderly way, such as servers. Keel asks before quitting while it is not 0,
    /// and gives the plugin time to stop them.
    Busy {
        count: u32,
        /// Files or folders the running things belong to; Keel warns before a
        /// change under one of them, such as a pull.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        paths: Vec<String>,
        /// What runs, in a sentence in the user's language, such as "2 servers
        /// are running". Keel shows it when it asks before quitting or before
        /// a change under `paths`; without one it says something generic.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    /// Opens an `http` or `https` address in the browser.
    OpenUrl {
        url: String,
    },
    /// Puts text on the clipboard.
    Copy {
        text: String,
    },
    /// Asks the user for folders; each one chosen comes back as `folder`.
    PickFolder {
        id: String,
    },
    /// Opens the tab of a repository Keel lists.
    OpenRepo {
        path: String,
    },
    #[serde(other)]
    Unknown,
}

/// One element of a tree.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub props: Map<String, Value>,
    /// In the JSON form of GPUI's `StyleRefinement`.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub style: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub hover: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub active: Map<String, Value>,
    /// The names of the events the plugin wants.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<String>,
    /// The context menu.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub menu: Vec<MenuEntry>,
    /// What is dropped elsewhere when this is dragged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drag: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Node>,
}

impl Node {
    pub fn text(&self, name: &str) -> Option<&str> {
        self.props.get(name)?.as_str()
    }

    pub fn flag(&self, name: &str) -> bool {
        self.props.get(name).and_then(Value::as_bool) == Some(true)
    }

    pub fn number(&self, name: &str) -> Option<f64> {
        self.props.get(name)?.as_f64()
    }

    pub fn wants(&self, event: &str) -> bool {
        self.events.iter().any(|name| name == event)
    }

    /// The node without its children.
    fn shallow(&self) -> Node {
        Node {
            id: self.id.clone(),
            kind: self.kind.clone(),
            props: self.props.clone(),
            style: self.style.clone(),
            hover: self.hover.clone(),
            active: self.active.clone(),
            events: self.events.clone(),
            menu: self.menu.clone(),
            drag: self.drag.clone(),
            children: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Patch {
    /// New properties for a node; its children stay.
    Update { node: Node },
    /// A new subtree in place of the node `id`.
    Replace { id: String, node: Node },
}

/// What turns `old` into `new`.
// shortcut: a list whose ids changed is sent whole; add insert and remove
// patches when a plugin's long lists make that slow.
pub fn diff(old: &Node, new: &Node) -> Vec<Patch> {
    let mut patches = Vec::new();
    compare(old, new, &mut patches);
    patches
}

fn compare(old: &Node, new: &Node, patches: &mut Vec<Patch>) {
    let same_shape = old.id == new.id
        && old.kind == new.kind
        && old.children.len() == new.children.len()
        && old
            .children
            .iter()
            .zip(&new.children)
            .all(|(a, b)| a.id == b.id);
    if !same_shape {
        patches.push(Patch::Replace {
            id: old.id.clone(),
            node: new.clone(),
        });
        return;
    }
    if old.shallow() != new.shallow() {
        patches.push(Patch::Update {
            node: new.shallow(),
        });
    }
    for (old, new) in old.children.iter().zip(&new.children) {
        compare(old, new, patches);
    }
}

/// Levels a tree may have, its root being the first. A `view` deeper than about
/// 62 cannot be parsed at all, so the limit is below that and can be named.
pub const MAX_DEPTH: usize = 60;

/// How many entries of a list, of one level of a tree or of other `items` are
/// shown; Keel says when it cuts one.
pub const MAX_ITEMS: usize = 10_000;

/// Characters of a title, detail or toast that are shown; Keel says when it
/// cuts one.
pub const MAX_TEXT: usize = 1_000;

/// Elements a tree may have: Keel draws every one of them.
pub const MAX_NODES: usize = 10_000;

/// Why a tree is not taken.
#[derive(Debug, Clone, PartialEq)]
pub enum TreeError {
    NoSuchNode(String),
    TooDeep,
    TooLarge,
}

/// Whether the tree is within the limits.
pub fn check(tree: &Node) -> Result<(), TreeError> {
    fn measure(node: &Node, depth: usize, nodes: &mut usize) -> Result<(), TreeError> {
        count(depth, nodes)?;
        node.children
            .iter()
            .try_for_each(|child| measure(child, depth + 1, nodes))
    }
    measure(tree, 1, &mut 0)
}

fn count(depth: usize, nodes: &mut usize) -> Result<(), TreeError> {
    *nodes += 1;
    if depth > MAX_DEPTH {
        Err(TreeError::TooDeep)
    } else if *nodes > MAX_NODES {
        Err(TreeError::TooLarge)
    } else {
        Ok(())
    }
}

/// The patches still to apply, found by the id of the node each is for. A patch
/// is large, so they stay where they are and only their places are grouped.
struct Waiting {
    patches: Vec<Option<Patch>>,
    by_id: HashMap<String, Places>,
}

/// Almost every node has one patch, which then needs no list of its own.
enum Places {
    One(usize),
    Many(Vec<usize>),
}

impl Waiting {
    fn new(patches: Vec<Patch>) -> Self {
        let mut by_id = HashMap::<String, Places>::with_capacity(patches.len());
        for (at, patch) in patches.iter().enumerate() {
            let id = match patch {
                Patch::Update { node } => &node.id,
                Patch::Replace { id, .. } => id,
            };
            match by_id.get_mut(id) {
                None => drop(by_id.insert(id.clone(), Places::One(at))),
                Some(places @ Places::One(_)) => {
                    if let Places::One(first) = *places {
                        *places = Places::Many(vec![first, at]);
                    }
                }
                Some(Places::Many(places)) => places.push(at),
            }
        }
        Self {
            patches: patches.into_iter().map(Some).collect(),
            by_id,
        }
    }

    fn apply_to(&mut self, node: &mut Node) {
        // A replacement may have another id, which may have patches of its own.
        while let Some(places) = self.by_id.remove(&node.id) {
            let places = match places {
                Places::One(at) => &[at][..],
                Places::Many(ref places) => places,
            };
            for &at in places {
                match self.patches.get_mut(at).and_then(Option::take) {
                    Some(Patch::Update { node: mut new }) => {
                        new.children = std::mem::take(&mut node.children);
                        *node = new;
                    }
                    Some(Patch::Replace { node: new, .. }) => *node = new,
                    None => {}
                }
            }
        }
    }
}

/// Applies the patches in one pass over the tree. After an error the tree is not
/// to be trusted.
pub fn apply(tree: &mut Node, patches: Vec<Patch>) -> Result<(), TreeError> {
    let mut waiting = Waiting::new(patches);
    visit(tree, &mut waiting, 1, &mut 0)?;
    match waiting.by_id.into_keys().next() {
        Some(id) => Err(TreeError::NoSuchNode(id)),
        None => Ok(()),
    }
}

// The limits are checked on the way down, so that replacements inside
// replacements cannot grow a tree the recursion does not survive.
fn visit(
    node: &mut Node,
    waiting: &mut Waiting,
    depth: usize,
    nodes: &mut usize,
) -> Result<(), TreeError> {
    waiting.apply_to(node);
    count(depth, nodes)?;
    node.children
        .iter_mut()
        .try_for_each(|child| visit(child, waiting, depth + 1, nodes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_hides_secrets() {
        let asked = FromPlugin::Secret {
            request: 1,
            op: SecretOp::Set,
            key: "token".into(),
            keys: Vec::new(),
            value: Some(Secret("hunter2".into())),
        };
        let answered = ToPlugin::SecretResult {
            request: 1,
            values: BTreeMap::new(),
            value: Some(Secret("hunter2".into())),
            error: None,
        };
        let shown = format!("{asked:?} {answered:?}");
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(shown.contains("token"));
    }
    use serde_json::json;

    fn node(id: &str, label: &str, children: Vec<Node>) -> Node {
        let mut node = Node {
            id: id.into(),
            kind: "div".into(),
            children,
            ..Node::default()
        };
        node.props.insert("text".into(), label.into());
        node
    }

    /// A tree `levels` deep, with the ids `n{first}` downwards.
    fn chain(first: usize, levels: usize) -> Node {
        let mut tree = node(&format!("n{}", first + levels - 1), "", vec![]);
        for at in (first..first + levels - 1).rev() {
            tree = node(&format!("n{at}"), "", vec![tree]);
        }
        tree
    }

    fn wide(children: usize) -> Node {
        let children = (0..children).map(|at| node(&at.to_string(), "", vec![]));
        node("r", "", children.collect())
    }

    #[test]
    fn refuses_a_tree_that_is_too_deep_or_too_large() {
        assert_eq!(check(&chain(0, MAX_DEPTH)), Ok(()));
        assert_eq!(check(&chain(0, MAX_DEPTH + 1)), Err(TreeError::TooDeep));
        assert_eq!(check(&wide(MAX_NODES - 1)), Ok(()));
        assert_eq!(check(&wide(MAX_NODES)), Err(TreeError::TooLarge));
    }

    #[test]
    fn a_replacement_inside_a_replacement_ends_at_the_limit() {
        let mut tree = chain(0, 1);
        let patches = (0..10_000)
            .map(|at| Patch::Replace {
                id: format!("n{}", at * 49),
                node: chain(at * 49, 50),
            })
            .collect();
        assert_eq!(apply(&mut tree, patches), Err(TreeError::TooDeep));
    }

    #[test]
    fn a_patch_for_a_missing_node_is_an_error() {
        let patch = Patch::Replace {
            id: "nope".into(),
            node: chain(0, 1),
        };
        let missing = Err(TreeError::NoSuchNode("nope".into()));
        assert_eq!(apply(&mut chain(0, 2), vec![patch]), missing);
    }

    #[test]
    fn a_tree_at_the_depth_limit_can_be_sent() {
        let view = FromPlugin::View {
            surface: "s".into(),
            title: String::new(),
            ok: None,
            dialog: String::new(),
            busy: false,
            version: 1,
            tree: chain(0, MAX_DEPTH),
        };
        let patch = FromPlugin::Patch {
            surface: "s".into(),
            patches: vec![Patch::Replace {
                id: "n0".into(),
                node: chain(0, MAX_DEPTH),
            }],
            version: 2,
        };
        for message in [view, patch] {
            let line = serde_json::to_string(&message).unwrap();
            assert_eq!(serde_json::from_str::<FromPlugin>(&line).unwrap(), message);
        }
    }

    #[test]
    #[ignore = "timing; run with --release"]
    fn patches_every_node_of_a_full_tree_within_a_frame() {
        let mut tree = wide(MAX_NODES - 1);
        let patches = (0..MAX_NODES - 1)
            .map(|at| Patch::Update {
                node: node(&at.to_string(), "new", vec![]),
            })
            .collect();
        let since = std::time::Instant::now();
        assert_eq!(apply(&mut tree, patches), Ok(()));
        let taken = since.elapsed();
        assert!(taken.as_millis() < 16, "{taken:?}");
    }

    #[test]
    fn patches_turn_the_old_tree_into_the_new_one() {
        let old = node(
            "r",
            "a",
            vec![node("x", "b", vec![]), node("y", "c", vec![])],
        );
        for new in [
            old.clone(),
            node(
                "r",
                "a",
                vec![node("x", "B", vec![]), node("y", "c", vec![])],
            ),
            node("r", "A", vec![node("y", "c", vec![])]),
            node("other", "a", vec![]),
        ] {
            let patches = diff(&old, &new);
            assert_eq!(patches.is_empty(), old == new);
            let mut tree = old.clone();
            assert_eq!(apply(&mut tree, patches), Ok(()));
            assert_eq!(tree, new);
        }
        let mut tree = old.clone();
        let update = Patch::Update {
            node: node("gone", "", vec![]),
        };
        assert!(apply(&mut tree, vec![update]).is_err());
    }

    #[test]
    fn an_update_says_only_what_it_changes() {
        let line = json!({"type": "update", "sections": {"s": {"collapsed": true,
            "entries": [{"id": "e", "title": "E", "tone": "loud"}]}}});
        let FromPlugin::Update(content) = serde_json::from_value(line).unwrap() else {
            panic!("not an update");
        };
        let section = &content.sections["s"];
        assert!(section.collapsed);
        // A tone of a newer protocol is still a mark.
        assert_eq!(section.entries[0].tone, Some(Tone::Info));
        let empty = serde_json::to_value(FromPlugin::Update(Content::default())).unwrap();
        assert_eq!(empty, json!({"type": "update"}));
    }

    #[test]
    fn below_1_0_each_minor_version_stands_alone() {
        assert!(compatible("0.2") && !compatible("0.1") && !compatible("1.2"));
        assert!(!compatible("x"));
    }

    /// Or its user would see an unreadable line instead of "rebuild it".
    #[test]
    fn a_register_of_protocol_0_1_still_parses() {
        let old = r#"{"type":"register","protocol":"0.1","name":"Old",
            "pages":[{"id":"a","title":"A","section":"s","tone":"good"}],
            "settings":[{"id":"x","label":"X","kind":"text","value":""}]}"#;
        let parsed: FromPlugin = serde_json::from_str(old).unwrap();
        assert!(
            matches!(&parsed, FromPlugin::Register { protocol, .. } if protocol == "0.1"),
            "{parsed:?}"
        );
    }

    /// The tag of a release says which protocol it has.
    #[test]
    fn the_package_has_the_version_of_the_protocol() {
        assert!(env!("CARGO_PKG_VERSION").starts_with(&format!("{VERSION}.")));
    }

    #[test]
    fn what_a_newer_minor_version_adds_is_ignored() {
        let message: FromPlugin =
            serde_json::from_value(json!({"type": "something_new", "a": 1})).unwrap();
        assert_eq!(message, FromPlugin::Unknown);
        let message: FromPlugin = serde_json::from_value(
            json!({"type": "notify", "level": "loud", "text": "hi", "extra": true}),
        )
        .unwrap();
        assert!(matches!(
            message,
            FromPlugin::Notify {
                level: Level::Info,
                ..
            }
        ));
        assert!(compatible("0.2.9") && !compatible("0"));
    }
}
