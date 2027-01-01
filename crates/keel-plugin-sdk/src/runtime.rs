//! The loop of a plugin: read a message, update, send what changed.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{self, BufRead, Read as _, Write};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use keel_plugin_protocol as protocol;
use keel_plugin_protocol::{
    Command, Content, DIALOG, Field, FromPlugin, Level, Node, Page, Secret, SecretOp, Section,
    Task, ToPlugin,
};
use serde_json::Value;

use crate::element::{Element, Handlers, IntoElement};

pub trait Plugin {
    /// Cloned into events; `Send` so that other threads can report progress.
    type Msg: Clone + Send + 'static;

    /// Keel's language, such as `de`: said before the plugin is asked what it
    /// has, and again after a change.
    fn language(&mut self, _language: &str) {}

    fn name(&self) -> String;

    /// The plugin's own version.
    fn version(&self) -> String {
        String::new()
    }

    // What the plugin has, whatever it holds right now: asked once. What fills
    // it comes from [`Plugin::content`].

    /// Parts of the sidebar with entries.
    fn sections(&self) -> Vec<Section> {
        Vec::new()
    }

    /// Pages that are always in the sidebar.
    fn pages(&self) -> Vec<Page> {
        Vec::new()
    }

    /// Sides it adds to the Overview, next to Git. [`Plugin::view`] draws each by
    /// its id, which must not be the id of a page.
    fn overview(&self) -> Vec<Page> {
        Vec::new()
    }

    /// Settings for Keel's settings page, under the plugin's name.
    /// [`Plugin::setting`] hears of each change.
    fn settings(&self) -> Vec<Field> {
        Vec::new()
    }

    /// Entries of the command center that are always there.
    fn commands(&self) -> Vec<Command> {
        Vec::new()
    }

    /// What changes while the plugin runs; asked after every message.
    fn content(&self) -> Content {
        Content::default()
    }

    /// The user changed the setting `id` to `value`, a string, a number or a
    /// boolean as its kind says. Keep it and [`Context::save`] it.
    fn setting(&mut self, _id: &str, _value: Value, _cx: &mut Context<Self::Msg>) {}

    /// What was last saved; `Null` the first time.
    fn load(&mut self, _data: Value, _cx: &mut Context<Self::Msg>) {}

    fn command(&mut self, _command: &str, _cx: &mut Context<Self::Msg>) {}

    /// A folder the user chose after [`Context::pick_folder`].
    fn folder(&mut self, _id: &str, _path: PathBuf, _cx: &mut Context<Self::Msg>) {}

    /// The user folded or unfolded a section of the sidebar. Keep it and say so
    /// in [`Plugin::content`].
    fn section(&mut self, _section: &str, _collapsed: bool, _cx: &mut Context<Self::Msg>) {}

    /// The user asked to stop the task `id`; say [`Context::task_done`] when
    /// it has.
    fn cancel_task(&mut self, _id: &str, _cx: &mut Context<Self::Msg>) {}

    /// Keel closed the input: stop what runs, then return. Keel waits for this
    /// as long as the last [`Context::busy`] said it must.
    fn closed(&mut self) {}

    /// Keel did not do something the plugin asked: `what` it was and why. For
    /// its author; without this it goes to the error output, which Keel shows
    /// only when the plugin exits. Keel says so at most 20 times in 10 seconds.
    fn rejected(&mut self, what: &str, reason: &str, _cx: &mut Context<Self::Msg>) {
        eprintln!("Keel refused {what}: {reason}");
    }

    fn update(&mut self, msg: Self::Msg, cx: &mut Context<Self::Msg>);

    fn view(&self, page: &str) -> Element<Self::Msg>;

    /// The dialog to show, if the state calls for one.
    fn dialog(&self) -> Option<Dialog<Self::Msg>> {
        None
    }
}

/// For how many trees of a surface an event is still understood.
const VERSIONS: usize = 8;

/// The handlers of the trees last sent for a surface, by their version.
type Drawn<M> = VecDeque<(u64, Handlers<M>)>;

/// A dialog over Keel's window.
pub struct Dialog<M> {
    id: String,
    title: String,
    busy: bool,
    ok: Option<(String, M)>,
    cancel: M,
    body: Element<M>,
}

impl<M: 'static> Dialog<M> {
    /// `id` tells one dialog from another. `cancel` comes when the user
    /// dismisses it; it is closed already then.
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        cancel: M,
        body: impl IntoElement<M>,
    ) -> Self {
        Self {
            id: id.into(),
            busy: false,
            title: title.into(),
            ok: None,
            cancel,
            body: body.into_element(),
        }
    }

    /// Shows on the confirming button that the plugin works.
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    /// The confirming button. The dialog stays until [`Plugin::dialog`]
    /// returns `None`, so the plugin can check first and show what is wrong.
    pub fn ok(mut self, label: impl Into<String>, msg: M) -> Self {
        self.ok = Some((label.into(), msg));
        self
    }
}

enum Incoming<M> {
    Keel(ToPlugin),
    Own(M),
    Closed,
}

/// Sends messages to the plugin from another thread.
pub struct Proxy<M>(Sender<Incoming<M>>);

impl<M> Proxy<M> {
    pub fn send(&self, msg: M) {
        // Nobody is left to tell once Keel is gone.
        let _ = self.0.send(Incoming::Own(msg));
    }
}

/// What becomes of the answer to a request for a secret.
type Answer<M> = Box<dyn FnOnce(Result<Found, String>) -> M>;

/// What a request that succeeded has read.
struct Found {
    value: Option<String>,
    values: BTreeMap<String, String>,
}

