//! The plugins the user added: starting them, what they add to the window, and
//! their page in the settings.

mod contents;
#[cfg(test)]
#[path = "../../../keel-plugin-sdk/examples/demo.rs"]
mod demo;
pub(super) mod menus;
mod secrets;
mod surface;
mod tasks;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::setting::{SettingField, SettingGroup, SettingItem, SettingPage};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use keel_plugin_protocol::{
    Command as PluginCommand, Content, DIALOG, Entry, Field, FieldKind, FromPlugin, Level,
    MAX_DEPTH, MAX_ITEMS, MAX_NODES, MAX_TEXT, Node, Page, Patch, Section, Task as PluginTask,
    ToPlugin, TreeError, VERSION, compatible,
};
use rust_i18n::t;
use serde_json::{Map, Value};

use self::contents::{MAX_LISTED, cut, cut_content, shorten, shorten_content};
use self::secrets::Asked;
pub(super) use self::surface::lucide;
use self::surface::{Surface, SurfaceEvent, dialog_button};
use self::tasks::{OPEN_TASKS, PROGRESS_EVERY, Taken, Tasks};
use super::Keel;
use super::modal::{action, frame};
use super::style::{Lucide, Tone, nothing, panel, waiting};
use crate::config::{PluginEntry, PluginSource, Tab};
use crate::plugin::{self, Output, Process};

/// How long a plugin has to say who it is.
const HELLO: Duration = Duration::from_secs(10);

/// A plugin that saves often is written to disk this seldom.
const SAVE_EVERY: Duration = Duration::from_secs(1);

/// How many toasts a plugin may show in `TOAST_SPAN`.
/// A section of the sidebar with what a plugin lists in it.
pub(super) struct SidebarSection {
    pub plugin: String,
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    /// `None`: the plugin does not let the user fold it.
    pub collapsed: Option<bool>,
    pub pages: Vec<(Entry, Tab)>,
}

/// An address a plugin opens, at most this often.
const URL_EVERY: Duration = Duration::from_secs(1);

/// A page or repository a plugin opens, at most this often.
const OPEN_EVERY: Duration = Duration::from_secs(1);

/// What a plugin's updates change is drawn at most this often.
const SHOW_EVERY: Duration = Duration::from_millis(100);

/// Text a plugin puts on the clipboard, at most.
const MAX_COPY: usize = 8 * 1024 * 1024;

const TOASTS: usize = 5;
const TOAST_SPAN: Duration = Duration::from_secs(10);

/// How often a plugin is told in `TOAST_SPAN` that something was refused: more
/// would fill the pipe to one that does not read them.
const REJECTIONS: usize = 20;

/// A surface whose patches do not fit is asked for again at most this often.
const RESYNC_EVERY: Duration = Duration::from_secs(1);

type Shown = (Entity<Surface>, Subscription);

struct PluginDialog {
    id: String,
    title: String,
    /// The plugin says that it works.
    busy: bool,
    ok: Option<String>,
    surface: Shown,
    /// OK was pressed and the plugin has not answered.
    waiting: bool,
}

#[derive(Default)]
pub(super) struct Loaded {
    /// Empty until it has said who it is.
    name: String,
    // What it registered, once.
    sections: Vec<Section>,
    pages: Vec<Page>,
    overview: Vec<Page>,
    settings: Vec<Field>,
    commands: Vec<PluginCommand>,
    /// What its updates have filled that with, as far as it is shown.
    content: Content,
    /// The newest of what is not shown yet.
    held: Content,
    /// The language has changed: how often it may say once more what it has.
    may_register: u32,
    /// Runs while updates are being held back.
    showing: Option<Task<()>>,
    process: Option<Process>,
    surfaces: HashMap<String, Shown>,
    dialog: Option<PluginDialog>,
    error: Option<String>,
    /// Reads what it says; dropped with the run it belongs to.
    reading: Option<Task<()>>,
    /// Gives up if it does not say who it is; dropped with its run too.
    hello: Option<Task<()>>,
    /// The newest data it asked to save, until it is written.
    pending_save: Option<Value>,
    saver: Option<Task<()>>,
    /// The start of the span its toasts are counted in, and how many it had.
    toasted: Option<(Instant, usize)>,
    /// The same for what it was told was refused.
    rejected: Option<(Instant, usize)>,
    tasks: Tasks,
    /// Tells this run from a later one.
    run: Rc<()>,
    /// How many of its requests to the keychain are not answered.
    asking: usize,
    /// When each of its surfaces was last asked for again.
    resynced: HashMap<String, Instant>,
    /// The surfaces that are asked for again in a moment.
    resyncing: HashMap<String, Task<()>>,
    /// It has been told that not all its pages are in the sidebar.
    told_of_sidebar: bool,
    /// Runs while progress is being held back.
    releasing: Option<Task<()>>,
    /// Shortcuts already reported as unusable, so that each is said once.
    refused: Vec<String>,
    /// What it keeps running, as it said last, and what that belongs to.
    busy: u32,
    busy_paths: Vec<PathBuf>,
    busy_message: Option<String>,
    /// When it last opened an address: they are not for flooding.
    opened_url: Option<Instant>,
    /// The same for the tabs it opens: they take the window over.
    opened_page: Option<Instant>,
    /// A folder picker it asked for is open.
    picking: bool,
}

impl Loaded {
    fn may_open(&mut self) -> bool {
        let now = Instant::now();
        let may = self
            .opened_page
            .is_none_or(|last| now.duration_since(last) >= OPEN_EVERY);
        if may {
            self.opened_page = Some(now);
        }
        may
    }

    pub(super) fn has_settings(&self) -> bool {
        self.process.is_some() && !self.settings.is_empty()
    }

    pub(super) fn settings(&self) -> &[Field] {
        &self.settings
    }

    pub(super) fn display_name(&self, id: &str) -> String {
        if self.name.is_empty() {
            id.to_owned()
        } else {
            self.name.clone()
        }
    }

    /// Ends a run that cannot go on: nothing of it stays open or counted.
    fn halt(&mut self) {
        self.process = None;
        self.reading = None;
        self.surfaces.clear();
        self.dialog = None;
        self.busy = 0;
        self.busy_paths.clear();
        self.busy_message = None;
        self.tasks = Tasks::default();
    }

    fn may_toast(&mut self) -> bool {
        within(&mut self.toasted, TOASTS)
    }
}

/// Counts one more in the span that runs, or the first of a new one.
fn within(counted: &mut Option<(Instant, usize)>, limit: usize) -> bool {
    let now = Instant::now();
    match counted {
        Some((since, count)) if now.duration_since(*since) < TOAST_SPAN => {
            *count += 1;
            *count <= limit
        }
        _ => {
            *counted = Some((now, 1));
            true
        }
    }
}

