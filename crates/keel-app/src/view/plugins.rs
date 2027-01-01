//! The plugins the user added: starting them, what they add to the window, and
//! their page in the settings.

mod contents;
#[cfg(test)]
#[path = "../../../keel-plugin-sdk/examples/demo.rs"]
mod demo;
mod installed;
pub(super) mod menus;
mod messages;
mod pages;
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

    /// The page, side or dialog of that name, if it is open.
    fn surface(&self, name: &str) -> Option<&Entity<Surface>> {
        let shown = if name == DIALOG {
            self.dialog.as_ref().map(|dialog| &dialog.surface)
        } else {
            self.surfaces.get(name)
        };
        shown.map(|(surface, _)| surface)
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

/// Whether `every` has passed since the last time; if so, this is the new one.
fn due(last: &mut Option<Instant>, every: Duration) -> bool {
    let now = Instant::now();
    let due = last.is_none_or(|last| now.duration_since(last) >= every);
    if due {
        *last = Some(now);
    }
    due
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

/// How many pages of one plugin the sidebar draws, fixed ones and entries.
const MAX_SIDEBAR: usize = 25;

impl Keel {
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
        if self.host.forgetting.contains(id) {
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
                if let Some(loaded) = this.host.loaded.get_mut(&waited)
                    && loaded.name.is_empty()
                    && loaded.process.is_some()
                {
                    this.fail(&waited, t!("plugin_no_answer").into(), cx);
                }
            })
            .ok();
        }));
        self.host.loaded.insert(id.to_owned(), loaded);
        cx.notify();
    }

    fn stop_plugin(&mut self, id: &str, cx: &mut Context<Self>) {
        self.flush_save(id);
        self.host.loaded.remove(id);
        self.set_menus(cx);
        cx.notify();
    }

    /// The dot of a tab.
    pub(super) fn tab_health(&self, tab: &Tab) -> Option<Tone> {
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
        self.host
            .loaded
            .values()
            .filter(|loaded| loaded.busy > 0)
            .filter_map(|loaded| loaded.busy_message.clone())
            .collect()
    }

    /// The projects plugins run servers from, which a pull may change under them.
    pub(super) fn busy_plugin_paths(&self) -> Vec<PathBuf> {
        self.host
            .loaded
            .values()
            .flat_map(|loaded| loaded.busy_paths.iter().cloned())
            .collect()
    }

    /// The colour a page asked for.
    pub(super) fn plugin_tone(&self, id: &str, page: &str) -> Option<Tone> {
        self.host.loaded.get(id)?.tone(page)
    }

    /// Fixed pages, and the sections with what the plugins list in them.
    pub(super) fn plugin_sidebar(&self) -> (Vec<(String, Tab)>, Vec<SidebarSection>) {
        let (mut plain, mut sections) = (Vec::new(), Vec::new());
        let mut plugins: Vec<_> = self.host.loaded.iter().collect();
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

    pub(super) fn plugin_value(&self, id: &str, setting: &str) -> Value {
        let loaded = self.host.loaded.get(id);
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
        if let Some(loaded) = self.host.loaded.get_mut(id) {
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
        self.host
            .loaded
            .values()
            .map(|loaded| loaded.busy as usize)
            .sum()
    }

    /// Also waits for them to be gone, for quitting.
    pub(super) fn stop_plugins_now(&mut self) {
        let ids: Vec<String> = self.host.loaded.keys().cloned().collect();
        for id in ids {
            self.flush_save(&id);
        }
        for loaded in self.host.loaded.values_mut() {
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
        let Some(loaded) = self.host.loaded.get_mut(id) else {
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
        let loaded = self.host.loaded.get(id);
        loaded.map_or_else(|| id.to_owned(), |loaded| loaded.display_name(id))
    }

    /// Ends a run that cannot go on, and says why.
    fn fail(&mut self, id: &str, reason: String, cx: &mut Context<Self>) {
        let Some(loaded) = self.host.loaded.get_mut(id) else {
            return;
        };
        loaded.halt();
        loaded.error = Some(reason.clone());
        self.plugin_error(id, reason);
        self.set_menus(cx);
        cx.notify();
    }

    fn plugin_error(&mut self, id: &str, text: String) {
        let name = self.plugin_name(id);
        self.toasts.push(Notification::error(text).title(name));
    }

    /// A plugin that does not read what is sent is stopped, not waited for.
    fn plugin_send(&mut self, id: &str, message: ToPlugin, cx: &mut Context<Self>) {
        let Some(loaded) = self.host.loaded.get_mut(id) else {
            return;
        };
        let Some(process) = &loaded.process else {
            return;
        };
        process.send(message);
        if process.is_stuck() {
            self.fail(id, t!("plugin_stuck").into(), cx);
        }
    }

    /// What the running plugins work on: the plugin's id and name with each task.
    pub(super) fn plugin_tasks(&self) -> Vec<(String, String, PluginTask)> {
        let mut running: Vec<_> = self
            .host
            .loaded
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
        let tasks = self
            .host
            .loaded
            .get(plugin)
            .map(|loaded| loaded.tasks.list());
        if tasks.is_some_and(|tasks| tasks.iter().any(|t| t.id == id && t.cancellable)) {
            self.plugin_send(plugin, ToPlugin::CancelTask { id: id.into() }, cx);
        }
    }

    /// Tells the running plugins of the language Keel is shown in now.
    pub(super) fn plugin_language(&mut self, language: &str, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.host.loaded.keys().cloned().collect();
        for id in ids {
            if let Some(loaded) = self.host.loaded.get_mut(&id) {
                // Also before the first: it may be on its way in the old one.
                loaded.may_register = loaded.may_register.saturating_add(1);
            }
            let message = ToPlugin::Language {
                language: language.to_owned(),
            };
            self.plugin_send(&id, message, cx);
        }
    }

    /// What running plugins add to the overview: the plugin, the side and its
    /// label (with the plugin's name if the setting asks for it).
    pub(super) fn plugin_sides(&self) -> Vec<(String, Page, String)> {
        let named = self.config.overview_plugin_label == Some(true);
        let mut plugins: Vec<_> = self.host.loaded.iter().collect();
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
        let loaded = self.host.loaded.get(id);
        let title = loaded.and_then(|loaded| loaded.titles().find(|(found, _)| *found == page));
        title.map_or_else(|| page.to_owned(), |(_, title)| title.to_owned())
    }

    /// Each page of each running plugin, for the command center.
    pub(super) fn plugin_pages(&self) -> Vec<(String, Tab)> {
        self.host
            .loaded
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
        self.host
            .loaded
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
}