/// A little over Keel's 100 ms, so that jitter does not get an update dropped.
const PROGRESS_EVERY: Duration = Duration::from_millis(110);

/// Holds back progress until Keel takes the next, one task after another.
#[derive(Default)]
struct Pacer {
    started: BTreeSet<String>,
    waiting: VecDeque<Task>,
    next: Option<Instant>,
}

impl Pacer {
    /// The task, if it may be said at once: it is new.
    fn put(&mut self, task: Task) -> Option<Task> {
        if self.started.insert(task.id.clone()) {
            return Some(task);
        }
        match self.waiting.iter_mut().find(|held| held.id == task.id) {
            Some(held) => *held = task,
            None => self.waiting.push_back(task),
        }
        None
    }

    fn done(&mut self, id: &str) {
        self.started.remove(id);
        self.waiting.retain(|held| held.id != id);
    }

    fn due(&mut self, now: Instant) -> Option<Task> {
        if self.next.is_some_and(|next| now < next) {
            return None;
        }
        let task = self.waiting.pop_front()?;
        self.next = Some(now + PROGRESS_EVERY);
        Some(task)
    }

    /// How long until something held back is due.
    fn wait(&self, now: Instant) -> Option<Duration> {
        let next = self.next.unwrap_or(now);
        (!self.waiting.is_empty()).then(|| next.saturating_duration_since(now))
    }
}

/// What a plugin can ask of Keel.
pub struct Context<M> {
    language: String,
    tasks: Pacer,
    /// The number of the last secret asked for.
    requests: u64,
    /// The requests Keel has not answered.
    asked: BTreeMap<u64, Answer<M>>,
    sender: Sender<Incoming<M>>,
    out: Vec<FromPlugin>,
    /// Sent once the trees that hold these elements are.
    values: Vec<FromPlugin>,
}

impl<M> Context<M> {
    /// The language Keel is shown in, such as `de`.
    pub fn language(&self) -> &str {
        &self.language
    }

    /// Stores the plugin's data where Keel keeps its own. No passwords: use
    /// logins that exist or [`Context::secret_set`].
    pub fn save(&mut self, data: Value) {
        self.out.push(FromPlugin::Save { data });
    }

    pub fn notify(&mut self, level: Level, text: impl Into<String>) {
        let text = text.into();
        self.out.push(FromPlugin::Notify { level, text });
    }

    /// Tells Keel how many things run that must be stopped in order, such as
    /// servers. Keel asks before quitting while it is not 0.
    /// `paths` are what they belong to: Keel warns before a change under them.
    /// `message` says what runs, in the user's language.
    pub fn busy(&mut self, count: u32, paths: Vec<String>, message: Option<String>) {
        self.out.push(FromPlugin::Busy {
            count,
            paths,
            message,
        });
    }

    /// Opens an `http` or `https` address in the browser.
    pub fn open_url(&mut self, url: impl Into<String>) {
        self.out.push(FromPlugin::OpenUrl { url: url.into() });
    }

    pub fn copy(&mut self, text: impl Into<String>) {
        self.out.push(FromPlugin::Copy { text: text.into() });
    }

    /// Asks the user for folders; [`Plugin::folder`] gets each one with this `id`.
    pub fn pick_folder(&mut self, id: impl Into<String>) {
        self.out.push(FromPlugin::PickFolder { id: id.into() });
    }

    pub fn open_page(&mut self, page: impl Into<String>) {
        let page = page.into();
        self.out.push(FromPlugin::OpenPage { page });
    }

    /// Opens the tab of a repository listed in Keel.
    pub fn open_repo(&mut self, path: impl Into<PathBuf>) {
        let path = path.into().to_string_lossy().into_owned();
        self.out.push(FromPlugin::OpenRepo { path });
    }

    /// Puts `value` into the field, list or table `node` of the page, side or
    /// [`DIALOG`](protocol::DIALOG) `surface`: text for a text field
    /// or select, a number for a slider, the keys for ticked rows. The `value`
    /// in [`Plugin::view`] is only what an element starts with.
    pub fn set_value(
        &mut self,
        surface: impl Into<String>,
        node: impl Into<String>,
        value: impl Into<Value>,
    ) {
        self.values.push(FromPlugin::SetValue {
            surface: surface.into(),
            node: node.into(),
            value: value.into(),
        });
    }

    /// Lists long work in Keel: a new id starts it, the same one again says how
    /// far it is. Call it as often as you like; the newest is passed on.
    pub fn task(&mut self, task: Task) {
        if let Some(start) = self.tasks.put(task) {
            self.out.push(FromPlugin::Task(start));
        }
    }

    /// Takes a task off the list.
    pub fn task_done(&mut self, id: impl Into<String>) {
        let id = id.into();
        self.tasks.done(&id);
        self.out.push(FromPlugin::TaskDone { id });
    }

    /// Reads what [`Context::secret_set`] stored under `key`.
    pub fn secret_get(
        &mut self,
        key: impl Into<String>,
        done: impl FnOnce(Result<Option<String>, String>) -> M + 'static,
    ) {
        let done = Box::new(|result: Result<Found, _>| done(result.map(|found| found.value)));
        self.secret(SecretOp::Get, key.into(), Vec::new(), None, done);
    }

    /// Reads up to 100 secrets with one request; those not stored are missing.
    pub fn secret_get_many(
        &mut self,
        keys: impl IntoIterator<Item = impl Into<String>>,
        done: impl FnOnce(Result<BTreeMap<String, String>, String>) -> M + 'static,
    ) {
        let keys = keys.into_iter().map(Into::into).collect();
        let done = Box::new(|result: Result<Found, _>| done(result.map(|found| found.values)));
        self.secret(SecretOp::GetMany, String::new(), keys, None, done);
    }

