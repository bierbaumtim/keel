//! Server groups: a saved list of servers shown as one grid of consoles.

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rust_i18n::t;

use super::Keel;
use super::command::{Cmd, Entry};
use super::servers::ServerAction;
use super::shell::Tab;
use super::style::{Lucide, OffIf as _, icon, panel, tone};
use crate::config::ServerGroup;

/// A tile of a grid that scrolls.
const TILE_HEIGHT: f32 = 280.;

/// Columns of the grid for `count` tiles: the square root rounded up, at most
/// three. The last row is stretched to the full width.
fn columns(count: usize) -> usize {
    (1..3).find(|n| n * n >= count).unwrap_or(3)
}

impl Keel {
    pub(super) fn group(&self, name: &str) -> Option<&ServerGroup> {
        self.config.groups.iter().find(|group| group.name == name)
    }

    fn group_mut(&mut self, name: &str) -> Option<&mut ServerGroup> {
        self.config
            .groups
            .iter_mut()
            .find(|group| group.name == name)
    }

    pub(super) fn new_group(&mut self, window: &mut Window, cx: &mut Context<Self>) -> String {
        let name = (1..)
            .map(|number| t!("group_name", n = number).to_string())
            .find(|name| self.group(name).is_none())
            .expect("some number is free");
        self.config.groups.push(ServerGroup {
            name: name.clone(),
            servers: Vec::new(),
        });
        self.config.servers_collapsed = false;
        self.open_tab(Tab::Group(name.clone()), window, cx);
        name
    }

    pub(super) fn delete_group(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.config.groups.retain(|group| group.name != name);
        let tab = Tab::Group(name.to_owned());
        if let Some(index) = self.tabs.iter().position(|open| *open == tab) {
            self.close_tab(index, window, cx);
        }
        self.save();
        cx.notify();
    }

    /// Does nothing for an empty name or one that another group has.
    pub(super) fn rename_group(&mut self, old: &str, new: &str, cx: &mut Context<Self>) {
        let new = new.trim();
        if new.is_empty() || self.group(new).is_some() {
            return;
        }
        let Some(group) = self.group_mut(old) else {
            return;
        };
        group.name = new.to_owned();
        for tab in &mut self.tabs {
            if matches!(tab, Tab::Group(name) if name == old) {
                *tab = Tab::Group(new.to_owned());
            }
        }
        self.save();
        cx.notify();
    }

    pub(super) fn add_to_group(&mut self, name: &str, path: PathBuf, cx: &mut Context<Self>) {
        if let Some(group) = self.group_mut(name)
            && !group.servers.contains(&path)
        {
            group.servers.push(path);
            self.save();
            cx.notify();
        }
    }

    fn remove_from_group(&mut self, name: &str, path: &Path, cx: &mut Context<Self>) {
        if let Some(group) = self.group_mut(name) {
            group.servers.retain(|server| server != path);
            self.save();
            cx.notify();
        }
    }

    pub(super) fn group_action(
        &mut self,
        name: &str,
        action: ServerAction,
        cx: &mut Context<Self>,
    ) {
        let servers = self.group(name).map(|group| group.servers.clone());
        for path in servers.unwrap_or_default() {
            self.server_action(&path, action, cx);
        }
    }

    /// The command center with the servers that are not in the group yet.
    fn pick_for_group(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(group) = self.group(&name) else {
            return;
        };
        let entries = self
            .config
            .servers
            .iter()
            .filter(|server| !group.servers.contains(&server.path))
            .map(|server| {
                let command = Cmd::AddToGroup(name.clone(), server.path.clone());
                Entry::new(server.name(), command)
            })
            .collect();
        let placeholder = t!("server_placeholder").into();
        self.show_palette(entries, placeholder, window, cx);
    }

