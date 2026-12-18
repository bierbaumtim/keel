//! The frame of the window: sidebar, tabs, and what a tab shows.

use super::DRAFTS;
use crate::config::save_drafts;
use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::sidebar::{Sidebar, SidebarGroup, SidebarMenu, SidebarMenuItem};
use gpui_kit::component::tab::{Tab as TabItem, TabBar};
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use rust_i18n::t;

use super::Keel;
use super::command::shortcut;
use super::repo::{Changed, ListMode, RepoView, Request};
use super::style::{Tone, canvas, panel, recolor, tab_label, tone};
use crate::config::RepoEntry;
use crate::model::Row;

pub use crate::config::Tab;

/// Short git state shown behind a repository in the sidebar.
pub fn badge(row: &Row) -> Vec<(String, Tone)> {
    let Some(info) = row.info() else {
        return Vec::new();
    };
    let status = &info.status;
    let mut parts = Vec::new();
    if info.operation.is_some() || status.conflicted > 0 {
        parts.push(("⚠".to_owned(), Tone::Bad));
    }
    if let Some((ahead, behind)) = status.ahead_behind {
        if ahead > 0 {
            parts.push((format!("↑{ahead}"), Tone::Good));
        }
        if behind > 0 {
            parts.push((format!("↓{behind}"), Tone::Bad));
        }
    }
    let changes = status.changed + status.untracked + status.conflicted;
    if changes > 0 {
        parts.push((format!("●{changes}"), Tone::Warn));
    }
    parts
}

