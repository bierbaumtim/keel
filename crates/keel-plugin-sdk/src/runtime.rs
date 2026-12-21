//! The loop of a plugin: read a message, update, send what changed.

use std::collections::BTreeMap;
use std::io::{self, BufRead, Read as _, Write};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use keel_plugin_protocol as protocol;
use keel_plugin_protocol::{DIALOG, FromPlugin, Item, Level, Node, Setting, ToPlugin};
use serde_json::Value;

use crate::element::{Element, Handlers, IntoElement};

pub trait Plugin {
    /// Cloned into events; `Send` so that other threads can report progress.
    type Msg: Clone + Send + 'static;

    fn name(&self) -> String;

    /// Entries of the command center.
    fn commands(&self) -> Vec<Item> {
        Vec::new()
    }

    /// Entries of the sidebar.
    fn pages(&self) -> Vec<Item> {
        Vec::new()
    }

    /// Sides it adds to the Overview, next to Git. [`Plugin::view`] draws each by
    /// its id, which must not be the id of a page.
    fn overview(&self) -> Vec<Item> {
        Vec::new()
    }

    /// Settings for Keel's settings page, under the plugin's name; with what they
    /// are now. [`Plugin::setting`] hears of each change.
    fn settings(&self) -> Vec<Setting> {
        Vec::new()
    }

    /// The user changed the setting `id` to `value`, a string, a number or a
    /// boolean as its kind says. Keep it and [`Context::save`] it.
    fn setting(&mut self, _id: &str, _value: Value, _cx: &mut Context<Self::Msg>) {}

    /// What was last saved; `Null` the first time.
    fn load(&mut self, _data: Value, _cx: &mut Context<Self::Msg>) {}

    fn command(&mut self, _command: &str, _cx: &mut Context<Self::Msg>) {}

    /// A folder the user chose after [`Context::pick_folder`].
    fn folder(&mut self, _id: &str, _path: PathBuf, _cx: &mut Context<Self::Msg>) {}

    /// The user folded or unfolded a section of the sidebar. Keep it and return it
    /// from [`Plugin::pages`] with [`Item::section_collapsed`].
    fn section(&mut self, _section: &str, _collapsed: bool, _cx: &mut Context<Self::Msg>) {}

    /// Keel closed the input: stop what runs, then return. Keel waits for this
    /// as long as the last [`Context::busy`] said it must.
    fn closed(&mut self) {}

    fn update(&mut self, msg: Self::Msg, cx: &mut Context<Self::Msg>);

    fn view(&self, page: &str) -> Element<Self::Msg>;

    /// The dialog to show, if the state calls for one.
    fn dialog(&self) -> Option<Dialog<Self::Msg>> {
        None
    }
}

/// A dialog over Keel's window.
pub struct Dialog<M> {
    title: String,
    ok: Option<(String, M)>,
    cancel: M,
    body: Element<M>,
}

impl<M: 'static> Dialog<M> {
    /// `cancel` comes when the user dismisses it; it is closed already then.
    pub fn new(title: impl Into<String>, cancel: M, body: impl IntoElement<M>) -> Self {
        Self {
            title: title.into(),
            ok: None,
            cancel,
            body: body.into_element(),
        }
    }

    /// The confirming button. The dialog stays until [`Plugin::dialog`]
    /// returns `None`, so the plugin can check first and show what is wrong.
    pub fn ok(mut self, label: impl Into<String>, msg: M) -> Self {
        self.ok = Some((label.into(), msg));
        self
    }
}

/// What was last said in `register`: commands, pages, overview sides, settings.
type Registered = (Vec<Item>, Vec<Item>, Vec<Item>, Vec<Setting>);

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

/// What a plugin can ask of Keel.
pub struct Context<M> {
    language: String,
    sender: Sender<Incoming<M>>,
    out: Vec<FromPlugin>,
}

impl<M> Context<M> {
    /// The language Keel is shown in, such as `de`.
    pub fn language(&self) -> &str {
        &self.language
    }

    /// Stores the plugin's data where Keel keeps its own. No passwords: use the
    /// system's keychain or logins that exist.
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
            sender,
            out: Vec::new(),
        },
        registered: None,
        pages: BTreeMap::new(),
        dialog: None,
        dismissed: false,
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
    title: String,
    ok: Option<String>,
    tree: Node,
}

struct Runtime<P: Plugin, W> {
    plugin: P,
    writer: W,
    context: Context<P::Msg>,
    registered: Option<Registered>,
    /// The pages shown, with the tree Keel has.
    pages: BTreeMap<String, Option<Node>>,
    dialog: Option<Sent>,
    /// The user closed the dialog and the plugin still returns one.
    dismissed: bool,
    /// By surface.
    handlers: BTreeMap<String, Handlers<P::Msg>>,
}

