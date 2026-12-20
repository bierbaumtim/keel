//! The overview page: a switch between the repositories and the servers, and
//! the table of the servers with what can be done to several of them.

use super::style::nothing;
use crate::view::style::clickable;
use gpui_kit::component::Size;
use gpui_kit::component::separator::Separator;
use gpui_kit::component::toolbar::Toolbar;
use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::tab::{Tab as TabItem, TabBar};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rust_i18n::t;

use super::command::Cmd;
use super::repo::moved;
use super::server::State;
use super::servers::ServerAction;
use super::shell::Tab;
use super::style::{Lucide, OffIf as _, RowHover as _, Tone, icon, panel, tone};
use super::{Found, Keel};

const ROW_HEIGHT: f32 = 30.;
const STATE_WIDTH: f32 = 170.;
const PORTS_WIDTH: f32 = 180.;
const UPTIME_WIDTH: f32 = 90.;
const ISSUES_WIDTH: f32 = 100.;
const REPO_WIDTH: f32 = 260.;

/// `m:ss`, and hours in front once there are any.
fn uptime(time: Duration) -> String {
    let seconds = time.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match hours {
        0 => format!("{minutes}:{seconds:02}"),
        _ => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

impl Keel {
    /// Remembered, so that the page comes back as it was left.
    pub(super) fn show_side(&mut self, servers: bool, cx: &mut Context<Self>) {
        if self.config.overview_servers != servers {
            self.config.overview_servers = servers;
            self.save();
            cx.notify();
        }
    }

    pub(super) fn overview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let changed = self
            .rows
            .iter()
            .filter_map(|row| row.info())
            .filter(|info| {
                let status = &info.status;
                status.changed + status.untracked + status.conflicted > 0
            })
            .count();
        let running = self.count_servers(cx, |state| {
            matches!(state, State::Starting | State::Running)
        });
        let side = self.config.overview_servers;
        let switch = TabBar::new("overview-side")
            .segmented()
            .selected_index(usize::from(side))
            .on_click(cx.listener(|this, index: &usize, _, cx| this.show_side(*index == 1, cx)))
            .child(
                TabItem::new()
                    .cursor_pointer()
                    .label(t!("side_git", n = changed).to_string()),
            )
            .child(
                TabItem::new()
                    .cursor_pointer()
                    .label(t!("side_servers", n = running).to_string()),
            );
        let body = if side {
            self.server_overview(cx)
        } else {
            self.git_overview(cx)
        };
        v_flex()
            .size_full()
            .gap_2()
            .child(h_flex().child(switch))
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    fn count_servers(&self, cx: &App, wanted: fn(State) -> bool) -> usize {
        self.config
            .servers
            .iter()
            .filter(|server| wanted(self.server_state(&server.path, cx)))
            .count()
    }

    /// The checked servers, or all if none is checked.
    pub(super) fn server_targets(&self) -> Vec<PathBuf> {
        let all = self.config.servers.iter().map(|server| server.path.clone());
        let checked: Vec<PathBuf> = all
            .clone()
            .filter(|path| self.checked_servers.contains(path))
            .collect();
        if checked.is_empty() {
            return all.collect();
        }
        checked
    }

    pub(super) fn act_on_servers(&mut self, action: ServerAction, cx: &mut Context<Self>) {
        for path in self.server_targets() {
            self.server_action(&path, action, cx);
        }
    }

    pub(super) fn group_servers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let servers = self.server_targets();
        if servers.is_empty() {
            return;
        }
        let name = self.new_group(window, cx);
        for path in servers {
            self.add_to_group(&name, path, cx);
        }
    }

    pub(super) fn remove_checked_servers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for path in std::mem::take(&mut self.checked_servers) {
            self.remove_server(&path, window, cx);
        }
        self.focused_server = None;
        cx.notify();
    }

    /// Arrows walk the servers, enter opens one, space ticks it.
    pub(super) fn server_overview_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths: Vec<PathBuf> = self
            .config
            .servers
            .iter()
            .map(|server| server.path.clone())
            .collect();
        let current = self
            .focused_server
            .as_ref()
            .and_then(|path| paths.iter().position(|other| other == path));
        match (key, current) {
            ("up" | "down", _) => {
                let delta = if key == "up" { -1 } else { 1 };
                let Some(next) = moved(current, delta, paths.len()) else {
                    return;
                };
                self.focused_server = Some(paths[next].clone());
                self.server_scroll
                    .scroll_to_item(next, ScrollStrategy::Nearest);
            }
            ("enter", Some(at)) => self.open_tab(Tab::Server(paths[at].clone()), window, cx),
            ("space", Some(at)) => {
                if !self.checked_servers.remove(&paths[at]) {
                    self.checked_servers.insert(paths[at].clone());
                }
            }
            _ => return,
        }
        cx.notify();
        cx.stop_propagation();
    }

    fn server_overview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let scanned = matches!(
            self.pending.as_ref().and_then(|all| all.first()),
            Some(first) if matches!(first.found, Found::Server(_))
        );
        let button = |id: &'static str, glyph: Lucide, label: String| {
            Button::new(id).icon(icon(glyph)).label(label)
        };
        let busy = self.scanning || self.pending.is_some();
        let none = self.config.servers.is_empty();
        let checked = self.checked_servers.len();
        let scope = if checked > 0 {
            t!("scope_checked", n = checked)
        } else {
            t!("scope_shown", n = self.config.servers.len())
        };
        let toolbar = Toolbar::new("server-actions")
            .with_size(Size::Medium)
            .p_0()
            .min_h_8()
            .flex_wrap()
            .child(
                button(
                    "add-projects",
                    Lucide::FolderPlus,
                    t!("add_projects").into(),
                )
                .primary()
                .off_if(busy)
                .on_click(
                    cx.listener(|this, _, window, cx| this.execute(Cmd::AddProjects, window, cx)),
                ),
            )
            .child(
                Button::new("rescan-projects")
                    .icon(icon(Lucide::FolderSync))
                    .tooltip(t!("rescan").to_string())
                    .accessibility_label(t!("rescan").to_string())
                    .ghost()
                    .off_if(busy || self.config.server_roots.is_empty())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.execute(Cmd::RescanProjects, window, cx)
                    })),
            )
            .content(Separator::vertical().h_4())
            .content(
                div()
                    .min_w(px(130.))
                    .text_color(cx.theme().muted_foreground)
                    .child(scope.to_string()),
            )
            .child(
                button("bulk-start", Lucide::Play, t!("start").into())
                    .off_if(none)
                    .on_click(
                        cx.listener(|this, _, _, cx| this.act_on_servers(ServerAction::Start, cx)),
                    ),
            )
            .child(
                button("bulk-stop", Lucide::Square, t!("stop").into())
                    .off_if(none)
                    .on_click(
                        cx.listener(|this, _, _, cx| this.act_on_servers(ServerAction::Stop, cx)),
                    ),
            )
            .child(
                button("bulk-restart", Lucide::RotateCw, t!("restart").into())
                    .off_if(none)
                    .on_click(
                        cx.listener(|this, _, _, cx| {
                            this.act_on_servers(ServerAction::Restart, cx)
                        }),
                    ),
            )
            .child(
                button(
                    "bulk-group",
                    Lucide::LayoutDashboard,
                    t!("open_as_group").into(),
                )
                .off_if(none)
                .on_click(cx.listener(|this, _, window, cx| this.group_servers(window, cx))),
            )
            .children((checked > 0).then(|| {
                button("bulk-remove", Lucide::Trash, t!("remove").into())
                    .cursor_pointer()
                    .on_click(
                        cx.listener(|this, _, window, cx| this.remove_checked_servers(window, cx)),
                    )
            }));

        let figure = |label: String, count: usize, shade: Tone| {
            v_flex()
                .min_w(px(100.))
                .child(
                    div()
                        .text_xl()
                        .when(count > 0, |figure| figure.text_color(tone(shade, cx)))
                        .child(count.to_string()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(label),
                )
        };
        let figures = h_flex()
            .gap_4()
            .child(figure(
                t!("figure_running").into(),
                self.count_servers(cx, |s| matches!(s, State::Starting | State::Running)),
                Tone::Good,
            ))
            .child(figure(
                t!("figure_building").into(),
                self.count_servers(cx, |s| matches!(s, State::Waiting | State::Building)),
                Tone::Warn,
            ))
            .child(figure(
                t!("figure_failed").into(),
                self.count_servers(cx, |s| matches!(s, State::Failed(_))),
                Tone::Bad,
            ));

        let body = if scanned {
            self.selection(cx).into_any_element()
        } else if none {
            nothing(Lucide::Server, t!("no_servers")).into_any_element()
        } else {
            let column = |width: f32, label: String| div().w(px(width)).child(label);
            v_flex()
                .flex_1()
                .min_h_0()
                .child(
                    h_flex()
                        .gap_2()
                        .px_2()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        // Where the checkboxes are.
                        .child(div().w(px(24.)))
                        .child(div().flex_1().child(t!("column_project").to_string()))
                        .child(column(STATE_WIDTH, t!("column_state").into()))
                        .child(column(PORTS_WIDTH, t!("column_ports").into()))
                        .child(column(UPTIME_WIDTH, t!("column_uptime").into()))
                        .child(column(ISSUES_WIDTH, t!("column_issues").into()))
                        .child(column(REPO_WIDTH, t!("column_repo").into())),
                )
                .child(
                    uniform_list(
                        "server-rows",
                        self.config.servers.len(),
                        cx.processor(|this, range: Range<usize>, _, cx| {
                            range
                                .filter_map(|index| this.server_row(index, cx))
                                .collect()
                        }),
                    )
                    .track_scroll(&self.server_scroll)
                    .flex_1(),
                )
                .into_any_element()
        };
        v_flex()
            .size_full()
            .gap_2()
            .child(panel(cx).child(toolbar))
            .child(panel(cx).child(figures))
            .child(panel(cx).flex_1().min_h_0().child(body))
            .into_any_element()
    }

    fn server_row(&self, index: usize, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let entry = self.config.servers.get(index)?;
        let path = entry.path.clone();
        let state = self.server_state(&path, cx);
        let repo = self.repo_link(&path, cx);
        let server = self.servers.get(&path).map(|(server, _)| server.read(cx));
        let ports: Vec<(u16, String)> = server
            .iter()
            .flat_map(|server| server.ports().iter().map(|&port| (port, server.url(port))))
            .collect();
        let time = server.and_then(|server| server.uptime()).map(uptime);
        let (errors, warnings) = server.map_or((0, 0), |server| server.issues());
        let selected = self.focused_server.as_ref() == Some(&path);
        let count = |n: usize, shade: Tone| {
            div()
                .w(px(36.))
                .text_color(if n > 0 {
                    tone(shade, cx)
                } else {
                    cx.theme().muted_foreground
                })
                .child(n.to_string())
        };
        let (checked, opened) = (path.clone(), path.clone());
        Some(
            h_flex()
                .id(("server-row", index))
                .h(px(ROW_HEIGHT))
                .w_full()
                .gap_2()
                .px_2()
                .rounded_md()
                .cursor_pointer()
                .when(selected, |row| row.bg(cx.theme().accent))
                .row_hover(selected, cx)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focused_server = Some(opened.clone());
                    this.open_tab(Tab::Server(opened.clone()), window, cx);
                }))
                .child(
                    div().w(px(24.)).child(
                        Checkbox::new(("server-check", index))
                            .cursor_pointer()
                            .checked(self.checked_servers.contains(&path))
                            .on_click(cx.listener(move |this, ticked, _, cx| {
                                cx.stop_propagation();
                                if *ticked {
                                    this.checked_servers.insert(checked.clone());
                                } else {
                                    this.checked_servers.remove(&checked);
                                }
                                cx.notify();
                            })),
                    ),
                )
                .child(div().flex_1().min_w_0().truncate().child(entry.name()))
                .child(
                    div()
                        .w(px(STATE_WIDTH))
                        .truncate()
                        .when_some(state.tone(), |label, shade| {
                            label.text_color(tone(shade, cx))
                        })
                        .child(state.label()),
                )
                .child(
                    h_flex()
                        .w(px(PORTS_WIDTH))
                        .gap_1()
                        .children(ports.into_iter().map(|(port, url)| {
                            clickable(("row-port", index * 65536 + usize::from(port)))
                                .link()
                                .xsmall()
                                .label(format!(":{port}"))
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    cx.open_url(&url);
                                })
                        })),
                )
                .child(div().w(px(UPTIME_WIDTH)).children(time))
                .child(
                    h_flex()
                        .w(px(ISSUES_WIDTH))
                        .child(count(errors, Tone::Bad))
                        .child(count(warnings, Tone::Warn)),
                )
                .child(div().w(px(REPO_WIDTH)).overflow_hidden().children(repo)),
        )
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui's `test` would shadow the standard one.
    use super::uptime;
    use std::time::Duration;

    #[test]
    fn writes_uptime_with_hours_only_when_there_are_any() {
        assert_eq!(uptime(Duration::from_secs(5)), "0:05");
        assert_eq!(uptime(Duration::from_secs(754)), "12:34");
        assert_eq!(uptime(Duration::from_secs(3723)), "1:02:03");
    }
}