impl Keel {
    pub(super) fn apply_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.config.theme.as_str() {
            "light" => Theme::change(ThemeMode::Light, Some(window), cx),
            "dark" => Theme::change(ThemeMode::Dark, Some(window), cx),
            _ => Theme::sync_system_appearance(Some(window), cx),
        }
        recolor(cx);
    }

    /// Shows the tab for `tab`, opening it if there is none yet.
    pub(super) fn open_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.active = match self.tabs.iter().position(|open| *open == tab) {
            Some(index) => index,
            None => {
                self.tabs.push(tab);
                self.tabs.len() - 1
            }
        };
        self.activated(window, cx);
    }

    pub(super) fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        if let Tab::Repo(path) = &self.tabs[index]
            && let Some((view, _)) = self.repo_tabs.get(path)
            && view.read(cx).unsaved().is_some()
        {
            // Unsaved text would be gone with the tab.
            let view = view.clone();
            self.active = index;
            view.update(cx, |view, cx| view.block_close(cx));
            cx.notify();
            return;
        }
        let closed = self.tabs.remove(index);
        if let Tab::Repo(path) = closed {
            self.repo_tabs.remove(&path);
        }
        if self.active > index || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.activated(window, cx);
    }

    pub(super) fn activated(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        // Saved at once: quitting from the Dock asks nobody.
        self.save();
        self.refresh_repo_tab(cx);
        cx.notify();
    }

    /// Writes unsaved editor text next to the settings. Quitting from the Dock
    /// cannot be stopped, so this is what keeps the text.
    pub(super) fn keep_drafts(&mut self, cx: &App) {
        let Some(path) = &self.config_path else {
            return;
        };
        let mut drafts = self.drafts.clone();
        for (view, _) in self.repo_tabs.values() {
            drafts.extend(view.read(cx).drafts(cx));
        }
        if let Err(error) = save_drafts(&path.with_file_name(DRAFTS), &drafts) {
            self.notice = Some(error);
        }
    }

    /// Whether the window may close; shows the first tab that says no.
    pub(super) fn may_close(&mut self, cx: &mut Context<Self>) -> bool {
        let unsaved = self.tabs.iter().enumerate().find_map(|(index, tab)| {
            let Tab::Repo(path) = tab else { return None };
            let (view, _) = self.repo_tabs.get(path)?;
            view.read(cx).unsaved().map(|_| (index, view.clone()))
        });
        let Some((index, view)) = unsaved else {
            return true;
        };
        self.active = index;
        view.update(cx, |view, cx| view.block_close(cx));
        cx.notify();
        false
    }

    pub(super) fn refresh_repo_tab(&mut self, cx: &mut Context<Self>) {
        if let Some(Tab::Repo(path)) = self.tabs.get(self.active)
            && let Some((view, _)) = self.repo_tabs.get(path)
        {
            view.update(cx, |view, cx| view.refresh(cx));
        }
    }

    /// The page of a repository, created when it is first shown.
    fn repo_content(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.repo_tabs.contains_key(&path) {
            let Some(git) = self.git() else {
                return div()
                    .child(t!("loading_env").to_string())
                    .into_any_element();
            };
            // A tab's actions cannot be cancelled, so its questions never end.
            let git = git.with_asker(self.prompts.asker(Default::default()));
            let repo = path.clone();
            let view = cx.new(|cx| RepoView::new(git, repo, window, cx));
            let (kept, later) = std::mem::take(&mut self.drafts)
                .into_iter()
                .partition(|draft| draft.repo == path);
            self.drafts = later;
            view.update(cx, |view, _| view.restore(kept));
            let changed = path.clone();
            // The sidebar and the overview show what the tab just did.
            let subscription = cx.subscribe(&view, move |this, _, _: &Changed, cx| {
                this.refresh(vec![changed.clone()], cx);
            });
            let list_mode = cx.subscribe(&view, |this, _, mode: &ListMode, cx| {
                this.config.file_list = mode.0;
                this.save();
                cx.notify();
            });
            // The status bar shows what the tab is doing.
            let changes = cx.observe(&view, |_, _, cx| cx.notify());
            let requests = cx.subscribe_in(&view, window, |this, view, request, window, cx| {
                this.requested(view.clone(), request, window, cx);
            });
            self.repo_tabs.insert(
                path.clone(),
                (view, [subscription, list_mode, requests, changes]),
            );
        }
        let view = self.repo_tabs[&path].0.clone();
        let (mode, as_list) = (self.config.pull_mode(), self.config.file_list);
        view.update(cx, |view, _| {
            view.pull_mode = mode;
            view.as_list = as_list;
        });
        view.into_any_element()
    }

    fn requested(
        &mut self,
        view: Entity<RepoView>,
        request: &Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match request {
            Request::OpenWorktree { path, main } => {
                if !self.rows.iter().any(|row| &row.entry.path == path) {
                    let entry = RepoEntry {
                        path: path.clone(),
                        main: (path != main).then(|| main.clone()),
                        root: None,
                    };
                    self.add(vec![entry], cx);
                }
                self.open_tab(Tab::Repo(path.clone()), window, cx);
            }
            Request::OpenSubmodule(path) => {
                self.open_tab(Tab::Repo(path.clone()), window, cx);
            }
            Request::RemoveWorktree(path) => {
                let unsaved = self
                    .repo_tabs
                    .get(path)
                    .filter(|(view, _)| view.read(cx).unsaved().is_some())
                    .map(|(view, _)| view.clone());
                match unsaved {
                    Some(other) => {
                        self.open_tab(Tab::Repo(path.clone()), window, cx);
                        other.update(cx, |view, cx| view.block_close(cx));
                    }
                    None => view.update(cx, |view, cx| view.confirm_removal(path.clone(), cx)),
                }
            }
            Request::RemovedWorktree(path) => {
                self.close_repo_tab(path, window, cx);
                self.rows.retain(|row| &row.entry.path != path);
                self.save();
                self.arrange(cx);
            }
        }
    }

    /// Closes the tab of a repository that goes away, and stays on the tab
    /// shown now. A tab with unsaved text is left open.
    pub(super) fn close_repo_tab(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let unsaved = self
            .repo_tabs
            .get(path)
            .is_some_and(|(view, _)| view.read(cx).unsaved().is_some());
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| matches!(tab, Tab::Repo(open) if open == path))
        else {
            return;
        };
        if unsaved {
            return;
        }
        let shown = self.tabs.get(self.active).cloned();
        self.close_tab(index, window, cx);
        if let Some(shown) = shown.filter(|tab| !matches!(tab, Tab::Repo(open) if open == path)) {
            self.open_tab(shown, window, cx);
        }
    }

    fn tab_title(&self, tab: &Tab) -> String {
        match tab {
            Tab::Overview => t!("overview").into(),
            Tab::Settings => t!("settings").into(),
            Tab::Repo(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string()),
        }
    }

    pub(super) fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let shown = self.tabs.get(self.active);
        let entry = |label: String, icon: IconName, tab: Tab| {
            SidebarMenuItem::new(label)
                .icon(icon)
                .active(shown == Some(&tab))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_tab(tab.clone(), window, cx);
                }))
        };
        let pages = SidebarMenu::new()
            .child(entry(
                t!("overview").into(),
                IconName::LayoutDashboard,
                Tab::Overview,
            ))
            .child(entry(
                t!("settings").into(),
                IconName::Settings,
                Tab::Settings,
            ))
            .child(
                SidebarMenuItem::new(t!("command_center").to_string())
                    .icon(IconName::Search)
                    .suffix(|_, _| div().text_xs().child(shortcut("K")))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_palette(window, cx);
                    })),
            );
        let collapsed = self.config.repos_collapsed;
        let header = SidebarMenuItem::new(t!("repositories").to_string())
            .icon(if collapsed {
                IconName::ChevronRight
            } else {
                IconName::ChevronDown
            })
            .suffix({
                let count = self.rows.len();
                move |_, _| div().text_xs().child(count.to_string())
            })
            .on_click(cx.listener(|this, _, _, cx| this.toggle_repositories(cx)));

        // Same order as the unfiltered overview: worktrees below their repository.
        let order = crate::model::lines(&self.rows, "", crate::model::Column::Name, false, false);
        let repos = order.into_iter().filter_map(|line| {
            let crate::model::Line::Repo(index) = line else {
                return None;
            };
            let row = &self.rows[index];
            let path = row.entry.path.clone();
            let label = match row.entry.main {
                Some(_) => format!("↳ {}", row.entry.name()),
                None => row.entry.name(),
            };
            let status = badge(row);
            Some(
                entry(label, IconName::Folder, Tab::Repo(path)).suffix(move |_, cx| {
                    h_flex().gap_1().text_xs().children(
                        status
                            .iter()
                            .map(|(text, shade)| {
                                div().text_color(tone(*shade, cx)).child(text.clone())
                            })
                            .collect::<Vec<_>>(),
                    )
                }),
            )
        });

        Sidebar::new("navigation").border_1().rounded_xl().child(
            SidebarGroup::new("Keel").child(pages).child(
                SidebarMenu::new()
                    .child(header)
                    .children(repos.filter(|_| !collapsed)),
            ),
        )
    }

    pub(super) fn tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        TabBar::new("tabs")
            .segmented()
            .w_full()
            .min_w_0()
            .selected_index(self.active)
            .on_click(cx.listener(|this, index: &usize, window, cx| {
                if *index < this.tabs.len() {
                    this.active = *index;
                    this.activated(window, cx);
                }
            }))
            .children(self.tabs.iter().enumerate().map(|(index, tab)| {
                let title = self.tab_title(tab);
                TabItem::new().aria_label(title.clone()).child(tab_label(
                    ("tab-label", index),
                    title,
                    index == self.active,
                    Some(
                        Button::new(("close", index))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_tab(index, window, cx);
                            }))
                            .into_any_element(),
                    ),
                    cx,
                ))
            }))
    }

    /// Along the bottom: where the shown repository stands, what is going on,
    /// and which git does it. A long message opens above it.
    fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let line = match self.tabs.get(self.active) {
            Some(Tab::Repo(path)) => self
                .repo_tabs
                .get(path)
                .map(|(view, _)| view.read(cx).status_line()),
            _ => None,
        };
        let muted = cx.theme().muted_foreground;
        let running = match &self.running {
            Some(running) => Some(format!(
                "{} {}/{}",
                t!("running"),
                running.done,
                running.total
            )),
            None => line
                .as_ref()
                .is_some_and(|line| line.busy)
                .then(|| t!("running").to_string()),
        };
        // The window's own trouble first, then what the tab last reported.
        let message = self
            .notice
            .iter()
            .map(String::as_str)
            .chain(line.as_ref().map(|line| line.output.trim()))
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let first = message.lines().next().unwrap_or_default().to_owned();
        let more = message.lines().count().saturating_sub(1);
        let open = self.message_open && !message.is_empty();
        let count = |n: u32, arrow: &str, shade: Tone| {
            let color = if n > 0 { tone(shade, cx) } else { muted };
            div().text_color(color).child(format!("{arrow}{n}"))
        };
        let bar = h_flex()
            .gap_3()
            .children(line.as_ref().map(|line| {
                h_flex()
                    .gap_1()
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .child(line.branch.clone()),
                    )
                    .children(line.ahead_behind.map(|(ahead, behind)| {
                        h_flex()
                            .gap_1()
                            .child(count(ahead, "↑", Tone::Good))
                            .child(count(behind, "↓", Tone::Bad))
                    }))
            }))
            .children(running)
            .child(
                div()
                    .id("status-message")
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .cursor_pointer()
                    .child(match more {
                        0 => first,
                        more => format!("{} {first}  (+{more})", if open { "▾" } else { "▸" }),
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.message_open = !this.message_open;
                        cx.notify();
                    })),
            )
            .child(div().text_color(muted).child(self.footer().join(" · ")));
        v_flex()
            .gap_2()
            .text_sm()
            .children(open.then(|| {
                panel(cx).child(
                    div()
                        .id("status-full")
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .child(message),
                )
            }))
            .child(panel(cx).py_1().child(bar))
    }

    pub(super) fn settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let choice = |id: &'static str, label: String, chosen: bool| {
            let button = Button::new(id).label(label);
            if chosen { button.primary() } else { button }
        };
        let theme = |id: &'static str, value: &'static str, label: String| {
            choice(id, label, self.config.theme == value).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.config.theme = value.into();
                    this.apply_theme(window, cx);
                    this.save();
                    cx.notify();
                },
            ))
        };
        let language = |id: &'static str, value: &'static str, label: &str| {
            choice(id, label.into(), &*rust_i18n::locale() == value).on_click(cx.listener(
                move |this, _, _, cx| {
                    rust_i18n::set_locale(value);
                    this.config.language = Some(value.into());
                    this.save();
                    cx.notify();
                },
            ))
        };
        v_flex()
            .gap_2()
            .child(
                panel(cx).gap_2().child(t!("appearance").to_string()).child(
                    h_flex()
                        .gap_2()
                        .child(theme("theme-system", "system", t!("theme_system").into()))
                        .child(theme("theme-light", "light", t!("theme_light").into()))
                        .child(theme("theme-dark", "dark", t!("theme_dark").into())),
                ),
            )
            .child(
                panel(cx)
                    .gap_2()
                    .child(t!("language_label").to_string())
                    .child(
                        h_flex()
                            .gap_2()
                            .child(language("language-de", "de", "Deutsch"))
                            .child(language("language-en", "en", "English")),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Keel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dialog = self.passphrase_dialog(window, cx);
        let content = match self.tabs.get(self.active) {
            None => div()
                .text_color(cx.theme().muted_foreground)
                .child(t!("no_tab").to_string())
                .into_any_element(),
            Some(Tab::Overview) => self.overview(cx),
            Some(Tab::Settings) => self.settings(cx),
            Some(Tab::Repo(path)) => {
                let path = path.clone();
                self.repo_content(path, window, cx)
            }
        };
        h_flex()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .relative()
            .size_full()
            .items_start()
            .p_2()
            .gap_2()
            // The containers float on this.
            .bg(canvas(cx))
            .text_color(cx.theme().foreground)
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                if this.pending.is_none() {
                    this.open_tab(Tab::Overview, window, cx);
                    this.add_folders(paths.paths().to_vec(), cx);
                }
            }))
            .child(self.sidebar(cx))
            .child(
                v_flex()
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(self.tab_bar(cx))
                    .child(v_flex().flex_1().min_h_0().child(content))
                    .child(self.status_bar(cx)),
            )
            .children(self.palette(cx))
            .children(self.clone_dialog(cx))
            .children(dialog)
    }
}