impl<P: Plugin, W: Write> Runtime<P, W> {
    fn serve(mut self, receiver: Receiver<Incoming<P::Msg>>) -> io::Result<()> {
        for incoming in receiver {
            let mut confirmed = false;
            match incoming {
                Incoming::Closed => {
                    self.plugin.closed();
                    break;
                }
                Incoming::Own(msg) => self.plugin.update(msg, &mut self.context),
                Incoming::Keel(ToPlugin::Hello { language, .. }) => {
                    self.context.language = language;
                    self.register()?;
                    continue;
                }
                Incoming::Keel(ToPlugin::Ready { data }) => {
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
                    self.plugin.setting(&id, value, &mut self.context)
                }
                Incoming::Keel(ToPlugin::Show { page }) => {
                    self.pages.insert(page, None);
                }
                Incoming::Keel(ToPlugin::Event {
                    surface,
                    node,
                    name,
                    value,
                }) => {
                    confirmed = surface == DIALOG && node.is_empty() && name == "ok";
                    if let Some(msg) = self.message(&surface, node, &name, value) {
                        self.plugin.update(msg, &mut self.context);
                    }
                }
                Incoming::Keel(ToPlugin::Unknown) => continue,
            }
            for message in std::mem::take(&mut self.context.out) {
                self.send(&message)?;
            }
            let now = (
                self.plugin.commands(),
                self.plugin.pages(),
                self.plugin.overview(),
                self.plugin.settings(),
            );
            if self.registered.as_ref() != Some(&now) {
                self.register()?;
            }
            self.draw_pages()?;
            self.draw_dialog(confirmed)?;
        }
        Ok(())
    }

    fn message(&mut self, surface: &str, node: String, name: &str, value: Value) -> Option<P::Msg> {
        if surface == DIALOG && node.is_empty() {
            let dialog = self.plugin.dialog()?;
            return match name {
                "ok" => dialog.ok.map(|(_, msg)| msg),
                "cancel" => {
                    // Keel closed it already.
                    self.dialog = None;
                    self.dismissed = true;
                    Some(dialog.cancel)
                }
                _ => None,
            };
        }
        let handler = self.handlers.get(surface)?.get(&(node, name.to_owned()))?;
        handler(value)
    }

    fn register(&mut self) -> io::Result<()> {
        let (commands, pages, overview, settings) = (
            self.plugin.commands(),
            self.plugin.pages(),
            self.plugin.overview(),
            self.plugin.settings(),
        );
        self.registered = Some((
            commands.clone(),
            pages.clone(),
            overview.clone(),
            settings.clone(),
        ));
        self.send(&FromPlugin::Register {
            protocol: protocol::VERSION.into(),
            name: self.plugin.name(),
            commands,
            pages,
            overview,
            settings,
        })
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
            self.handlers.insert(page.clone(), handlers);
            let message = match self.pages.get(&page).and_then(Option::as_ref) {
                None => Some(FromPlugin::View {
                    surface: page.clone(),
                    title: String::new(),
                    ok: None,
                    tree: tree.clone(),
                }),
                Some(old) => {
                    let patches = protocol::diff(old, &tree);
                    (!patches.is_empty()).then(|| FromPlugin::Patch {
                        surface: page.clone(),
                        patches,
                    })
                }
            };
            if let Some(message) = message {
                self.send(&message)?;
                self.pages.insert(page, Some(tree));
            }
        }
        Ok(())
    }

    /// `confirmed`: Keel waits for an answer to its OK button.
    fn draw_dialog(&mut self, confirmed: bool) -> io::Result<()> {
        let Some(dialog) = self.plugin.dialog() else {
            self.dismissed = false;
            if self.dialog.take().is_some() {
                self.send(&FromPlugin::CloseDialog)?;
            }
            return Ok(());
        };
        if self.dismissed {
            return Ok(());
        }
        let mut handlers = Handlers::new();
        let tree = dialog.body.render("~", &mut handlers);
        self.handlers.insert(DIALOG.into(), handlers);
        let ok = dialog.ok.map(|(label, _)| label);
        let message = match &self.dialog {
            Some(old) if !confirmed && old.title == dialog.title && old.ok == ok => {
                let patches = protocol::diff(&old.tree, &tree);
                (!patches.is_empty()).then(|| FromPlugin::Patch {
                    surface: DIALOG.into(),
                    patches,
                })
            }
            _ => Some(FromPlugin::View {
                surface: DIALOG.into(),
                title: dialog.title.clone(),
                ok: ok.clone(),
                tree: tree.clone(),
            }),
        };
        if let Some(message) = message {
            self.send(&message)?;
            self.dialog = Some(Sent {
                title: dialog.title,
                ok,
                tree,
            });
        }
        Ok(())
    }
}