/// The first element of a tree with a style that cannot be read.
fn unreadable_style(node: &Node) -> Option<&str> {
    let readable = |map: &Map<String, Value>| {
        map.is_empty()
            || serde_json::from_value::<StyleRefinement>(Value::Object(map.clone())).is_ok()
    };
    if [&node.style, &node.hover, &node.active]
        .into_iter()
        .all(readable)
    {
        node.children.iter().find_map(unreadable_style)
    } else {
        Some(&node.id)
    }
}

/// The first element with a list that is longer than is shown.
fn cut_items(node: &Node) -> Option<&str> {
    fn long(list: &Value) -> bool {
        list.as_array().is_some_and(|list| {
            list.len() > MAX_ITEMS || list.iter().any(|item| long(&item["children"]))
        })
    }
    let lists = ["items", "questions"];
    if lists
        .iter()
        .any(|name| node.props.get(*name).is_some_and(long))
    {
        Some(&node.id)
    } else {
        node.children.iter().find_map(cut_items)
    }
}

/// How many pages of one plugin the sidebar draws, fixed ones and entries.
const MAX_SIDEBAR: usize = 25;

fn too_many() -> String {
    format!("at most {MAX_LISTED} of each are kept")
}

fn too_wordy() -> String {
    format!("only the first {MAX_TEXT} characters of a text are shown")
}

impl Keel {
    /// Tells a plugin that what it asked for was not done, for its author.
    fn reject(&mut self, id: &str, what: &str, reason: impl Into<String>, cx: &mut Context<Self>) {
        let Some(loaded) = self.plugins.get_mut(id) else {
            return;
        };
        if within(&mut loaded.rejected, REJECTIONS) {
            let message = ToPlugin::Rejected {
                what: what.to_owned(),
                reason: reason.into(),
            };
            self.plugin_send(id, message, cx);
        }
    }

    /// The parts of a tree that will not show as meant.
    /// A surface shows why it took no tree; the plugin is told too.
    fn reject_tree(&mut self, id: &str, taken: Result<(), TreeError>, cx: &mut Context<Self>) {
        let reason = match taken {
            Ok(()) => return,
            Err(TreeError::TooDeep) => format!("more than {MAX_DEPTH} levels"),
            Err(_) => format!("more than {MAX_NODES} elements"),
        };
        self.reject(id, "view", reason, cx);
    }

