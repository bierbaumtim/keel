//! What plugins add to the menu bar, and the keys of their commands.

use gpui_kit::component::GlobalState;
use gpui_kit::*;
use rust_i18n::t;

use super::super::Keel;
use crate::config::Tab;

actions!(keel, [Quit, ShowSettings]);

/// An entry of a plugin in the menu bar.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = keel, no_json)]
pub struct Choose {
    pub(super) plugin: String,
    pub(super) id: String,
    pub(super) page: bool,
}

/// The menu bar's actions work wherever the focus is.
pub(in crate::view) fn bind(cx: &mut Context<Keel>) {
    if cfg!(target_os = "macos") {
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
    }
    let keel = cx.weak_entity();
    App::on_action(cx, move |_: &Quit, cx| {
        let may = keel.update(cx, |this, cx| {
            let may = this.may_close(cx);
            if may {
                this.keep_drafts(cx);
            }
            may
        });
        if may.unwrap_or(true) {
            cx.quit();
        }
    });
    let keel = cx.weak_entity();
    App::on_action(cx, move |_: &ShowSettings, cx| {
        let _ = keel.update(cx, |this, cx| {
            this.host.opens.push(Tab::Settings);
            cx.notify();
        });
    });
    let keel = cx.weak_entity();
    App::on_action(cx, move |choice: &Choose, cx| {
        let _ = keel.update(cx, |this, cx| {
            if this.dialog_open(cx) {
                return;
            }
            if choice.page {
                this.host.opens.push(Tab::Plugin {
                    plugin: choice.plugin.clone(),
                    page: choice.id.clone(),
                });
                cx.notify();
            } else {
                this.plugin_command(&choice.plugin, choice.id.clone(), cx);
            }
        });
    });
}

pub(super) fn host() -> OperatingSystem {
    if cfg!(target_os = "macos") {
        OperatingSystem::Mac
    } else {
        OperatingSystem::Windows
    }
}

/// The keys of a command. They need Cmd or Ctrl, so that they never stand
/// in the way of typing.
fn shortcut(keys: &str) -> Option<Keystroke> {
    let stroke = Keystroke::parse_with_os(keys, host()).ok()?;
    let held = stroke.modifiers;
    // Alt alone types characters on many layouts.
    (held.control || held.platform).then_some(stroke)
}

/// Whether Keel or its text fields use these keys already.
fn taken(stroke: &Keystroke) -> bool {
    let held = stroke.modifiers;
    let main = if cfg!(target_os = "macos") {
        held.platform
    } else {
        held.control
    };
    let key = stroke.key.as_str();
    if held.control && key == "tab" {
        return true;
    }
    if !main || held.alt {
        return false;
    }
    if held.shift {
        matches!(key, "f" | "l" | "p" | "z")
    } else {
        matches!(
            key,
            "k" | "," | "w" | "r" | "b" | "q" | "c" | "v" | "x" | "a" | "z"
        ) || key.parse::<u8>().is_ok()
    }
}

/// `None` if the keys of a command can be used.
pub(super) fn unusable(keys: &str, cx: &App) -> Option<String> {
    match shortcut(keys) {
        // Also what a text field or another widget has bound.
        Some(stroke)
            if !taken(&stroke)
                && cx
                    .all_bindings_for_input(std::slice::from_ref(&stroke))
                    .is_empty() =>
        {
            None
        }
        _ => Some(t!("plugin_shortcut", keys = keys).into()),
    }
}

impl Keel {
    /// Whether a dialog or the palette is open: nothing may run behind them.
    fn dialog_open(&self, cx: &App) -> bool {
        self.quit_asked
            || self.confirm.is_some()
            || self.clone.is_some()
            || self.host.install.is_some()
            || self.asking()
            || self.palette.is_some()
            || self
                .shown_repo()
                .is_some_and(|view| view.read(cx).dialog_open())
    }

    /// The command a key press stands for.
    pub(in crate::view) fn plugin_shortcut(&self, pressed: &Keystroke) -> Option<(String, String)> {
        let running = self.host.loaded.iter().filter(|(_, l)| l.process.is_some());
        running
            .flat_map(|(id, loaded)| loaded.all_commands().map(move |item| (id, item)))
            .find(|(_, item)| {
                let keys = item.shortcut.as_deref().and_then(shortcut);
                keys.is_some_and(|keys| {
                    !taken(&keys) && keys.key == pressed.key && keys.modifiers == pressed.modifiers
                })
            })
            .map(|(id, item)| (id.clone(), item.id.clone()))
    }

    /// Builds the menu bar: of the system on macOS, in the title bar elsewhere.
    pub(in crate::view) fn set_menus(&mut self, cx: &mut Context<Self>) {
        let menus = || {
            let plugins: Vec<MenuItem> = self
                .host
                .loaded
                .iter()
                .filter(|(_, l)| {
                    l.process.is_some()
                        && (l.titles().next().is_some() || l.all_commands().next().is_some())
                })
                .map(|(id, loaded)| {
                    let choose = |item: &str, title: &str, page: bool| {
                        let choice = Choose {
                            plugin: id.clone(),
                            id: item.to_owned(),
                            page,
                        };
                        MenuItem::action(title.to_owned(), choice)
                    };
                    let pages = loaded
                        .titles()
                        .map(|(page, title)| choose(page, title, true));
                    let between = (loaded.titles().next().is_some()
                        && loaded.all_commands().next().is_some())
                    .then(MenuItem::separator);
                    let commands = loaded
                        .all_commands()
                        .map(|item| choose(&item.id, &item.title, false));
                    let name = self.plugin_name(id);
                    MenuItem::submenu(Menu::new(name).items(pages.chain(between).chain(commands)))
                })
                .collect();
            // Elsewhere the title bar already shows Keel's icon and name.
            let title = if cfg!(target_os = "macos") {
                SharedString::from("Keel")
            } else {
                t!("menu_file").to_string().into()
            };
            let keel = Menu::new(title).items([
                MenuItem::action(t!("settings").to_string(), ShowSettings),
                MenuItem::separator(),
                MenuItem::action(t!("quit").to_string(), Quit),
            ]);
            let plugins =
                (!plugins.is_empty()).then(|| Menu::new(t!("plugins").to_string()).items(plugins));
            std::iter::once(keel).chain(plugins).collect::<Vec<_>>()
        };
        let (system, drawn) = (menus(), menus());
        cx.set_menus(system);
        GlobalState::global_mut(cx).set_app_menus(drawn.into_iter().map(Menu::owned).collect());
        if let Some(bar) = &self.menu_bar {
            bar.update(cx, |bar, cx| bar.reload(cx));
        }
    }
}