    /// Stores a password or token in the system's keychain, apart from other
    /// plugins. `key` is up to 128 letters, digits, `-`, `_` or `.`; the value
    /// at most 2560 bytes of UTF-16.
    pub fn secret_set(
        &mut self,
        key: impl Into<String>,
        value: impl Into<String>,
        done: impl FnOnce(Result<(), String>) -> M + 'static,
    ) {
        let value = Some(Secret(value.into()));
        let done = Box::new(|result: Result<Found, _>| done(result.map(drop)));
        self.secret(SecretOp::Set, key.into(), Vec::new(), value, done);
    }

    pub fn secret_delete(
        &mut self,
        key: impl Into<String>,
        done: impl FnOnce(Result<(), String>) -> M + 'static,
    ) {
        let done = Box::new(|result: Result<Found, _>| done(result.map(drop)));
        self.secret(SecretOp::Delete, key.into(), Vec::new(), None, done);
    }

    fn secret(
        &mut self,
        op: SecretOp,
        key: String,
        keys: Vec<String>,
        value: Option<Secret>,
        done: Answer<M>,
    ) {
        self.requests += 1;
        let request = self.requests;
        self.asked.insert(request, done);
        self.out.push(FromPlugin::Secret {
            request,
            op,
            key,
            keys,
            value,
        });
    }

    pub fn proxy(&self) -> Proxy<M> {
        Proxy(self.sender.clone())
    }
}

/// Serves Keel over stdin and stdout until Keel closes them.
pub fn run(plugin: impl Plugin) -> io::Result<()> {
    run_on(plugin, io::BufReader::new(io::stdin()), io::stdout().lock())
}

/// [`run`] over any pipes.
pub fn run_on<P: Plugin>(
    plugin: P,
    reader: impl BufRead + Send + 'static,
    writer: impl Write,
) -> io::Result<()> {
    let (sender, receiver) = channel();
    let lines = sender.clone();
    thread::spawn(move || read(reader, lines));
    Runtime {
        plugin,
        writer,
        context: Context {
            language: "en".into(),
            tasks: Pacer::default(),
            requests: 0,
            asked: BTreeMap::new(),
            sender,
            out: Vec::new(),
            values: Vec::new(),
        },
        ready: false,
        sent: Content::default(),
        pages: BTreeMap::new(),
        dialog: None,
        dismissed: None,
        handlers: BTreeMap::new(),
    }
    .serve(receiver)
}

fn read<M>(mut reader: impl BufRead, sender: Sender<Incoming<M>>) {
    let mut line = Vec::new();
    loop {
        line.clear();
        let limit = protocol::MAX_LINE as u64;
        match reader.by_ref().take(limit).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        match serde_json::from_slice(&line) {
            Ok(message) => {
                if sender.send(Incoming::Keel(message)).is_err() {
                    break;
                }
            }
            Err(error) => eprintln!("unreadable message from Keel: {error}"),
        }
    }
    let _ = sender.send(Incoming::Closed);
}

struct Sent {
    id: String,
    title: String,
    ok: Option<String>,
    busy: bool,
    tree: Node,
}

struct Runtime<P: Plugin, W> {
    plugin: P,
    writer: W,
    context: Context<P::Msg>,
    /// Keel has said `ready`: content may follow.
    ready: bool,
    /// What Keel holds.
    sent: Content,
    /// The pages shown, with the tree Keel has.
    pages: BTreeMap<String, Option<Node>>,
    dialog: Option<Sent>,
    /// The dialog the user closed and the plugin still returns.
    dismissed: Option<String>,
    /// By surface.
    handlers: BTreeMap<String, Drawn<P::Msg>>,
}