    fn check_trees<'a>(
        &mut self,
        id: &str,
        trees: impl Iterator<Item = &'a Node> + Clone,
        cx: &mut Context<Self>,
    ) {
        if let Some(node) = trees.clone().find_map(cut_items) {
            let reason = format!("only {MAX_ITEMS} items of \"{node}\" are shown");
            self.reject(id, "items", reason, cx);
        }
        let mut trees = trees;
        if let Some(node) = trees.find_map(unreadable_style) {
            let reason = format!("a style of \"{node}\" cannot be read");
            self.reject(id, "style", reason, cx);
        }
    }

    pub(super) fn start_plugins(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = self
            .config
            .plugins
            .iter()
            .filter(|entry| entry.enabled)
            .map(|entry| entry.id.clone())
            .collect();
        for id in ids {
            self.start_plugin(&id, cx);
        }
    }

    fn start_plugin(&mut self, id: &str, cx: &mut Context<Self>) {
        // Its secrets are being deleted: a run would write new ones.
        if self.forgetting.contains(id) {
            return;
        }
        // What the run before asked to save is not lost to this one.
        self.flush_save(id);
        let Some(entry) = self.config.plugins.iter().find(|entry| entry.id == id) else {
            return;
        };
        let Some(setup) = &self.setup else { return };
        let mut command = Command::new(&entry.program);
        if let Some(folder) = entry.program.parent() {
            command.current_dir(folder);
        }
        let mut loaded = Loaded::default();
        match Process::start(command, &setup.env) {
            Err(error) => {
                loaded.error = Some(t!("plugin_start_failed", error = error).into());
            }
            Ok((process, outputs)) => {
                process.send(ToPlugin::Hello {
                    protocol: VERSION.into(),
                    language: rust_i18n::locale().to_string(),
                });
                loaded.process = Some(process);
                let id = id.to_owned();
                loaded.reading = Some(cx.spawn(async move |this, cx| {
                    let timer = cx.background_executor().clone();
                    let handle = |output| {
                        this.update(cx, |this, cx| this.plugin_output(&id, output, cx))
                            .is_ok()
                    };
                    let pause = || timer.timer(Duration::from_millis(1));
                    plugin::drain(outputs, plugin::SLICE, handle, pause).await;
                }));
            }
        }
        let waited = id.to_owned();
        loaded.hello = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HELLO).await;
            this.update(cx, |this, cx| {
                if let Some(loaded) = this.plugins.get_mut(&waited)
                    && loaded.name.is_empty()
                    && loaded.process.is_some()
                {
                    loaded.process = None;
                    loaded.reading = None;
                    loaded.error = Some(t!("plugin_no_answer").into());
                    cx.notify();
                }
            })
            .ok();
        }));
        self.plugins.insert(id.to_owned(), loaded);
        cx.notify();
    }

    fn stop_plugin(&mut self, id: &str, cx: &mut Context<Self>) {
        self.flush_save(id);
        self.plugins.remove(id);
        self.set_menus(cx);
        cx.notify();
    }

    /// The dot of a tab.
    pub(super) fn tab_health(&self, tab: &Tab, _cx: &App) -> Option<Tone> {
        match tab {
            Tab::Plugin { plugin, page } => self.plugin_tone(plugin, page),
            _ => None,
        }
    }

    /// Quits after the plugins have stopped what they run, which `on_app_quit`
    /// waits for.
    fn quit_with_plugins(&mut self, cx: &mut Context<Self>) {
        self.quitting = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            // After a frame, so that the dialog says what is going on.
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            this.update(cx, |_, cx| cx.quit())
        })
        .detach();
    }

    pub(super) fn quit_dialog(&self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let quitting = self.quitting;
        let messages = self.busy_messages();
        let text = if quitting {
            t!("stopping_servers").to_string()
        } else if messages.is_empty() {
            t!("quit_servers", n = self.busy_plugins()).to_string()
        } else {
            format!("{}\n{}", messages.join("\n"), t!("quit_stop_ask"))
        };
        let stay = |this: &mut Self, cx: &mut Context<Self>| {
            if !this.quitting {
                this.quit_asked = false;
                cx.notify();
            }
        };
        let actions = vec![
            action(
                Button::new("quit-cancel").label(t!("cancel").to_string()),
                quitting,
                move |this, _, cx| stay(this, cx),
                cx,
            ),
            action(
                Button::new("quit-stop")
                    .primary()
                    .label(t!("stop_and_quit").to_string()),
                quitting,
                |this: &mut Self, _, cx| this.quit_with_plugins(cx),
                cx,
            ),
        ];
        frame(dialog, t!("quit_title").into(), text, actions, stay, cx)
            .w(px(440.))
            .close_button(!quitting)
    }

    /// What the plugins that run something say about it, for a question.
    pub(super) fn busy_messages(&self) -> Vec<String> {
        self.plugins
            .values()
            .filter(|loaded| loaded.busy > 0)
            .filter_map(|loaded| loaded.busy_message.clone())
            .collect()
    }

    /// The projects plugins run servers from, which a pull may change under them.
    pub(super) fn busy_plugin_paths(&self) -> Vec<PathBuf> {
        self.plugins
            .values()
            .flat_map(|loaded| loaded.busy_paths.iter().cloned())
            .collect()
    }

    /// The colour a page asked for.
    pub(super) fn plugin_tone(&self, id: &str, page: &str) -> Option<Tone> {
        self.plugins.get(id)?.tone(page)
    }

    /// Fixed pages, and the sections with what the plugins list in them.
    pub(super) fn plugin_sidebar(&self) -> (Vec<(String, Tab)>, Vec<SidebarSection>) {
        let (mut plain, mut sections) = (Vec::new(), Vec::new());
        let mut plugins: Vec<_> = self.plugins.iter().collect();
        plugins.sort_by_key(|(id, _)| *id);
        for (id, loaded) in plugins {
            let tab = |page: &str| Tab::Plugin {
                plugin: id.clone(),
                page: page.to_owned(),
            };
            let fixed = loaded.pages.iter().take(MAX_SIDEBAR);
            plain.extend(fixed.map(|page| (page.title.clone(), tab(&page.id))));
            // The pages past these stay openable, from the plugin's own pages.
            let mut room = MAX_SIDEBAR.saturating_sub(loaded.pages.len());
            for section in &loaded.sections {
                let Some(content) = loaded.content.sections.get(&section.id) else {
                    continue;
                };
                // Its heading stays, also when there is no room below it.
                if content.entries.is_empty() {
                    continue;
                }
                let drawn: Vec<_> = content.entries.iter().take(room).collect();
                // What is folded away leaves its room to what follows.
                if !(section.collapsible && content.collapsed) {
                    room -= drawn.len();
                }
                sections.push(SidebarSection {
                    plugin: id.clone(),
                    id: section.id.clone(),
                    name: section.title.clone(),
                    icon: section.icon.clone(),
                    collapsed: section.collapsible.then_some(content.collapsed),
                    pages: drawn
                        .into_iter()
                        .map(|entry| (entry.clone(), tab(&entry.id)))
                        .collect(),
                });
            }
        }
        (plain, sections)
    }

    /// Tells a plugin that one of its sections was folded or unfolded. It keeps
    /// that and says so in its next update.
    pub(super) fn plugin_fold(
        &mut self,
        id: &str,
        section: &str,
        collapsed: bool,
        cx: &mut Context<Self>,
    ) {
        let message = ToPlugin::Section {
            section: section.to_owned(),
            collapsed,
        };
        self.plugin_send(id, message, cx);
    }

    /// Draws what a plugin's updates brought, and holds back what follows for a
    /// while.
    fn show_content(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(loaded) = self.plugins.get_mut(id) else {
            return;
        };
        let mut content = std::mem::take(&mut loaded.held);
        if content == Content::default() {
            loaded.showing = None;
            return;
        }
        let unusable = match &mut content.commands {
            Some(commands) => loaded.drop_unusable(commands, cx),
            None => Vec::new(),
        };
        let shown = loaded.apply(content);
        // Said once: a long list stays long with every update.
        let long = loaded.titles().count() > MAX_SIDEBAR
            && !std::mem::replace(&mut loaded.told_of_sidebar, true);
        let waited = id.to_owned();
        loaded.showing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SHOW_EVERY).await;
            this.update(cx, |this, cx| this.show_content(&waited, cx))
                .ok();
        }));
        if shown.cut {
            self.reject(id, "update", too_many(), cx);
        }
        if long {
            let reason = format!(
                "the sidebar shows {MAX_SIDEBAR} pages of a plugin; \
                 list the others on a page of it"
            );
            self.reject(id, "sidebar", reason, cx);
        }
        for entry in shown.clashing {
            let reason = format!("the id \"{entry}\" is taken");
            self.reject(id, "update", reason, cx);
        }
        for name in shown.undeclared {
            self.reject(id, "update", format!("\"{name}\" was not registered"), cx);
        }
        for text in unusable {
            self.plugin_error(id, text);
        }
        if shown.menus {
            self.set_menus(cx);
        }
        cx.notify();
    }

    pub(super) fn plugin_value(&self, id: &str, setting: &str) -> Value {
        let loaded = self.plugins.get(id);
        let value = loaded.and_then(|loaded| loaded.content.settings.get(setting));
        value.cloned().unwrap_or_default()
    }

    /// The user changed a setting of a plugin: it keeps the value, and Keel shows
    /// it at once without waiting for the next update.
    pub(super) fn plugin_setting(
        &mut self,
        id: &str,
        setting: &str,
        value: Value,
        cx: &mut Context<Self>,
    ) {
        if let Some(loaded) = self.plugins.get_mut(id) {
            loaded
                .content
                .settings
                .insert(setting.to_owned(), value.clone());
        }
        let message = ToPlugin::Setting {
            id: setting.to_owned(),
            value,
        };
        self.plugin_send(id, message, cx);
    }

    /// How many things plugins keep running, which quitting has to stop first.
    pub(super) fn busy_plugins(&self) -> usize {
        self.plugins
            .values()
            .map(|loaded| loaded.busy as usize)
            .sum()
    }

    /// Also waits for them to be gone, for quitting.
    pub(super) fn stop_plugins_now(&mut self) {
        let ids: Vec<String> = self.plugins.keys().cloned().collect();
        for id in ids {
            self.flush_save(&id);
        }
        for loaded in self.plugins.values_mut() {
            if let Some(process) = &mut loaded.process {
                process.stop_now();
            }
        }
        // What the plugins asked to keep is written before Keel is gone.
        if let Some(setup) = &self.setup {
            setup.secrets.run_queued();
        }
    }

    /// Writes what the plugin asked to save and has not been written yet.
    fn flush_save(&mut self, id: &str) {
        let Some(loaded) = self.plugins.get_mut(id) else {
            return;
        };
        loaded.saver = None;
        let Some(data) = loaded.pending_save.take() else {
            return;
        };
        let saved = match &self.config_path {
            Some(config) => plugin::save_data(config, id, &data),
            None => Err(t!("plugin_no_config").into()),
        };
        if let Err(error) = saved {
            self.plugin_error(id, t!("plugin_save_failed", error = error).into());
        }
    }

    fn plugin_name(&self, id: &str) -> String {
        match self.plugins.get(id) {
            Some(loaded) if !loaded.name.is_empty() => loaded.name.clone(),
            _ => id.to_owned(),
        }
    }

    fn plugin_error(&mut self, id: &str, text: String) {
        let name = self.plugin_name(id);
        self.toasts.push(Notification::error(text).title(name));
    }

    fn plugin_output(&mut self, id: &str, output: Output, cx: &mut Context<Self>) {
        let Some(loaded) = self.plugins.get_mut(id) else {
            return;
        };
        // Stopped by Keel, which has said why.
        if loaded.process.is_none() {
            return;
        }
        match output {
            Output::Unreadable => {
                loaded.error = Some(t!("plugin_unreadable").into());
            }
            Output::Broken => {
                loaded.halt();
                let text: String = t!("plugin_broken").into();
                loaded.error = Some(text.clone());
                self.plugin_error(id, text);
                self.set_menus(cx);
            }
            Output::Exited(complaints) => {
                self.flush_save(id);
                let Some(loaded) = self.plugins.get_mut(id) else {
                    return;
                };
                loaded.halt();
                let text: String = t!("plugin_exited", output = complaints).into();
                loaded.error = Some(text.clone());
                self.plugin_error(id, text);
                self.set_menus(cx);
            }
            Output::Message(message, _permit) => {
                // One bad line does not stay on a plugin that goes on working.
                if loaded.error.as_deref() == Some(&*t!("plugin_unreadable")) {
                    loaded.error = None;
                }
                self.plugin_message(id, message, cx);
            }
        }
        cx.notify();
    }

    fn plugin_message(&mut self, id: &str, message: FromPlugin, cx: &mut Context<Self>) {
        let Some(loaded) = self.plugins.get_mut(id) else {
            return;
        };
        let registered = matches!(message, FromPlugin::Register { .. });
        // One register, another after a change of language, and nothing before
        // the first.
        let wanted = loaded.name.is_empty() || loaded.may_register > 0;
        if (registered && !wanted) || (!registered && loaded.name.is_empty()) {
            return;
        }
        let mut unusable = Vec::new();
        match &message {
            FromPlugin::View { tree, .. } => self.check_trees(id, std::iter::once(tree), cx),
            FromPlugin::Patch { patches, .. } => {
                let nodes = patches.iter().map(|patch| match patch {
                    Patch::Update { node } | Patch::Replace { node, .. } => node,
                });
                self.check_trees(id, nodes, cx);
            }
            _ => {}
        }
        let Some(loaded) = self.plugins.get_mut(id) else {
            return;
        };
        match message {
            FromPlugin::Register {
                protocol,
                name,
                mut sections,
                mut pages,
                mut overview,
                mut settings,
                mut commands,
                ..
            } => {
                if !compatible(&protocol) {
                    loaded.process = None;
                    loaded.reading = None;
                    let text: String =
                        t!("plugin_version", theirs = protocol, ours = VERSION).into();
                    loaded.error = Some(text.clone());
                    self.plugin_error(id, text);
                    return;
                }
                let too_long = [
                    cut(&mut sections),
                    cut(&mut pages),
                    cut(&mut overview),
                    cut(&mut settings),
                    cut(&mut commands),
                ];
                let first = loaded.name.is_empty();
                if !first {
                    loaded.may_register = loaded.may_register.saturating_sub(1);
                }
                loaded.name = if name.is_empty() { id.to_owned() } else { name };
                unusable = loaded.drop_unusable(&mut commands, cx);
                loaded.commands = commands;
                // A side shares its id with no page: both are surfaces of the plugin.
                let offered = overview.len() + settings.len();
                loaded.overview = overview
                    .into_iter()
                    .filter(|side| !pages.iter().any(|page| page.id == side.id))
                    .collect();
                loaded.sections = sections;
                loaded.pages = pages;
                loaded.settings = settings
                    .into_iter()
                    .filter(|field| field.kind != FieldKind::Unknown)
                    .collect();
                let left_out = offered - loaded.overview.len() - loaded.settings.len();
                if !first {
                    // Their placeholders are in the language left.
                    self.plugin_inputs.retain(|(plugin, _), _| plugin != id);
                } else {
                    let data = match &self.config_path {
                        Some(config) => plugin::load_data(config, id),
                        None => Ok(Value::Null),
                    };
                    match data {
                        Ok(data) => {
                            if let Some(process) = &loaded.process {
                                process.send(ToPlugin::Ready { data });
                            }
                        }
                        // Going on would replace the data with none.
                        Err(error) => {
                            loaded.process = None;
                            loaded.reading = None;
                            let text: String = t!("plugin_data_failed", error = error).into();
                            loaded.error = Some(text.clone());
                            self.plugin_error(id, text);
                        }
                    }
                }
                if too_long.contains(&true) {
                    self.reject(id, "register", too_many(), cx);
                }
                if left_out > 0 {
                    let reason = format!(
                        "{left_out} left out: a side with the id of a page, \
                         or a setting of an unknown kind"
                    );
                    self.reject(id, "register", reason, cx);
                }
            }
            FromPlugin::Update(mut content) => {
                let too_long = cut_content(&mut content);
                let wordy = shorten_content(&mut content);
                loaded.hold(content);
                if loaded.showing.is_none() {
                    self.show_content(id, cx);
                }
                if too_long {
                    self.reject(id, "update", too_many(), cx);
                }
                if wordy {
                    self.reject(id, "update", too_wordy(), cx);
                }
            }
            FromPlugin::View {
                surface,
                title,
                ok,
                dialog,
                busy,
                version,
                tree,
            } => {
                if surface == DIALOG {
                    // Another dialog starts with nothing typed into it.
                    let before = loaded.dialog.take();
                    let (shown, waiting) = match before {
                        Some(before) if before.id == dialog => (before.surface, before.waiting),
                        _ => (Self::new_surface(id, DIALOG, cx), false),
                    };
                    let taken = shown.0.update(cx, |surface, cx| {
                        surface.version = version;
                        surface.set_tree(tree, cx)
                    });
                    if let Some(loaded) = self.plugins.get_mut(id) {
                        loaded.resyncing.remove(DIALOG);
                        loaded.dialog = Some(PluginDialog {
                            id: dialog,
                            title,
                            ok,
                            busy,
                            surface: shown,
                            waiting,
                        });
                    }
                    self.reject_tree(id, taken, cx);
                } else if let Some((shown, _)) = loaded.surfaces.get(&surface) {
                    loaded.resyncing.remove(&surface);
                    let taken = shown.update(cx, |surface, cx| {
                        surface.version = version;
                        surface.set_tree(tree, cx)
                    });
                    self.reject_tree(id, taken, cx);
                }
            }
            FromPlugin::Patch {
                surface,
                patches,
                version,
            } => {
                let shown = if surface == DIALOG {
                    loaded.dialog.as_ref().map(|dialog| &dialog.surface)
                } else {
                    loaded.surfaces.get(&surface)
                };
                // A dialog the user closed, or a tab never shown: nothing to do.
                if let Some((shown, _)) = shown {
                    let lost = shown.update(cx, |shown, cx| {
                        shown.version = version;
                        let missed =
                            matches!(shown.patch(patches, cx), Err(TreeError::NoSuchNode(_)));
                        // One over a limit may be back under it.
                        missed || shown.is_refused()
                    });
                    if lost {
                        self.resync(id, surface, cx);
                    }
                }
            }
            FromPlugin::Task(mut task) => {
                // A cut id would name another task.
                if task.id.chars().count() > MAX_TEXT {
                    let reason = format!("an id of more than {MAX_TEXT} characters");
                    return self.reject(id, "task", reason, cx);
                }
                let wordy = shorten(&mut task.title) | task.detail.as_mut().is_some_and(shorten);
                match loaded.tasks.put(task, Instant::now()) {
                    Taken::Changed => {}
                    Taken::Held => self.release_tasks_later(id, cx),
                    Taken::Refused => {
                        let reason = format!("at most {OPEN_TASKS} at once");
                        self.reject(id, "task", reason, cx);
                    }
                }
                if wordy {
                    self.reject(id, "task", too_wordy(), cx);
                }
            }
            FromPlugin::TaskDone { id: done } => {
                loaded.tasks.done(&done);
            }
            FromPlugin::Secret {
                request,
                op,
                key,
                keys,
                value,
            } => {
                let asked = Asked {
                    request,
                    op,
                    key,
                    keys,
                    value,
                };
                self.plugin_secret(id, asked, cx);
            }
            FromPlugin::CloseDialog { id: closed } => {
                loaded.dialog.take_if(|dialog| dialog.id == closed);
            }
            FromPlugin::DialogAnswered { id: answered } => {
                if let Some(dialog) = &mut loaded.dialog
                    && dialog.id == answered
                {
                    dialog.waiting = false;
                }
            }
            // Ids are each surface's own, so the plugin names the surface.
            FromPlugin::SetValue {
                surface,
                node,
                value,
            } => {
                let shown = if surface == DIALOG {
                    loaded.dialog.as_ref().map(|dialog| &dialog.surface)
                } else {
                    loaded.surfaces.get(&surface)
                };
                if let Some((shown, _)) = shown {
                    shown.update(cx, |shown, cx| shown.set_value(node, value, cx));
                }
            }
            FromPlugin::Save { data } => {
                // Only the newest is written, when the pause is over.
                loaded.pending_save = Some(data);
                if loaded.saver.is_none() {
                    let id = id.to_owned();
                    loaded.saver = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(SAVE_EVERY).await;
                        this.update(cx, |this, _| this.flush_save(&id)).ok();
                    }));
                }
            }
            FromPlugin::Notify { level, mut text } => {
                if !loaded.may_toast() {
                    let reason = format!("at most {TOASTS} toasts in {TOAST_SPAN:?}");
                    return self.reject(id, "notify", reason, cx);
                }
                let wordy = shorten(&mut text);
                let toast = match level {
                    Level::Success => Notification::success(text),
                    Level::Error => Notification::error(text),
                    Level::Info => Notification::info(text),
                };
                let name = self.plugin_name(id);
                self.toasts.push(toast.title(name));
                if wordy {
                    self.reject(id, "notify", too_wordy(), cx);
                }
            }
            FromPlugin::OpenPage { page } => {
                if !loaded.has_page(&page) {
                    self.reject(id, "open_page", format!("there is no page \"{page}\""), cx);
                } else if !loaded.may_open() {
                    self.reject(id, "open_page", "one page or repository a second", cx);
                } else {
                    self.plugin_opens.push(Tab::Plugin {
                        plugin: id.to_owned(),
                        page,
                    });
                }
            }
            FromPlugin::Busy {
                count,
                paths,
                message,
            } => {
                loaded.busy = count;
                loaded.busy_message = message.filter(|text| !text.is_empty());
                loaded.busy_paths = paths.into_iter().map(PathBuf::from).collect();
                if let Some(process) = &mut loaded.process {
                    process.set_busy(count > 0);
                }
                cx.notify();
            }
            FromPlugin::OpenUrl { url } => {
                let now = Instant::now();
                let fresh = loaded
                    .opened_url
                    .is_none_or(|last| now.duration_since(last) >= URL_EVERY);
                // Only web addresses: a plugin does not get to start other programs.
                if !url.starts_with("http://") && !url.starts_with("https://") {
                    self.reject(id, "open_url", "only http and https are opened", cx);
                } else if !fresh {
                    self.reject(id, "open_url", "one address a second", cx);
                } else {
                    loaded.opened_url = Some(now);
                    cx.open_url(&url);
                }
            }
            FromPlugin::Copy { text } => {
                if text.len() <= MAX_COPY {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                } else {
                    self.reject(id, "copy", format!("more than {MAX_COPY} bytes"), cx);
                }
            }
            FromPlugin::PickFolder { id: pick } => {
                if std::mem::replace(&mut loaded.picking, true) {
                    return self.reject(id, "pick_folder", "a picker is open already", cx);
                }
                let paths = cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: true,
                    prompt: None,
                });
                let plugin = id.to_owned();
                cx.spawn(async move |this, cx| {
                    let chosen = paths.await;
                    this.update(cx, |this, cx| {
                        if let Some(loaded) = this.plugins.get_mut(&plugin) {
                            loaded.picking = false;
                        }
                        let Ok(Ok(Some(paths))) = chosen else {
                            return;
                        };
                        for path in paths {
                            let path = path.to_string_lossy().into_owned();
                            let message = ToPlugin::Folder {
                                id: pick.clone(),
                                path,
                            };
                            this.plugin_send(&plugin, message, cx);
                        }
                    })
                })
                .detach();
            }
            FromPlugin::OpenRepo { path } => {
                let path = PathBuf::from(path);
                if !self.rows.iter().any(|row| row.entry.path == path) {
                    let reason = format!("Keel lists no repository {}", path.display());
                    self.reject(id, "open_repo", reason, cx);
                } else if !loaded.may_open() {
                    self.reject(id, "open_repo", "one page or repository a second", cx);
                } else {
                    self.plugin_opens.push(Tab::Repo(path));
                }
            }
            FromPlugin::Unknown => {}
        }
        for text in unusable {
            self.plugin_error(id, text);
        }
        if registered {
            self.set_menus(cx);
        }
    }

    fn new_surface(id: &str, name: &str, cx: &mut Context<Self>) -> Shown {
        let surface = cx.new(|_| Surface::new(id.to_owned()));
        let (id, name) = (id.to_owned(), name.to_owned());
        let events = cx.subscribe(&surface, move |this, surface, event: &SurfaceEvent, cx| {
            let version = surface.read(cx).version;
            let dialog = if name == DIALOG {
                this.dialog_id(&id)
            } else {
                String::new()
            };
            this.plugin_send(
                &id,
                ToPlugin::Event {
                    surface: name.clone(),
                    node: event.node.clone(),
                    name: event.name.into(),
                    value: event.value.clone(),
                    dialog,
                    version,
                },
                cx,
            );
        });
        (surface, events)
    }

    /// A plugin that does not read what is sent is stopped, not waited for.
    fn plugin_send(&mut self, id: &str, message: ToPlugin, cx: &mut Context<Self>) {
        let Some(loaded) = self.plugins.get_mut(id) else {
            return;
        };
        let Some(process) = &loaded.process else {
            return;
        };
        process.send(message);
        if process.is_stuck() {
            loaded.halt();
            let text: String = t!("plugin_stuck").into();
            loaded.error = Some(text.clone());
            self.plugin_error(id, text);
            self.set_menus(cx);
            cx.notify();
        }
    }

    /// Asks a plugin for the whole tree of a surface again, at once or when
    /// the last time is long enough ago.
    fn resync(&mut self, id: &str, surface: String, cx: &mut Context<Self>) {
        let Some(loaded) = self.plugins.get_mut(id) else {
            return;
        };
        if loaded.resyncing.contains_key(&surface) {
            return;
        }
        let now = Instant::now();
        let wait = loaded
            .resynced
            .get(&surface)
            .map_or(Duration::ZERO, |last| {
                RESYNC_EVERY.saturating_sub(now.duration_since(*last))
            });
        if wait.is_zero() {
            loaded.resynced.insert(surface.clone(), now);
            return self.plugin_send(id, ToPlugin::Show { page: surface }, cx);
        }
        let (plugin, page) = (id.to_owned(), surface.clone());
        let later = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                let Some(loaded) = this.plugins.get_mut(&plugin) else {
                    return;
                };
                loaded.resyncing.remove(&page);
                // A page closed meanwhile is not to be drawn again.
                let open = match &*page {
                    DIALOG => loaded.dialog.is_some(),
                    _ => loaded.surfaces.contains_key(&page),
                };
                if open {
                    loaded.resynced.insert(page.clone(), Instant::now());
                    this.plugin_send(&plugin, ToPlugin::Show { page }, cx);
                }
            })
            .ok();
        });
        loaded.resyncing.insert(surface, later);
    }

    /// Shows progress that came too soon once its time has come.
    fn release_tasks_later(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(loaded) = self.plugins.get_mut(id) else {
            return;
        };
        if loaded.releasing.is_some() {
            return;
        }
        let plugin = id.to_owned();
        loaded.releasing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PROGRESS_EVERY).await;
            this.update(cx, |this, cx| {
                if let Some(loaded) = this.plugins.get_mut(&plugin) {
                    loaded.releasing = None;
                    loaded.tasks.release(Instant::now());
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// What the running plugins work on: the plugin's id and name with each task.
    pub(super) fn plugin_tasks(&self) -> Vec<(String, String, PluginTask)> {
        let mut running: Vec<_> = self
            .plugins
            .iter()
            .filter(|(_, loaded)| loaded.process.is_some())
            .collect();
        running.sort_by_key(|(id, _)| *id);
        running
            .into_iter()
            .flat_map(|(id, loaded)| {
                let name = self.plugin_name(id);
                let tasks = loaded.tasks.list().iter();
                tasks.map(move |task| (id.clone(), name.clone(), task.clone()))
            })
            .collect()
    }

    pub(super) fn cancel_task(&mut self, plugin: &str, id: &str, cx: &mut Context<Self>) {
        let tasks = self.plugins.get(plugin).map(|loaded| loaded.tasks.list());
        if tasks.is_some_and(|tasks| tasks.iter().any(|t| t.id == id && t.cancellable)) {
            self.plugin_send(plugin, ToPlugin::CancelTask { id: id.into() }, cx);
        }
    }

    /// Tells the running plugins of the language Keel is shown in now.
    pub(super) fn plugin_language(&mut self, language: &str, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.plugins.keys().cloned().collect();
        for id in ids {
            if let Some(loaded) = self.plugins.get_mut(&id) {
                // Also before the first: it may be on its way in the old one.
                loaded.may_register = loaded.may_register.saturating_add(1);
            }
            let message = ToPlugin::Language {
                language: language.to_owned(),
            };
            self.plugin_send(&id, message, cx);
        }
    }

    /// The tab of a page was closed: the plugin stops drawing it.
    pub(super) fn hide_plugin_page(&mut self, id: &str, page: &str, cx: &mut Context<Self>) {
        let loaded = self.plugins.get_mut(id);
        if loaded.is_some_and(|loaded| loaded.surfaces.remove(page).is_some()) {
            self.plugin_send(id, ToPlugin::Hide { page: page.into() }, cx);
        }
    }

    /// The content of a plugin's tab.
    pub(super) fn plugin_page(
        &mut self,
        id: &str,
        page: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.plugin_surface(id, page, |loaded| loaded.has_page(page), cx) {
            Ok(surface) => div()
                .id("plugin-page")
                .size_full()
                .overflow_y_scroll()
                .p_2()
                .child(surface)
                .into_any_element(),
            Err(shown) => shown,
        }
    }

    /// A side the plugin adds to the overview, in the content panel.
    pub(super) fn plugin_side(
        &mut self,
        id: &str,
        side: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.plugin_surface(
            id,
            side,
            |loaded| loaded.overview.iter().any(|s| s.id == side),
            cx,
        ) {
            Ok(surface) => panel(cx)
                .size_full()
                .child(
                    div()
                        .id("plugin-side")
                        .size_full()
                        .overflow_y_scroll()
                        .child(surface),
                )
                .into_any_element(),
            Err(shown) => panel(cx).size_full().child(shown).into_any_element(),
        }
    }

    /// The surface of a page or side of a plugin, shown to it when it is new; or
    /// what to draw in its place while the plugin cannot draw it.
    fn plugin_surface(
        &mut self,
        id: &str,
        page: &str,
        known: impl Fn(&Loaded) -> bool,
        cx: &mut Context<Self>,
    ) -> Result<Entity<Surface>, AnyElement> {
        let Some(loaded) = self.plugins.get_mut(id) else {
            return Err(match self.setup {
                Some(_) => nothing(Lucide::Plug, t!("plugin_off")).into_any_element(),
                None => waiting(t!("loading_env"), cx).into_any_element(),
            });
        };
        if loaded.process.is_none() {
            let error = loaded.error.clone().unwrap_or_default();
            let id = id.to_owned();
            return Err(v_flex()
                .size_full()
                .gap_2()
                .items_center()
                .justify_center()
                .child(error)
                .child(
                    Button::new("restart-plugin")
                        .label(t!("restart_plugin").to_string())
                        .on_click(cx.listener(move |this, _, _, cx| this.start_plugin(&id, cx))),
                )
                .into_any_element());
        }
        if !known(loaded) {
            // One that was shown is gone; another may still come.
            return Err(if loaded.surfaces.contains_key(page) {
                nothing(Lucide::Plug, t!("plugin_page_gone")).into_any_element()
            } else {
                waiting(t!("plugin_starting"), cx).into_any_element()
            });
        }
        if !loaded.surfaces.contains_key(page) {
            let shown = Self::new_surface(id, page, cx);
            if let Some(loaded) = self.plugins.get_mut(id) {
                loaded.surfaces.insert(page.to_owned(), shown);
            }
            self.plugin_send(id, ToPlugin::Show { page: page.into() }, cx);
        }
        self.plugins
            .get(id)
            .and_then(|loaded| loaded.surfaces.get(page))
            .map(|shown| shown.0.clone())
            .ok_or_else(|| waiting(t!("plugin_starting"), cx).into_any_element())
    }

    /// What running plugins add to the overview: the plugin, the side and its
    /// label (with the plugin's name if the setting asks for it).
    pub(super) fn plugin_sides(&self) -> Vec<(String, Page, String)> {
        let named = self.config.overview_plugin_label == Some(true);
        let mut plugins: Vec<_> = self.plugins.iter().collect();
        plugins.sort_by_key(|(id, _)| *id);
        plugins
            .into_iter()
            .filter(|(_, loaded)| loaded.process.is_some())
            .flat_map(|(id, loaded)| {
                loaded.overview.iter().map(move |side| {
                    let mark = loaded.content.marks.get(&side.id);
                    let mut label = match mark.and_then(|mark| mark.detail.as_ref()) {
                        Some(detail) => format!("{} · {detail}", side.title),
                        None => side.title.clone(),
                    };
                    if named {
                        label = format!("{}: {label}", loaded.name);
                    }
                    (id.clone(), side.clone(), label)
                })
            })
            .collect()
    }

    pub(super) fn plugin_title(&self, id: &str, page: &str) -> String {
        let loaded = self.plugins.get(id);
        let title = loaded.and_then(|loaded| loaded.titles().find(|(found, _)| *found == page));
        title.map_or_else(|| page.to_owned(), |(_, title)| title.to_owned())
    }

    /// Each page of each running plugin, for the command center.
    pub(super) fn plugin_pages(&self) -> Vec<(String, Tab)> {
        self.plugins
            .iter()
            .flat_map(|(id, loaded)| {
                loaded.titles().map(move |(page, title)| {
                    let tab = Tab::Plugin {
                        plugin: id.clone(),
                        page: page.to_owned(),
                    };
                    (title.to_owned(), tab)
                })
            })
            .collect()
    }

    /// Title, plugin and command of each command of a running plugin.
    pub(super) fn plugin_commands(&self) -> Vec<(String, String, String)> {
        self.plugins
            .iter()
            .filter(|(_, loaded)| loaded.process.is_some())
            .flat_map(|(id, loaded)| {
                loaded
                    .all_commands()
                    .map(move |item| (item.title.clone(), id.clone(), item.id.clone()))
            })
            .collect()
    }

    pub(super) fn plugin_command(&mut self, id: &str, command: String, cx: &mut Context<Self>) {
        self.plugin_send(id, ToPlugin::Command { command }, cx);
    }

    pub(super) fn plugin_dialogs(&self) -> impl Iterator<Item = &String> {
        self.plugins
            .iter()
            .filter(|(_, loaded)| loaded.dialog.is_some())
            .map(|(id, _)| id)
    }

    pub(super) fn plugin_dialog(
        &mut self,
        id: &str,
        dialog: Dialog,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let Some(shown) = self.plugins.get(id).and_then(|l| l.dialog.as_ref()) else {
            return dialog;
        };
        let (title, ok) = (shown.title.clone(), shown.ok.clone());
        let waiting = shown.waiting || shown.busy;
        let body = shown.surface.0.clone();
        let cancel = {
            let id = id.to_owned();
            move |this: &mut Self, cx: &mut Context<Self>| this.cancel_plugin_dialog(&id, cx)
        };
        let dismiss = cancel.clone();
        let mut actions = vec![action(
            dialog_button("plugin-cancel", t!("cancel").into(), false),
            false,
            move |this: &mut Self, _, cx| dismiss(this, cx),
            cx,
        )];
        if let Some(label) = ok {
            let id = id.to_owned();
            actions.push(action(
                dialog_button("plugin-ok", label, true).loading(waiting),
                waiting,
                move |this: &mut Self, _, cx| this.confirm_plugin_dialog(&id, cx),
                cx,
            ));
        }
        let body = div()
            .id("plugin-dialog")
            .max_h(px(480.))
            .overflow_y_scroll()
            .child(body);
        frame(dialog, title, body, actions, cancel, cx)
    }

    /// Closed here at once, so that a plugin that hangs cannot hold it open.
    fn cancel_plugin_dialog(&mut self, id: &str, cx: &mut Context<Self>) {
        let dialog = self.dialog_id(id);
        if let Some(loaded) = self.plugins.get_mut(id) {
            loaded.dialog = None;
        }
        self.plugin_send(id, dialog_event("cancel", dialog), cx);
        cx.notify();
    }

    fn confirm_plugin_dialog(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(dialog) = self.plugins.get_mut(id).and_then(|l| l.dialog.as_mut()) {
            dialog.waiting = true;
        }
        let shown = self.dialog_id(id);
        self.plugin_send(id, dialog_event("ok", shown), cx);
        cx.notify();
    }

    fn dialog_id(&self, plugin: &str) -> String {
        let dialog = self.plugins.get(plugin).and_then(|l| l.dialog.as_ref());
        dialog.map_or_else(String::new, |dialog| dialog.id.clone())
    }

    fn add_plugins(&mut self, programs: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.add_plugins_from(programs, None, cx);
    }

    /// Adds a plugin that Keel built, in place of its older version if there is
    /// one: that keeps the id, and with it the data and the open tabs.
    pub(super) fn add_built_plugin(
        &mut self,
        program: PathBuf,
        source: PluginSource,
        cx: &mut Context<Self>,
    ) {
        let Some((entry, same_source)) = self.config.replaced_by(&program, &source) else {
            return self.add_plugins_from(vec![program], Some(source), cx);
        };
        let id = entry.id.clone();
        if same_source || entry.secrets.is_empty() {
            return self.replace_plugin(&id, program, source, cx);
        }
        // Another program of the same name does not inherit the secrets.
        let replaced = id.clone();
        self.forget_secrets(&id, cx, move |this, cx| {
            if let Some(entry) = this.config.plugins.iter_mut().find(|p| p.id == replaced) {
                entry.secrets.clear();
            }
            this.replace_plugin(&replaced, program, source, cx);
        });
    }

    fn replace_plugin(
        &mut self,
        id: &str,
        program: PathBuf,
        source: PluginSource,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.config.plugins.iter_mut().find(|p| p.id == id) else {
            return;
        };
        entry.program = program;
        entry.source = Some(source);
        let enabled = entry.enabled;
        self.plugin_updates.remove(id);
        self.save();
        if enabled {
            self.start_plugin(id, cx);
        }
    }

    fn add_plugins_from(
        &mut self,
        programs: Vec<PathBuf>,
        source: Option<PluginSource>,
        cx: &mut Context<Self>,
    ) {
        for program in programs {
            if self.config.plugins.iter().any(|p| p.program == program) {
                continue;
            }
            // A program added again gets its old id, and with it its data.
            let id = plugin::new_id(&program, |id| {
                self.config.plugins.iter().any(|p| p.id == id)
            });
            self.config.plugins.push(PluginEntry {
                id: id.clone(),
                program,
                enabled: true,
                secrets: Vec::new(),
                source: source.clone(),
            });
            self.save();
            self.start_plugin(&id, cx);
        }
    }

    fn pick_plugin(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return Ok(());
            };
            this.update(cx, |this, cx| this.add_plugins(paths, cx))
        })
        .detach();
    }

    fn enable_plugin(&mut self, id: &str, enabled: bool, cx: &mut Context<Self>) {
        if let Some(entry) = self.config.plugins.iter_mut().find(|p| p.id == id) {
            entry.enabled = enabled;
        }
        self.save();
        if enabled {
            self.start_plugin(id, cx);
        } else {
            self.stop_plugin(id, cx);
        }
    }

    /// Takes it out of the list and deletes its secrets; neither the program nor
    /// its data is deleted. It stays listed while that runs.
    fn remove_plugin(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(at) = self
            .tabs
            .iter()
            .position(|tab| matches!(tab, Tab::Plugin { plugin, .. } if plugin == id))
        {
            self.close_tab(at, window, cx);
        }
        let removed = id.to_owned();
        self.forget_secrets(id, cx, move |this, _| {
            this.config.plugins.retain(|p| p.id != removed);
            this.save();
        });
        cx.notify();
    }

    fn plugin_item(
        entry: &PluginEntry,
        status: String,
        update: Option<&String>,
        cx: &mut Context<Self>,
    ) -> SettingItem {
        let keel = cx.weak_entity();
        let (id, enabled) = (entry.id.clone(), entry.enabled);
        let control = SettingField::render(move |_, _, _| {
            let button = |name: &'static str, label: String| {
                Button::new(SharedString::from(format!("{name} {id}")))
                    .small()
                    .label(label)
            };
            let (toggle, restart, remove) = (keel.clone(), keel.clone(), keel.clone());
            let (of_toggle, of_restart, of_remove) = (id.clone(), id.clone(), id.clone());
            h_flex()
                .gap_2()
                .child(
                    Switch::new(SharedString::from(format!("enabled {id}")))
                        .checked(enabled)
                        .on_click(move |on: &bool, _, cx| {
                            let on = *on;
                            let _ = toggle
                                .update(cx, |this, cx| this.enable_plugin(&of_toggle, on, cx));
                        }),
                )
                .child(
                    button("restart", t!("restart_plugin").into())
                        .disabled(!enabled)
                        .on_click(move |_, _, cx| {
                            let _ =
                                restart.update(cx, |this, cx| this.start_plugin(&of_restart, cx));
                        }),
                )
                .child(
                    button("remove", t!("remove").into()).on_click(move |_, window, cx| {
                        let _ = remove
                            .update(cx, |this, cx| this.remove_plugin(&of_remove, window, cx));
                    }),
                )
        });
        let title = Path::new(&entry.program)
            .file_name()
            .map_or_else(|| entry.id.clone(), |n| n.to_string_lossy().into_owned());
        let from = entry.source.as_ref().map_or_else(String::new, |source| {
            let name = source
                .name
                .as_deref()
                .map_or_else(String::new, |n| format!("{n} "));
            let update = update.map_or_else(String::new, |tag| {
                format!(
                    "{}\n",
                    t!("plugin_update", plugin = entry.id.clone(), tag = tag)
                )
            });
            format!("{update}{name}{} @ {}\n", source.url, source.tag)
        });
        SettingItem::new(title, control)
            .description(format!("{from}{}\n{status}", entry.program.display()))
    }

    pub(super) fn plugin_settings(&self, cx: &mut Context<Self>) -> SettingPage {
        let entries = self.config.plugins.clone();
        let mut items: Vec<SettingItem> = entries
            .iter()
            .map(|entry| {
                let status = match self.plugins.get(&entry.id) {
                    Some(Loaded {
                        error: Some(error), ..
                    }) => error.clone(),
                    Some(loaded) if !loaded.name.is_empty() => {
                        t!("plugin_running", name = loaded.name).into()
                    }
                    Some(_) => t!("plugin_starting").into(),
                    None => t!("plugin_stopped").into(),
                };
                Self::plugin_item(entry, status, self.plugin_updates.get(&entry.id), cx)
            })
            .collect();
        let keel = cx.weak_entity();
        let add = SettingField::render(move |_, _, _| {
            let keel = keel.clone();
            Button::new("add-plugin")
                .small()
                .label(t!("add_plugin").to_string())
                .on_click(move |_, _, cx| {
                    let _ = keel.update(cx, |this, cx| this.pick_plugin(cx));
                })
        });
        let keel = cx.weak_entity();
        let from_git = SettingField::render(move |_, _, _| {
            let keel = keel.clone();
            Button::new("add-plugin-git")
                .small()
                .label(t!("add_plugin_git").to_string())
                .on_click(move |_, window, cx| {
                    let _ = keel.update(cx, |this, cx| this.open_plugin_install(window, cx));
                })
        });
        items.push(SettingItem::new(t!("add_plugin_git").to_string(), from_git));
        items.push(
            SettingItem::new(t!("plugins").to_string(), add)
                .description(t!("plugin_trust").to_string()),
        );
        SettingPage::new(t!("plugins").to_string()).group(SettingGroup::new().items(items))
    }
}

/// OK and cancel belong to the dialog, not to one tree of it.
fn dialog_event(name: &str, dialog: String) -> ToPlugin {
    ToPlugin::Event {
        surface: DIALOG.into(),
        node: String::new(),
        name: name.into(),
        value: Value::Null,
        dialog,
        version: 0,
    }
}
