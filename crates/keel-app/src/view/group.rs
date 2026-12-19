//! Server groups: a saved list of servers shown as one grid of consoles.

use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui_kit::base::actions::Confirm;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rust_i18n::t;

use super::Keel;
use super::modal::{action, frame};
use super::repo::moved;
use super::servers::ServerAction;
use super::shell::Tab;
use super::style::{Lucide, OffIf as _, RowHover as _, icon, panel, tone};
use crate::config::ServerGroup;

/// A tile of a grid that scrolls.
const TILE_HEIGHT: f32 = 280.;
const PICK_HEIGHT: f32 = 30.;

/// What a name field is for.
#[derive(Clone, PartialEq)]
pub(super) enum Renamed {
    Group(String),
    Server(PathBuf),
}

/// The choice of servers to add to a group, while its dialog is open.
pub(super) struct Picking {
    group: String,
    /// What was not in the group when the dialog opened.
    offered: Vec<PathBuf>,
    pub(super) checked: HashSet<PathBuf>,
    cursor: usize,
    scroll: UniformListScrollHandle,
    /// Of the list, so that the keys arrive there.
    focus: FocusHandle,
}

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

    pub(super) fn server_name(&self, path: &Path) -> String {
        self.config
            .servers
            .iter()
            .find(|server| server.path == path)
            .map_or_else(|| path.display().to_string(), |server| server.name())
    }

    /// An empty name, or the file's, goes back to the file's.
    pub(super) fn rename_server(&mut self, path: &Path, new: &str, cx: &mut Context<Self>) {
        let new = new.trim();
        let Some(server) = self.config.servers.iter_mut().find(|s| s.path == path) else {
            return;
        };
        server.label = (!new.is_empty() && new != server.file_name()).then(|| new.to_owned());
        self.sort_servers();
        self.save();
        cx.notify();
    }

    /// Opens the choice of servers that are not in the group yet.
    pub(super) fn pick_for_group(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(group) = self.group(&name) else {
            return;
        };
        let offered = self
            .config
            .servers
            .iter()
            .map(|server| server.path.clone())
            .filter(|path| !group.servers.contains(path))
            .collect();
        self.picking = Some(Picking {
            group: name,
            offered,
            checked: HashSet::new(),
            cursor: 0,
            scroll: UniformListScrollHandle::new(),
            // The first stop of the dialog, so it has the focus on opening.
            focus: cx.focus_handle().tab_stop(true),
        });
        cx.notify();
    }

    fn toggle_pick(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(picking) = &mut self.picking
            && !picking.checked.remove(path)
        {
            picking.checked.insert(path.to_owned());
        }
        // The dialog is drawn outside of this view.
        cx.refresh_windows();
    }

    /// Adds what is ticked, or else the one the keys are on.
    fn add_picked(&mut self, cx: &mut Context<Self>) {
        let Some(picking) = self.picking.take() else {
            return;
        };
        let group = picking.group.clone();
        let current = picking.offered.get(picking.cursor);
        // In the order they were listed.
        let chosen: Vec<PathBuf> = picking
            .offered
            .iter()
            .filter(|path| {
                picking.checked.contains(*path)
                    || picking.checked.is_empty() && current == Some(*path)
            })
            .cloned()
            .collect();
        for path in chosen {
            self.add_to_group(&group, path, cx);
        }
        cx.notify();
    }

    /// Arrows walk the list and space ticks. Enter and escape are the dialog's.
    fn picking_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(picking) = &mut self.picking else {
            return;
        };
        match key {
            "up" | "down" => {
                let delta = if key == "up" { -1 } else { 1 };
                if let Some(next) = moved(Some(picking.cursor), delta, picking.offered.len()) {
                    picking.cursor = next;
                    picking.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
                    cx.refresh_windows();
                }
            }
            "space" => {
                if let Some(path) = picking.offered.get(picking.cursor).cloned() {
                    self.toggle_pick(&path, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(super) fn picking_dialog(&self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let Some(picking) = &self.picking else {
            return dialog;
        };
        let count = picking.offered.len();
        let chosen = picking.checked.len();
        let list = if count == 0 {
            div()
                // In line with the rows and the header.
                .px_2()
                .text_color(cx.theme().muted_foreground)
                .child(t!("all_in_group").to_string())
                .into_any_element()
        } else {
            uniform_list(
                "picks",
                count,
                cx.processor(|this, range: Range<usize>, _, cx| {
                    range.filter_map(|index| this.pick_row(index, cx)).collect()
                }),
            )
            .track_scroll(&picking.scroll)
            .h(px(PICK_HEIGHT * count.min(12) as f32))
            .into_any_element()
        };
        let body = div()
            .track_focus(&picking.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.picking_key(&event.keystroke.key, cx)
            }))
            .on_action(cx.listener(|this, _: &Confirm, _, cx| this.add_picked(cx)))
            .child(list);
        let leave = |this: &mut Self, cx: &mut Context<Self>| {
            this.picking = None;
            cx.notify();
        };
        let actions = vec![
            action(
                Button::new("pick-cancel").label(t!("cancel").to_string()),
                false,
                move |this, _, cx| leave(this, cx),
                cx,
            ),
            action(
                Button::new("pick-add")
                    .primary()
                    .label(t!("add_chosen", n = chosen).to_string()),
                chosen == 0,
                |this: &mut Self, _, cx| this.add_picked(cx),
                cx,
            ),
        ];
        let title = t!("add_to_group", name = picking.group).to_string();
        frame(dialog, title, body, actions, leave, cx)
            .w(px(440.))
            .overlay_closable(true)
    }

    fn pick_row(&self, index: usize, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let picking = self.picking.as_ref()?;
        let path = picking.offered.get(index)?.clone();
        let selected = picking.cursor == index;
        let ticked = picking.checked.contains(&path);
        let name = self.server_name(&path);
        let clicked = path.clone();
        Some(
            h_flex()
                .id(("pick", index))
                .h(px(PICK_HEIGHT))
                .w_full()
                .gap_2()
                .px_2()
                .rounded_md()
                .cursor_pointer()
                .when(selected, |row| row.bg(cx.theme().accent))
                .row_hover(selected, cx)
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_pick(&clicked, cx)))
                .child(
                    Checkbox::new(("pick-check", index))
                        .tab_stop(false)
                        .cursor_pointer()
                        .checked(ticked)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            // Not also the row it is in.
                            cx.stop_propagation();
                            this.toggle_pick(&path, cx);
                        })),
                )
                .child(div().flex_1().min_w_0().truncate().child(name)),
        )
    }

    pub(super) fn start_rename(
        &mut self,
        target: Renamed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = match &target {
            Renamed::Group(name) => name.clone(),
            Renamed::Server(path) => self.server_name(path),
        };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(current));
        input.update(cx, |input, cx| input.focus(window, cx));
        let done = cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
            let enter = matches!(event, InputEvent::PressEnter { .. });
            if (enter || matches!(event, InputEvent::Blur))
                && let Some((target, ..)) = this.renaming.take()
            {
                let new = input.read(cx).value();
                match target {
                    Renamed::Group(old) => this.rename_group(&old, &new, cx),
                    Renamed::Server(path) => this.rename_server(&path, &new, cx),
                }
                cx.notify();
            }
        });
        self.renaming = Some((target, input, done));
        cx.notify();
    }

    /// `name`, or the field to change it while that is being done.
    pub(super) fn name_field(
        &self,
        target: &Renamed,
        name: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match &self.renaming {
            Some((renamed, input, _)) if renamed == target => div()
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
            _ => div().child(name).into_any_element(),
        }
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
        let title = self.name_field(&Renamed::Group(name.clone()), name.clone(), cx);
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
                        cx.listener(move |this, _, _, cx| this.pick_for_group(name.clone(), cx)),
                    )
                })
                .child({
                    let name = name.clone();
                    button("rename", Lucide::Pencil, t!("rename").into()).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.start_rename(Renamed::Group(name.clone()), window, cx)
                        },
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
        let name = self.server_name(path);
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