impl<P: Plugin, W: Write> Runtime<P, W> {
    fn serve(mut self, receiver: Receiver<Incoming<P::Msg>>) -> io::Result<()> {
        loop {
            if let Some(task) = self.context.tasks.due(Instant::now()) {
                self.send(&FromPlugin::Task(task))?;
            }
            let incoming = match self.context.tasks.wait(Instant::now()) {
                Some(wait) => match receiver.recv_timeout(wait) {
                    Ok(incoming) => incoming,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => break,
                },
                None => match receiver.recv() {
                    Ok(incoming) => incoming,
                    Err(_) => break,
                },
            };
            let mut confirmed = None;
            match incoming {
                Incoming::Closed => {
                    self.plugin.closed();
                    break;
                }
                Incoming::Own(msg) => self.plugin.update(msg, &mut self.context),
                Incoming::Keel(ToPlugin::Hello { language, .. }) => {
                    self.plugin.language(&language);
                    self.context.language = language;
                    self.register()?;
                    continue;
                }
                Incoming::Keel(ToPlugin::Language { language }) => {
                    self.plugin.language(&language);
                    self.context.language = language;
                    self.register()?;
                    // Keel has all of it in the language left.
                    self.sent = Content::default();
                    self.pages.values_mut().for_each(|tree| *tree = None);
                    self.dialog = None;
                }
                Incoming::Keel(ToPlugin::Ready { data }) => {
                    self.ready = true;
                    self.plugin.load(data, &mut self.context)
                }
                Incoming::Keel(ToPlugin::Command { command }) => {
                    self.plugin.command(&command, &mut self.context)
                }
                Incoming::Keel(ToPlugin::Folder { id, path }) => {
                    self.plugin
                        .folder(&id, PathBuf::from(path), &mut self.context)
                }
                Incoming::Keel(ToPlugin::Section { section, collapsed }) => {
                    self.plugin.section(&section, collapsed, &mut self.context)
                }
                Incoming::Keel(ToPlugin::Setting { id, value }) => {
                    // Keel shows it: what the plugin makes of it is compared to that.
                    if let Some(shown) = self.sent.settings.get_mut(&id) {
                        shown.clone_from(&value);
                    }
                    self.plugin.setting(&id, value, &mut self.context)
                }
                // Keel asks again when it cannot follow the patches.
                Incoming::Keel(ToPlugin::Show { page }) if page == DIALOG => self.dialog = None,
                Incoming::Keel(ToPlugin::Show { page }) => {
                    self.pages.insert(page, None);
                }
                Incoming::Keel(ToPlugin::Rejected { what, reason }) => {
                    self.plugin.rejected(&what, &reason, &mut self.context)
                }
                Incoming::Keel(ToPlugin::Hide { page }) => {
                    self.pages.remove(&page);
                }
                Incoming::Keel(ToPlugin::Event {
                    surface,
                    node,
                    name,
                    value,
                    dialog,
                    version,
                }) => {
                    if surface == DIALOG && node.is_empty() && name == "ok" {
                        confirmed = Some(dialog.clone());
                    }
                    if let Some(msg) = self.message(&surface, &dialog, version, node, &name, value)
                    {
                        self.plugin.update(msg, &mut self.context);
                    }
                }
                Incoming::Keel(ToPlugin::SecretResult {
                    request,
                    value,
                    values,
                    error,
                }) => {
                    let Some(done) = self.context.asked.remove(&request) else {
                        continue;
                    };
                    let result = match error {
                        Some(error) => Err(error),
                        None => Ok(Found {
                            value: value.map(|secret| secret.0),
                            values: values.into_iter().map(|(k, v)| (k, v.0)).collect(),
                        }),
                    };
                    self.plugin.update(done(result), &mut self.context);
                }
                Incoming::Keel(ToPlugin::CancelTask { id }) => {
                    self.plugin.cancel_task(&id, &mut self.context)
                }
                Incoming::Keel(ToPlugin::Unknown) => continue,
            }
            for message in std::mem::take(&mut self.context.out) {
                self.send(&message)?;
            }
            if self.ready {
                self.update_content()?;
            }
            self.draw_pages()?;
            self.draw_dialog()?;
            if let Some(id) = confirmed {
                self.send(&FromPlugin::DialogAnswered { id })?;
            }
            for message in std::mem::take(&mut self.context.values) {
                self.send(&message)?;
            }
        }
        Ok(())
    }

    fn message(
        &mut self,
        surface: &str,
        of: &str,
        version: u64,
        node: String,
        name: &str,
        value: Value,
    ) -> Option<P::Msg> {
        // What was done in a dialog is not for the one that has taken its place.
        if surface == DIALOG && self.dialog.as_ref().is_none_or(|sent| sent.id != of) {
            return None;
        }
        if surface == DIALOG && node.is_empty() {
            let dialog = self.plugin.dialog()?;
            return match name {
                "ok" => dialog.ok.map(|(_, msg)| msg),
                "cancel" => {
                    // Keel closed it already.
                    self.dialog = None;
                    // A view on its way would open it again.
                    let id = dialog.id.clone();
                    self.context.out.push(FromPlugin::CloseDialog { id });
                    self.dismissed = Some(dialog.id);
                    Some(dialog.cancel)
                }
                _ => None,
            };
        }
        let drawn = self.handlers.get(surface)?;
        // Without a version it is meant for what is there now.
        let (_, handlers) = match version {
            0 => drawn.back()?,
            _ => drawn.iter().find(|(shown, _)| *shown == version)?,
        };
        let handler = handlers.get(&(node, name.to_owned()))?;
        handler(value)
    }

    fn register(&mut self) -> io::Result<()> {
        let message = FromPlugin::Register {
            protocol: protocol::VERSION.into(),
            name: self.plugin.name(),
            version: self.plugin.version(),
            sections: self.plugin.sections(),
            pages: self.plugin.pages(),
            overview: self.plugin.overview(),
            settings: self.plugin.settings(),
            commands: self.plugin.commands(),
        };
        self.send(&message)
    }

    fn update_content(&mut self) -> io::Result<()> {
        let now = self.plugin.content();
        let changed = Content {
            sections: changed(&self.sent.sections, &now.sections),
            marks: changed(&self.sent.marks, &now.marks),
            settings: changed(&self.sent.settings, &now.settings),
            commands: (now.commands != self.sent.commands)
                .then(|| now.commands.clone().unwrap_or_default()),
        };
        if changed != Content::default() {
            self.send(&FromPlugin::Update(changed))?;
            self.sent = now;
        }
        Ok(())
    }

    /// The version of the tree Keel has of a surface.
    fn newest(&self, surface: &str) -> u64 {
        let drawn = self.handlers.get(surface);
        drawn
            .and_then(|drawn| drawn.back())
            .map_or(0, |(version, _)| *version)
    }

    /// Remembers the handlers of the tree just drawn: of the one Keel has if it
    /// did not change, or of a new one.
    fn keep(&mut self, surface: &str, handlers: Handlers<P::Msg>, changed: bool) {
        let version = self.newest(surface);
        let drawn = self.handlers.entry(surface.to_owned()).or_default();
        if !changed {
            drawn.pop_back();
        }
        drawn.push_back((version + u64::from(changed), handlers));
        if drawn.len() > VERSIONS {
            drawn.pop_front();
        }
    }

    fn send(&mut self, message: &FromPlugin) -> io::Result<()> {
        serde_json::to_writer(&mut self.writer, message)?;
        self.writer.write_all(b"\n")?;
        self.writer.flush()
    }