    fn start_rename(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name.clone()));
        input.update(cx, |input, cx| input.focus(window, cx));
        let done = cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
            let enter = matches!(event, InputEvent::PressEnter { .. });
            if (enter || matches!(event, InputEvent::Blur))
                && let Some((old, ..)) = this.renaming.take()
            {
                let new = input.read(cx).value();
                this.rename_group(&old, &new, cx);
                cx.notify();
            }
        });
        self.renaming = Some((name, input, done));
        cx.notify();
    }

    pub(super) fn group_tab(&mut self, name: &str, cx: &mut Context<Self>) -> AnyElement {
        let Some(group) = self.group(name) else {
            return div().into_any_element();
        };
        let servers = group.servers.clone();
        let name = name.to_owned();
        let button = |id: &'static str, glyph: Lucide, label: String| {
            Button::new(id)
                .cursor_pointer()
                .small()
                .icon(icon(glyph))
                .label(label)
        };
        let title = match &self.renaming {
            Some((renamed, input, _)) if *renamed == name => div()
                .w(px(240.))
                .child(Input::new(input).small())
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.renaming = None;
                        cx.notify();
                    }
                }))
                .into_any_element(),
            _ => div().child(name.clone()).into_any_element(),
        };
        let header = panel(cx).child(
            h_flex()
                .gap_2()
                .child(title)
                .child(div().flex_1())
                .child({
                    let name = name.clone();
                    button("start-all", Lucide::Play, t!("start_all").into())
                        .primary()
                        .off_if(servers.is_empty())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.group_action(&name, ServerAction::Start, cx)
                        }))
                })
                .child({
                    let name = name.clone();
                    button("stop-all", Lucide::Square, t!("stop_all").into())
                        .off_if(servers.is_empty())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.group_action(&name, ServerAction::Stop, cx)
                        }))
                })
                .child({
                    let name = name.clone();
                    button("add-server", Lucide::Plus, t!("add_server").into()).on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.pick_for_group(name.clone(), window, cx)
                        }),
                    )
                })
                .child({
                    let name = name.clone();
                    button("rename", Lucide::Pencil, t!("rename").into()).on_click(cx.listener(
                        move |this, _, window, cx| this.start_rename(name.clone(), window, cx),
                    ))
                })
                .child({
                    let name = name.clone();
                    button("delete-group", Lucide::Trash, t!("delete_group").into()).on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.delete_group(&name, window, cx)
                        }),
                    )
                }),
        );

        // A maximized server takes the place of the grid.
        let maximized = self.maximized.clone().filter(|path| servers.contains(path));
        let shown = match &maximized {
            Some(path) => vec![path.clone()],
            None => servers,
        };
        let scrolls = shown.len() > 9;
        let mut tiles = Vec::new();
        for path in &shown {
            let tile = self.tile(&name, path, maximized.is_some(), cx);
            tiles.push(tile);
        }
        let body = if tiles.is_empty() {
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .text_color(cx.theme().muted_foreground)
                .child(t!("empty_group").to_string())
                .into_any_element()
        } else {
            let across = columns(tiles.len());
            let mut tiles = tiles.into_iter().peekable();
            let mut rows = Vec::new();
            while tiles.peek().is_some() {
                let row = h_flex()
                    .w_full()
                    .gap_2()
                    .items_stretch()
                    .map(|row| match scrolls {
                        true => row.h(px(TILE_HEIGHT)).flex_shrink_0(),
                        false => row.flex_1().min_h_0(),
                    })
                    .children(tiles.by_ref().take(across));
                rows.push(row);
            }
            v_flex()
                .id("grid")
                .size_full()
                .gap_2()
                .when(scrolls, |grid| grid.overflow_y_scroll())
                .children(rows)
                .into_any_element()
        };
        v_flex()
            .size_full()
            .gap_2()
            .child(header)
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    /// One console of the grid with a small header of its own.
    fn tile(
        &mut self,
        group: &str,
        path: &Path,
        maximized: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let server = self.server(path, cx);
        let state = self.server_state(path, cx);
        let name = self
            .config
            .servers
            .iter()
            .find(|server| server.path == path)
            .map_or_else(|| path.display().to_string(), |server| server.name());
        let id = |what: &str| SharedString::from(format!("{what} {}", path.display()));
        let button = |what: &str, glyph: Lucide, label: String| {
            Button::new(id(what))
                .cursor_pointer()
                .ghost()
                .xsmall()
                .icon(icon(glyph))
                .accessibility_label(label.clone())
                .tooltip(label)
        };
        let act = |action: ServerAction| {
            let path = path.to_owned();
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                this.server_action(&path, action, cx)
            })
        };
        let ports: Vec<_> = server
            .iter()
            .flat_map(|server| {
                let server = server.read(cx);
                server
                    .ports()
                    .iter()
                    .map(|&port| (port, server.url(port)))
                    .collect::<Vec<_>>()
            })
            .map(|(port, url)| {
                Button::new(id(&format!("port {port}")))
                    .cursor_pointer()
                    .link()
                    .xsmall()
                    .label(format!(":{port}"))
                    .on_click(move |_, _, cx| cx.open_url(&url))
            })
            .collect();
        let header = h_flex()
            .gap_1()
            .text_sm()
            .child(
                div()
                    .when_some(state.tone(), |dot, shade| dot.text_color(tone(shade, cx)))
                    .child("●"),
            )
            .child(name)
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(state.label()),
            )
            .children(ports)
            .child(div().flex_1())
            .child(if state.active() {
                button("stop", Lucide::Square, t!("stop").into()).on_click(act(ServerAction::Stop))
            } else {
                button("start", Lucide::Play, t!("start").into()).on_click(act(ServerAction::Start))
            })
            .child(
                button("restart", Lucide::RotateCw, t!("restart").into())
                    .off_if(!state.active())
                    .on_click(act(ServerAction::Restart)),
            )
            .child({
                let server = server.clone();
                button("copy", Lucide::Copy, t!("copy_output").into()).on_click(move |_, _, cx| {
                    if let Some(server) = &server {
                        let text = server.read(cx).text();
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                })
            })
            .child({
                let server = server.clone();
                button("clear", Lucide::Trash, t!("clear").into()).on_click(move |_, _, cx| {
                    if let Some(server) = &server {
                        server.update(cx, |server, cx| server.clear(cx));
                    }
                })
            })
            .child({
                let path = path.to_owned();
                let (glyph, label) = if maximized {
                    (Lucide::Minimize2, t!("restore_tile"))
                } else {
                    (Lucide::Maximize2, t!("maximize_tile"))
                };
                button("size", glyph, label.into()).on_click(cx.listener(move |this, _, _, cx| {
                    this.maximized = (!maximized).then(|| path.clone());
                    cx.notify();
                }))
            })
            .child({
                let (path, group) = (path.to_owned(), group.to_owned());
                button("leave", Lucide::X, t!("remove_from_group").into()).on_click(
                    cx.listener(move |this, _, _, cx| this.remove_from_group(&group, &path, cx)),
                )
            });
        let console = server.map(|server| {
            server.update(cx, |server, cx| server.set_bare(true, cx));
            server.into_any_element()
        });
        panel(cx)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap_1()
            .child(header)
            .child(div().flex_1().min_h_0().children(console))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui's `test` would shadow the standard one.
    use super::columns;

    #[test]
    fn lays_tiles_out_in_at_most_three_columns() {
        let across: Vec<usize> = [1, 2, 3, 4, 5, 9, 10, 20].map(columns).into();
        assert_eq!(across, [1, 2, 2, 2, 3, 3, 3, 3]);
    }
}