    fn draw_pages(&mut self) -> io::Result<()> {
        let pages: Vec<String> = self.pages.keys().cloned().collect();
        for page in pages {
            let mut handlers = Handlers::new();
            let tree = self.plugin.view(&page).render("~", &mut handlers);
            let version = self.newest(&page);
            let message = match self.pages.get(&page).and_then(Option::as_ref) {
                None => Some(FromPlugin::View {
                    version: version + 1,
                    surface: page.clone(),
                    title: String::new(),
                    ok: None,
                    dialog: String::new(),
                    busy: false,
                    tree: tree.clone(),
                }),
                Some(old) => {
                    let patches = protocol::diff(old, &tree);
                    (!patches.is_empty()).then(|| FromPlugin::Patch {
                        version: version + 1,
                        surface: page.clone(),
                        patches,
                    })
                }
            };
            self.keep(&page, handlers, message.is_some());
            if let Some(message) = message {
                self.send(&message)?;
                self.pages.insert(page, Some(tree));
            }
        }
        Ok(())
    }

    fn draw_dialog(&mut self) -> io::Result<()> {
        let dialog = self.plugin.dialog();
        if dialog.is_none() {
            self.dismissed = None;
        }
        let Some(dialog) = dialog.filter(|d| self.dismissed.as_ref() != Some(&d.id)) else {
            if let Some(Sent { id, .. }) = self.dialog.take() {
                self.send(&FromPlugin::CloseDialog { id })?;
            }
            return Ok(());
        };
        let mut handlers = Handlers::new();
        let tree = dialog.body.render("~", &mut handlers);
        let version = self.newest(DIALOG);
        let ok = dialog.ok.map(|(label, _)| label);
        let message = match &self.dialog {
            Some(old)
                if old.id == dialog.id
                    && old.title == dialog.title
                    && old.ok == ok
                    && old.busy == dialog.busy =>
            {
                let patches = protocol::diff(&old.tree, &tree);
                (!patches.is_empty()).then(|| FromPlugin::Patch {
                    version: version + 1,
                    surface: DIALOG.into(),
                    patches,
                })
            }
            _ => Some(FromPlugin::View {
                version: version + 1,
                surface: DIALOG.into(),
                title: dialog.title.clone(),
                ok: ok.clone(),
                dialog: dialog.id.clone(),
                busy: dialog.busy,
                tree: tree.clone(),
            }),
        };
        self.keep(DIALOG, handlers, message.is_some());
        if let Some(message) = message {
            self.send(&message)?;
            self.dialog = Some(Sent {
                id: dialog.id,
                title: dialog.title,
                busy: dialog.busy,
                ok,
                tree,
            });
        }
        Ok(())
    }
}

/// The parts that differ from what was sent. One that is gone is sent empty, so
/// that Keel does not go on showing it.
fn changed<T: Clone + Default + PartialEq>(
    sent: &BTreeMap<String, T>,
    now: &BTreeMap<String, T>,
) -> BTreeMap<String, T> {
    let gone = sent.keys().filter(|key| !now.contains_key(*key));
    now.iter()
        .filter(|(key, value)| sent.get(*key) != Some(value))
        .map(|(key, value)| (key.clone(), value.clone()))
        .chain(gone.map(|key| (key.clone(), T::default())))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::io::BufReader;

    use serde_json::{Value, json};

    use super::*;
    use crate::element::{Widget as _, text};

    #[derive(Default)]
    struct Listed {
        language: String,
        name: String,
    }

    impl Plugin for Listed {
        type Msg = ();

        fn name(&self) -> String {
            "Listed".into()
        }

        fn language(&mut self, language: &str) {
            self.language = language.into();
        }

        fn pages(&self) -> Vec<Page> {
            vec![Page::new("p", self.language.clone())]
        }

        fn sections(&self) -> Vec<Section> {
            vec![Section::new("s", "S"), Section::new("fixed", "Fixed")]
        }

        fn content(&self) -> Content {
            let entries = |title: &str| protocol::SectionContent {
                collapsed: false,
                entries: vec![protocol::Entry::new("e", title)],
            };
            let mut content = Content::default();
            content.sections.insert("s".into(), entries(&self.name));
            content.sections.insert("fixed".into(), entries("same"));
            content
        }

        fn load(&mut self, data: Value, _cx: &mut Context<()>) {
            self.name = data.as_str().unwrap_or_default().into();
        }

        fn command(&mut self, command: &str, cx: &mut Context<()>) {
            if command == "clear" {
                cx.set_value("p", "name", "");
            }
            self.name = command.into();
        }

        fn update(&mut self, _msg: (), _cx: &mut Context<()>) {}

        fn view(&self, _page: &str) -> Element<()> {
            text(self.name.clone())
        }
    }

    fn said(script: &[Value]) -> Vec<Value> {
        let input: String = script.iter().map(|line| format!("{line}\n")).collect();
        let mut output = Vec::new();
        run_on(Listed::default(), io::Cursor::new(input), &mut output).unwrap();
        BufReader::new(output.as_slice())
            .lines()
            .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
            .collect()
    }

    fn kinds(said: &[Value]) -> Vec<&str> {
        said.iter().map(|m| m["type"].as_str().unwrap()).collect()
    }

    /// The element must be what the plugin means before its value is set.
    #[test]
    fn a_value_is_set_after_the_tree_that_holds_it() {
        let said = said(&[
            json!({"type": "hello", "protocol": "0.2", "language": "en"}),
            json!({"type": "show", "page": "p"}),
            json!({"type": "command", "command": "clear"}),
        ]);
        assert_eq!(kinds(&said), ["register", "view", "patch", "set_value"]);
        assert_eq!(
            (&said[3]["surface"], &said[3]["node"], &said[3]["value"]),
            (&json!("p"), &json!("name"), &json!(""))
        );
    }

    /// Its dialog is the one the last command named.
    #[derive(Default)]
    struct Asking {
        dialog: String,
    }

    impl Plugin for Asking {
        type Msg = ();

        fn name(&self) -> String {
            "Asking".into()
        }

        fn command(&mut self, command: &str, _cx: &mut Context<()>) {
            self.dialog = command.into();
        }

        fn update(&mut self, _msg: (), _cx: &mut Context<()>) {}

        fn view(&self, _page: &str) -> Element<()> {
            text("")
        }

        fn dialog(&self) -> Option<Dialog<()>> {
            let id = &self.dialog;
            (id != "none").then(|| Dialog::new(id.clone(), "Title", (), text("")).ok("OK", ()))
        }
    }

    #[test]
    fn a_dismissed_dialog_stays_away_until_it_is_no_longer_wanted() {
        let command = |id: &str| json!({"type": "command", "command": id});
        let answer = |name: &str, dialog: &str| {
            json!({"type": "event", "surface": "dialog", "node": "", "name": name,
                "dialog": dialog})
        };
        let script = [
            json!({"type": "hello", "protocol": "0.2", "language": "en"}),
            command("a"),
            answer("cancel", "a"),
            command("b"),
            answer("ok", "b"),
            command("a"),
            command("a"),
            command("none"),
            command("a"),
        ];
        let input: String = script.iter().map(|line| format!("{line}\n")).collect();
        let mut output = Vec::new();
        run_on(Asking::default(), io::Cursor::new(input), &mut output).unwrap();
        let said: Vec<(String, String)> = BufReader::new(output.as_slice())
            .lines()
            .skip(1)
            .map(|line| {
                let m: Value = serde_json::from_str(&line.unwrap()).unwrap();
                let id = m.get("dialog").or(m.get("id")).unwrap();
                (
                    m["type"].as_str().unwrap().into(),
                    id.as_str().unwrap().into(),
                )
            })
            .collect();
        let said: Vec<(&str, &str)> = said.iter().map(|(k, id)| (&**k, &**id)).collect();
        assert_eq!(
            said,
            [
                ("view", "a"),
                // Also a view sent before Keel's cancel arrived is closed by it.
                ("close_dialog", "a"),
                ("view", "b"),
                ("dialog_answered", "b"),
                // The dismissed one is wanted again: the other one goes.
                ("close_dialog", "b"),
                ("view", "a"),
            ]
        );
    }

    /// Rows without ids of their own, each with a button that deletes it.
    struct Rows(Vec<&'static str>);

    impl Plugin for Rows {
        type Msg = &'static str;

        fn name(&self) -> String {
            "Rows".into()
        }

        fn update(&mut self, msg: &'static str, _cx: &mut Context<&'static str>) {
            self.0.retain(|row| *row != msg);
        }

        fn view(&self, _page: &str) -> Element<&'static str> {
            let rows = self.0.iter().map(|&row| {
                crate::element::div()
                    .on_click(row)
                    .child(crate::element::text(row))
            });
            crate::element::div().children(rows)
        }
    }

    #[test]
    fn a_click_reaches_what_was_clicked() {
        let show = json!({"type": "show", "page": "p"});
        let click = |node: &str, version: u64| {
            json!({"type": "event", "surface": "p", "node": node, "name": "on_click",
                "version": version})
        };
        let rows = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l"];
        let mut script = vec![
            json!({"type": "hello", "protocol": "0.2", "language": "en"}),
            show,
        ];
        // Version 1 is drawn: delete "a", then click what showed "b" in it.
        script.push(click("~.0", 1));
        script.push(click("~.1", 1));
        // Nine trees on, version 1 is forgotten.
        script.extend((3..11).map(|version| click("~.0", version)));
        script.push(click("~.1", 1));
        let input: String = script.iter().map(|line| format!("{line}\n")).collect();
        let mut output = Vec::new();
        run_on(Rows(rows.to_vec()), io::Cursor::new(input), &mut output).unwrap();
        let mut tree = None;
        let mut versions = Vec::new();
        for line in BufReader::new(output.as_slice()).lines() {
            match serde_json::from_str(&line.unwrap()).unwrap() {
                FromPlugin::View {
                    tree: shown,
                    version,
                    ..
                } => {
                    tree = Some(shown);
                    versions.push(version);
                }
                FromPlugin::Patch {
                    patches, version, ..
                } => {
                    protocol::apply(tree.as_mut().unwrap(), patches).unwrap();
                    versions.push(version);
                }
                _ => {}
            }
        }
        assert_eq!(versions, (1..=11).collect::<Vec<u64>>());
        let labels: Vec<_> = tree
            .unwrap()
            .children
            .iter()
            .map(|row| row.children[0].text("text").unwrap().to_owned())
            .collect();
        // "a" and "b", then the first of the rest eight times.
        assert_eq!(labels, ["k", "l"]);
    }

    #[test]
    fn a_hidden_page_is_not_drawn_until_it_is_shown_again() {
        let command = |name: &str| json!({"type": "command", "command": name});
        let show = json!({"type": "show", "page": "p"});
        let said = said(&[
            json!({"type": "hello", "protocol": "0.2", "language": "en"}),
            show.clone(),
            json!({"type": "hide", "page": "p"}),
            command("a"),
            show,
        ]);
        assert_eq!(kinds(&said), ["register", "view", "view"]);
        assert_eq!(said[2]["tree"]["props"]["text"], "a");
    }

    #[test]
    fn a_new_language_says_everything_again() {
        let said = said(&[
            json!({"type": "hello", "protocol": "0.2", "language": "en"}),
            json!({"type": "ready", "data": "first"}),
            json!({"type": "show", "page": "p"}),
            json!({"type": "language", "language": "de"}),
        ]);
        assert_eq!(
            kinds(&said),
            ["register", "update", "view", "register", "update", "view"]
        );
        assert_eq!(said[3]["pages"][0]["title"], "de");
        assert_eq!(said[4]["sections"], said[1]["sections"]);
    }

    #[test]
    fn shows_the_dialog_whole_when_keel_asks_again() {
        let script = [
            json!({"type": "hello", "protocol": "0.2", "language": "en"}),
            json!({"type": "command", "command": "a"}),
            json!({"type": "show", "page": "dialog"}),
        ];
        let input: String = script.iter().map(|line| format!("{line}\n")).collect();
        let mut output = Vec::new();
        run_on(Asking::default(), io::Cursor::new(input), &mut output).unwrap();
        let said: Vec<Value> = BufReader::new(output.as_slice())
            .lines()
            .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
            .collect();
        assert_eq!(kinds(&said), ["register", "view", "view"]);
        assert_eq!(said[2]["surface"], "dialog");
    }

    /// Two tasks that report far more often than Keel takes.
    struct Busy;

    impl Plugin for Busy {
        type Msg = ();

        fn name(&self) -> String {
            "Busy".into()
        }

        fn command(&mut self, command: &str, cx: &mut Context<()>) {
            if command == "start" {
                cx.task(Task::new("a", "A"));
                cx.task(Task::new("b", "B"));
            }
            for step in 1..=50 {
                cx.task(Task::new("a", "A").progress(step as f32 / 50.));
                cx.task(Task::new("b", "B").progress(step as f32 / 50.));
            }
            if command == "end" {
                cx.task_done("a");
            }
        }

        fn cancel_task(&mut self, id: &str, cx: &mut Context<()>) {
            cx.task_done(id);
        }

        fn update(&mut self, _msg: (), _cx: &mut Context<()>) {}

        fn view(&self, _page: &str) -> Element<()> {
            text("")
        }
    }

    #[test]
    fn paces_progress_and_takes_turns() {
        let (input, mut keel) = io::pipe().unwrap();
        let (output, writer) = io::pipe().unwrap();
        let plugin = thread::spawn(move || run_on(Busy, BufReader::new(input), writer));
        let mut lines = BufReader::new(output).lines();
        let mut send = move |line: Value| writeln!(keel, "{line}").unwrap();
        let mut next = move || {
            let line = lines.next()?.unwrap();
            let message: Value = serde_json::from_str(&line).unwrap();
            let id = message["id"].as_str().unwrap_or_default().to_owned();
            Some((message["type"].as_str().unwrap().to_owned(), id, message))
        };
        let command = |command: &str| json!({"type": "command", "command": command});
        send(json!({"type": "hello", "protocol": "0.2", "language": "en"}));
        next();
        send(command("start"));
        for id in ["a", "b"] {
            let (kind, of, message) = next().unwrap();
            assert_eq!(
                (&*kind, &*of, &message["progress"]),
                ("task", id, &Value::Null)
            );
        }
        let mut paced = |id: &str| {
            let (kind, of, message) = next().unwrap();
            assert_eq!((&*kind, &*of), ("task", id));
            assert_eq!(message["progress"], 1.0);
            std::time::Instant::now()
        };
        let first = paced("a");
        assert!(paced("b") - first >= std::time::Duration::from_millis(90));
        send(command("end"));
        let (kind, of, _) = next().unwrap();
        assert_eq!((&*kind, &*of), ("task_done", "a"), "done does not wait");
        let (kind, of, _) = next().unwrap();
        assert_eq!((&*kind, &*of), ("task", "b"), "a says nothing after done");
        send(json!({"type": "cancel_task", "id": "b"}));
        let (kind, of, _) = next().unwrap();
        assert_eq!((&*kind, &*of), ("task_done", "b"));
        drop(send);
        assert!(next().is_none());
        plugin.join().unwrap().unwrap();
    }

    /// Asks for one of each on a command and says what it hears.
    struct Keeper;

    #[allow(dead_code, reason = "read through `Debug` only")]
    #[derive(Clone, Debug)]
    enum Heard {
        Got(Result<Option<String>, String>),
        Set(Result<(), String>),
        Deleted(Result<(), String>),
    }

    impl Plugin for Keeper {
        type Msg = Heard;

        fn name(&self) -> String {
            "Keeper".into()
        }

        fn command(&mut self, _command: &str, cx: &mut Context<Heard>) {
            cx.secret_get("a", Heard::Got);
            cx.secret_set("b", "v", Heard::Set);
            cx.secret_delete("c", Heard::Deleted);
        }

        fn update(&mut self, msg: Heard, cx: &mut Context<Heard>) {
            cx.notify(Level::Info, format!("{msg:?}"));
        }

        fn view(&self, _page: &str) -> Element<Heard> {
            text("")
        }
    }

    #[test]
    fn answers_each_request_for_a_secret_once() {
        let answer = |request: u64, value: Value, error: Value| {
            json!({"type": "secret_result", "request": request, "value": value,
                "error": error})
        };
        let script = [
            json!({"type": "hello", "protocol": "0.2", "language": "en"}),
            json!({"type": "command", "command": "go"}),
            answer(3, Value::Null, Value::Null),
            answer(1, json!("x"), Value::Null),
            answer(99, Value::Null, Value::Null),
            answer(1, json!("y"), Value::Null),
            answer(2, Value::Null, json!("locked")),
        ];
        let input: String = script.iter().map(|line| format!("{line}\n")).collect();
        let mut output = Vec::new();
        run_on(Keeper, io::Cursor::new(input), &mut output).unwrap();
        let said: Vec<Value> = BufReader::new(output.as_slice())
            .lines()
            .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
            .collect();
        assert_eq!(
            said[1..4],
            [
                json!({"type": "secret", "request": 1, "op": "get", "key": "a"}),
                json!({"type": "secret", "request": 2, "op": "set", "key": "b", "value": "v"}),
                json!({"type": "secret", "request": 3, "op": "delete", "key": "c"}),
            ]
        );
        let heard: Vec<_> = said[4..].iter().map(|m| m["text"].as_str()).collect();
        assert_eq!(
            heard,
            [
                Some("Deleted(Ok(()))"),
                Some("Got(Ok(Some(\"x\")))"),
                Some("Set(Err(\"locked\"))"),
            ]
        );
    }

    #[test]
    fn registers_once_and_updates_what_changed() {
        let said = said(&[
            json!({"type": "hello", "protocol": "0.2", "language": "en"}),
            json!({"type": "ready", "data": "first"}),
            json!({"type": "command", "command": "second"}),
            json!({"type": "command", "command": "second"}),
        ]);
        assert_eq!(kinds(&said), ["register", "update", "update"]);
        assert!(!said[0].to_string().contains("\"entries\""), "{}", said[0]);
        assert_eq!(said[1]["sections"]["s"]["entries"][0]["title"], "first");
        assert_eq!(said[1]["sections"]["fixed"]["entries"][0]["title"], "same");
        assert_eq!(said[2]["sections"]["s"]["entries"][0]["title"], "second");
        assert_eq!(said[2]["sections"].as_object().unwrap().len(), 1);
    }

    /// Keeps what it was told and allows at most 100.
    #[derive(Default)]
    struct Clamping {
        max: u64,
    }

    impl Plugin for Clamping {
        type Msg = ();

        fn name(&self) -> String {
            "Clamping".into()
        }

        fn content(&self) -> Content {
            let mut content = Content::default();
            content.settings.insert("max".into(), self.max.into());
            content
        }

        fn load(&mut self, _data: Value, _cx: &mut Context<()>) {
            self.max = 100;
        }

        fn setting(&mut self, _id: &str, value: Value, _cx: &mut Context<()>) {
            self.max = value.as_u64().unwrap_or_default().min(100);
        }

        fn update(&mut self, _msg: (), _cx: &mut Context<()>) {}

        fn view(&self, _page: &str) -> Element<()> {
            text("")
        }
    }

    fn talk(plugin: impl Plugin, script: &[Value]) -> Vec<Value> {
        let input: String = script.iter().map(|line| format!("{line}\n")).collect();
        let mut output = Vec::new();
        run_on(plugin, io::Cursor::new(input), &mut output).unwrap();
        BufReader::new(output.as_slice())
            .lines()
            .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
            .collect()
    }

    #[test]
    fn says_again_a_setting_it_did_not_take_as_typed() {
        let said = talk(
            Clamping::default(),
            &[
                json!({"type": "hello", "protocol": "0.2", "language": "en"}),
                json!({"type": "ready", "data": null}),
                json!({"type": "setting", "id": "max", "value": 999}),
            ],
        );
        assert_eq!(kinds(&said), ["register", "update", "update"]);
        assert_eq!(said[2]["settings"]["max"], 100);
    }

    struct Gathering;

    impl Plugin for Gathering {
        type Msg = Result<BTreeMap<String, String>, String>;

        fn name(&self) -> String {
            "Gathering".into()
        }

        fn command(&mut self, _command: &str, cx: &mut Context<Self::Msg>) {
            cx.secret_get_many(["a", "b"], |found| found);
        }

        fn update(&mut self, msg: Self::Msg, cx: &mut Context<Self::Msg>) {
            cx.notify(Level::Info, format!("{msg:?}"));
        }

        fn view(&self, _page: &str) -> Element<Self::Msg> {
            text("")
        }
    }

    #[test]
    fn reads_several_secrets_with_one_request() {
        let said = talk(
            Gathering,
            &[
                json!({"type": "hello", "protocol": "0.2", "language": "en"}),
                json!({"type": "command", "command": "go"}),
                json!({"type": "secret_result", "request": 1, "values": {"a": "x"}}),
            ],
        );
        assert_eq!(
            said[1],
            json!({"type": "secret", "request": 1, "op": "get_many", "keys": ["a", "b"]})
        );
        assert_eq!(said[2]["text"], "Ok({\"a\": \"x\"})");
    }

    /// Says what it was refused.
    struct Told;

    impl Plugin for Told {
        type Msg = ();

        fn name(&self) -> String {
            "Told".into()
        }

        fn rejected(&mut self, what: &str, reason: &str, cx: &mut Context<()>) {
            cx.notify(Level::Error, format!("{what}: {reason}"));
        }

        fn update(&mut self, _msg: (), _cx: &mut Context<()>) {}

        fn view(&self, _page: &str) -> Element<()> {
            text("")
        }
    }

    #[test]
    fn hands_the_plugin_what_keel_refused() {
        let said = talk(
            Told,
            &[
                json!({"type": "hello", "protocol": "0.2", "language": "en"}),
                json!({"type": "rejected", "what": "copy", "reason": "too long"}),
            ],
        );
        assert_eq!(kinds(&said), ["register", "notify"]);
        assert_eq!(said[1]["text"], "copy: too long");
    }
}
