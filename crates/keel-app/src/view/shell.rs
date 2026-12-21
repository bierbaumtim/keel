//! The frame of the window: sidebar, tabs, and what a tab shows.

use super::DRAFTS;
use super::style::nothing;
use crate::config::save_drafts;
use crate::view::style::clickable;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use gpui_kit::component::TitleBar;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::sidebar::{Sidebar, SidebarGroup, SidebarMenu, SidebarMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tab::{Tab as TabItem, TabBar};
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::*;
use rust_i18n::t;

use super::Keel;
use super::command::{Cmd, shortcut};
use super::group::Renamed;
use super::modal::Modal;
use super::repo::{Changed, Finished, ListMode, RepoView, Request};
use super::servers::ServerAction;
use super::style::{
    Lucide, Panes, Tone, canvas, icon, loading, panel, recolor, split, tab_label, tone, waiting,
};
use crate::config::RepoEntry;
use crate::model::Row;

pub use crate::config::Tab;

/// Until it is dragged elsewhere.
const SIDEBAR_WIDTH: f32 = 240.;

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
        // Loading a theme keeps a font set before, so the first one is kept to
        // go back to.
        let theme = cx.theme();
        let (family, size) = self
            .code_font
            .get_or_insert_with(|| (theme.mono_font_family.clone(), theme.mono_font_size))
            .clone();
        let family = self.config.code_font.clone().map_or(family, Into::into);
        let size = self
            .config
            .code_size
            .map_or(size, |size| px(size.clamp(8., 32.)));
        Theme::update(cx, |theme| {
            theme.mono_font_family = family;
            theme.mono_font_size = size;
        });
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

    pub(super) fn activated(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tabs.get(self.active) {
            Some(Tab::Search) => self.across.query.focus_handle(cx).focus(window, cx),
            // Read again when it is shown next: things were committed since.
            Some(Tab::Activity) => self.across.commits = None,
            _ => {}
        }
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
            if self.running_servers(cx) + self.busy_plugins() == 0 {
                return true;
            }
            self.quit_asked = true;
            cx.notify();
            return false;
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
                return waiting(t!("loading_env"), cx).into_any_element();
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
            let name = RepoEntry {
                path: path.clone(),
                main: None,
                root: None,
            }
            .name();
            let finished = cx.subscribe(&view, move |this, _, done: &Finished, cx| {
                let toast = if done.ok {
                    Notification::success(done.text.clone())
                } else {
                    Notification::error(done.text.clone())
                };
                this.toasts.push(toast.title(name.clone()));
                cx.notify();
            });
            let requests = cx.subscribe_in(&view, window, |this, view, request, window, cx| {
                this.requested(view.clone(), request, window, cx);
            });
            self.repo_tabs.insert(
                path.clone(),
                (view, [subscription, list_mode, requests, changes, finished]),
            );
        }
        let view = self.repo_tabs[&path].0.clone();
        if let Some((_, what)) = self.reveal.take_if(|(repo, _)| *repo == path) {
            view.update(cx, |view, cx| view.reveal(what, cx));
        }
        let (mode, as_list) = (self.config.pull_mode(), self.config.file_list);
        let wrap = self.config.wrap_files;
        let (signoff, prune) = (self.config.signoff, self.config.prune);
        view.update(cx, |view, _| {
            view.pull_mode = mode;
            view.prune = prune;
            view.signoff_default = signoff.unwrap_or(false);
            view.set_wrap(wrap.unwrap_or(false));
            view.redact.clone_from(&self.config.redact_patterns);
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

    /// The name of the server's tab, to change, and its repository.
    fn server_heading(&self, path: &Path, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let target = Renamed::Server(path.to_owned());
        let name = self.name_field(&target, self.server_name(path), cx);
        h_flex()
            .gap_2()
            .child(name)
            .child(
                clickable("rename-server")
                    .ghost()
                    .xsmall()
                    .icon(icon(Lucide::Pencil))
                    .accessibility_label(t!("rename").to_string())
                    .tooltip(t!("rename").to_string())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.start_rename(target.clone(), window, cx)
                    })),
            )
            .children(self.repo_link(path, cx))
    }

    fn tab_title(&self, tab: &Tab) -> String {
        match tab {
            Tab::Overview => t!("overview").into(),
            Tab::Settings => t!("settings").into(),
            Tab::Search => t!("search_all_title").into(),
            Tab::Activity => t!("activity").into(),
            Tab::Group(name) => name.clone(),
            Tab::Plugin { plugin, page } => self.plugin_title(plugin, page),
            Tab::Server(path) => self.server_name(path),
            Tab::Repo(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string()),
        }
    }

    /// A page of a plugin with what it asks for: a dot, a short text, a button.
    fn plugin_sidebar_item(
        &self,
        item: keel_plugin_protocol::Item,
        tab: Tab,
        plugin: String,
        shown: Option<&Tab>,
        cx: &mut Context<Self>,
    ) -> SidebarMenuItem {
        let shade = self.plugin_tone(&plugin, &item.id);
        let view = cx.entity().downgrade();
        let open = tab.clone();
        let id = SharedString::from(format!("{plugin} {}", item.id));
        SidebarMenuItem::new(item.title.clone())
            .cursor_pointer()
            .active(shown == Some(&tab))
            .id(id.clone())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_tab(open.clone(), window, cx);
            }))
            .suffix(move |_, cx| {
                let button = item.action.clone().map(|action| {
                    let glyph = match action.icon.as_str() {
                        "square" => Lucide::Square,
                        "rotate-cw" => Lucide::RotateCw,
                        _ => Lucide::Play,
                    };
                    let (view, plugin) = (view.clone(), plugin.clone());
                    clickable(SharedString::from(format!("act {id}")))
                        .ghost()
                        .xsmall()
                        .icon(icon(glyph))
                        .accessibility_label(action.label.clone())
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            let command = action.command.clone();
                            let _ = view.update(cx, |this, cx| this.plugin_command(&plugin, command, cx));
                        })
                });
                h_flex()
                    .gap_1()
                    .text_xs()
                    .children(item.detail.clone())
                    .children(shade.map(|shade| div().text_color(tone(shade, cx)).child("●")))
                    .children(button)
            })
    }

    pub(super) fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let shown = self.tabs.get(self.active);
        let (plain_pages, sections) = self.plugin_sidebar();
        let plugin_items: Vec<SidebarMenuItem> = sections
            .into_iter()
            .flat_map(|(name, pages)| {
                let header = SidebarMenuItem::new(name).icon(IconName::SquareTerminal);
                let items: Vec<_> = pages
                    .into_iter()
                    .map(|(item, tab, plugin)| self.plugin_sidebar_item(item, tab, plugin, shown, cx))
                    .collect();
                std::iter::once(header).chain(items)
            })
            .collect();
        let entry = |label: String, icon: IconName, tab: Tab| {
            SidebarMenuItem::new(label)
                .cursor_pointer()
                .icon(icon)
                .active(shown == Some(&tab))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_tab(tab.clone(), window, cx);
                }))
        };
        let menu = SidebarMenu::new()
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
            .child(entry(
                t!("search_all_title").into(),
                IconName::Search,
                Tab::Search,
            ))
            .child(entry(
                t!("activity").into(),
                IconName::Calendar,
                Tab::Activity,
            ))
            .child(
                SidebarMenuItem::new(t!("command_center").to_string())
                    .cursor_pointer()
                    .icon(IconName::Search)
                    .suffix(|_, _| div().text_xs().child(shortcut("K")))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_palette(window, cx);
                    })),
            );
        let menu = menu.children(
            plain_pages
                .into_iter()
                .map(|(title, tab)| entry(title, IconName::LayoutDashboard, tab)),
        );
        let collapsed = self.config.repos_collapsed;
        let header = SidebarMenuItem::new(t!("repositories").to_string())
            .cursor_pointer()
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

        let collapsed_servers = self.config.servers_collapsed;
        let view = cx.entity().downgrade();
        let servers_header = SidebarMenuItem::new(t!("servers").to_string())
            .cursor_pointer()
            .icon(if collapsed_servers {
                IconName::ChevronRight
            } else {
                IconName::ChevronDown
            })
            .suffix({
                let count = self.config.servers.len();
                move |_, _| div().text_xs().child(count.to_string())
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.config.servers_collapsed = !this.config.servers_collapsed;
                this.save();
                cx.notify();
            }));
        let add_projects = SidebarMenuItem::new(t!("add_projects").to_string())
            .cursor_pointer()
            .icon(IconName::Plus)
            .on_click(cx.listener(|this, _, window, cx| {
                this.execute(Cmd::AddProjects, window, cx);
            }));
        let servers: Vec<_> = self
            .config
            .servers
            .iter()
            .map(|server| {
                let (path, view) = (server.path.clone(), view.clone());
                let state = self.server_state(&path, cx);
                let port = self
                    .servers
                    .get(&path)
                    .and_then(|(server, _)| server.read(cx).ports().first().copied());
                let tab = Tab::Server(path.clone());
                SidebarMenuItem::new(server.name())
                    .cursor_pointer()
                    .active(shown == Some(&tab))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_tab(tab.clone(), window, cx);
                    }))
                    .suffix({
                        let (path, view) = (path.clone(), view.clone());
                        move |_, cx| {
                            let (action, glyph, label) = if state.active() {
                                (ServerAction::Stop, Lucide::Square, t!("stop"))
                            } else {
                                (ServerAction::Start, Lucide::Play, t!("start"))
                            };
                            let (path, view) = (path.clone(), view.clone());
                            h_flex()
                                .gap_1()
                                .text_xs()
                                .children(port.map(|port| format!(":{port}")))
                                .children(
                                    state
                                        .tone()
                                        .map(|shade| div().text_color(tone(shade, cx)).child("●")),
                                )
                                .child(
                                    clickable(SharedString::from(format!(
                                        "run {}",
                                        path.display()
                                    )))
                                    .ghost()
                                    .xsmall()
                                    .icon(icon(glyph))
                                    .accessibility_label(label.to_string())
                                    .on_click(
                                        move |_, _, cx| {
                                            cx.stop_propagation();
                                            let _ = view.update(cx, |this, cx| {
                                                this.server_action(&path, action, cx)
                                            });
                                        },
                                    ),
                                )
                        }
                    })
                    // Two projects may have the same name.
                    .id(SharedString::from(path.display().to_string()))
                    .icon(IconName::SquareTerminal)
                    .context_menu(move |menu, _, _| {
                        let (path, view) = (path.clone(), view.clone());
                        let rename = {
                            let (path, view) = (path.clone(), view.clone());
                            PopupMenuItem::new(t!("rename").to_string()).on_click(
                                move |_, window, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.open_tab(Tab::Server(path.clone()), window, cx);
                                        // After the menu has given the focus back,
                                        // or the field would lose it at once.
                                        let target = Renamed::Server(path.clone());
                                        cx.defer_in(window, move |this, window, cx| {
                                            this.start_rename(target, window, cx)
                                        });
                                    });
                                },
                            )
                        };
                        menu.item(rename).item(
                            PopupMenuItem::new(t!("remove").to_string()).on_click(
                                move |_, window, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.remove_server(&path, window, cx)
                                    });
                                },
                            ),
                        )
                    })
            })
            .collect();
        let new_group = SidebarMenuItem::new(t!("new_group").to_string())
            .cursor_pointer()
            .icon(IconName::Plus)
            .on_click(cx.listener(|this, _, window, cx| {
                this.new_group(window, cx);
            }));
        let groups: Vec<_> = self
            .config
            .groups
            .iter()
            .map(|group| {
                let tab = Tab::Group(group.name.clone());
                let (name, view) = (group.name.clone(), view.clone());
                let total = group.servers.len();
                let running = group
                    .servers
                    .iter()
                    .filter(|path| self.server_state(path, cx).active())
                    .count();
                SidebarMenuItem::new(group.name.clone())
                    .id(SharedString::from(format!("group {}", group.name)))
                    .cursor_pointer()
                    .icon(IconName::LayoutDashboard)
                    .active(shown == Some(&tab))
                    .suffix(move |_, _| div().text_xs().child(format!("{running}/{total}")))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_tab(tab.clone(), window, cx);
                    }))
                    .context_menu(move |menu, _, _| {
                        let (name, view) = (name.clone(), view.clone());
                        menu.item(PopupMenuItem::new(t!("delete_group").to_string()).on_click(
                            move |_, window, cx| {
                                let _ = view
                                    .update(cx, |this, cx| this.delete_group(&name, window, cx));
                            },
                        ))
                    })
            })
            .collect();
        let server_items = std::iter::once(add_projects)
            .chain(servers)
            .chain([new_group])
            .chain(groups);

        Sidebar::new("navigation")
            .w_full()
            .border_1()
            .rounded_xl()
            .child(
                SidebarGroup::new("Keel").child(
                    // One menu: the group puts no space between two of them.
                    menu.child(header)
                        .children(repos.filter(|_| !collapsed))
                        .child(servers_header)
                        .children(server_items.filter(|_| !collapsed_servers))
                        .children(plugin_items),
                ),
            )
    }

    /// In place of the system's: the window is moved by what has no button.
    fn title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let hidden = self.config.sidebar_hidden;
        let toggle = clickable("collapse")
            .ghost()
            .small()
            .icon(if hidden {
                IconName::PanelLeftOpen
            } else {
                IconName::PanelLeftClose
            })
            .accessibility_label(t!("toggle_sidebar").to_string())
            .on_click(cx.listener(|this, _, _, cx| {
                // Or a second click would zoom the window.
                cx.stop_propagation();
                this.config.sidebar_hidden = !this.config.sidebar_hidden;
                this.peek.update(cx, |peek, cx| peek.close(cx));
                this.save();
                cx.notify();
            }));
        let button = |id: &'static str, icon: IconName, label: String| {
            clickable(id)
                .ghost()
                .small()
                .icon(icon)
                .accessibility_label(label.clone())
                .tooltip(label)
        };
        // Windows has no menu bar that says which program this is.
        let brand = cfg!(target_os = "windows").then(|| {
            static ICON: LazyLock<Arc<Image>> = LazyLock::new(|| {
                let svg = include_bytes!("../../../../assets/icon.svg");
                Arc::new(Image::from_bytes(ImageFormat::Svg, svg.to_vec()))
            });
            h_flex().gap_1().child(img(ICON.clone()).size_5()).child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Keel"),
            )
        });
        TitleBar::new().bg(canvas(cx)).border_b_0().child(
            h_flex()
                .flex_1()
                .justify_between()
                .pr_2()
                .child(
                    h_flex()
                        .gap_2()
                        .children(brand)
                        .children(self.menu_bar.clone().map(|bar| {
                            // Or Windows takes the press to move the window.
                            div().occlude().child(bar)
                        }))
                        .child(
                            div()
                                .id("sidebar-toggle")
                                // Or Windows takes the press to move the window.
                                .occlude()
                                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                    this.peek
                                        .update(cx, |peek, cx| peek.hover(*hovered && hidden, cx));
                                }))
                                .child(toggle),
                        ),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .occlude()
                        .child(
                            button(
                                "title-commands",
                                IconName::Search,
                                t!("command_center").into(),
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_palette(window, cx);
                                },
                            )),
                        )
                        .child(
                            button("title-settings", IconName::Settings, t!("settings").into())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_tab(Tab::Settings, window, cx);
                                })),
                        ),
                ),
        )
    }

    pub(super) fn set_theme(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.config.theme = value.into();
        self.apply_theme(window, cx);
        self.save();
        cx.notify();
    }

    /// The same choice as in the settings, within reach.
    fn theme_switch(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        const THEMES: [&str; 3] = ["system", "light", "dark"];
        let chosen = THEMES.iter().position(|theme| *theme == self.config.theme);
        let item = |glyph: Lucide, label: String| {
            TabItem::new()
                .cursor_pointer()
                .icon(icon(glyph))
                .aria_label(label)
        };
        TabBar::new("themes")
            .segmented()
            .flex_shrink_0()
            // Anything else in the settings file follows the system.
            .selected_index(chosen.unwrap_or(0))
            .on_click(cx.listener(|this, index: &usize, window, cx| {
                if let Some(theme) = THEMES.get(*index) {
                    this.set_theme(theme, window, cx);
                }
            }))
            .child(item(Lucide::Monitor, t!("theme_system").into()))
            .child(item(Lucide::Sun, t!("theme_light").into()))
            .child(item(Lucide::Moon, t!("theme_dark").into()))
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
                let health = self.tab_health(tab, cx);
                // Said as well, as the colour alone does not reach everyone.
                let spoken = match health {
                    Some(Tone::Good) => format!("{title}, {}", t!("health_good")),
                    Some(Tone::Warn) => format!("{title}, {}", t!("health_warn")),
                    Some(Tone::Bad) => format!("{title}, {}", t!("health_bad")),
                    Some(Tone::Info) | None => title.clone(),
                };
                let dot = health.map(|shade| div().text_color(tone(shade, cx)).child("●"));
                TabItem::new()
                    .cursor_pointer()
                    .aria_label(spoken)
                    .child(tab_label(
                        ("tab-label", index),
                        title,
                        index == self.active,
                        Some(
                            h_flex()
                                .gap_1()
                                .children(dot)
                                .child(
                                    clickable(("close", index))
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Close)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.close_tab(index, window, cx);
                                        })),
                                )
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
        let counted = |label: String, done: usize, total: usize| {
            h_flex()
                .gap_2()
                .child(format!("{label} {done}/{total}"))
                .child(
                    Progress::new("status-progress")
                        .w(px(160.))
                        .value(done as f32 * 100. / total as f32)
                        .accessibility_label(label),
                )
        };
        let reading = self.refreshing.len();
        let running = match &self.running {
            Some(running) => Some(counted(t!("running").into(), running.done, running.total)),
            None if line.as_ref().is_some_and(|line| line.busy) => Some(loading(t!("running"))),
            // A single read is over too soon to be worth a bar.
            None if reading > 0 && self.reads > 1 => Some(counted(
                t!("reading_repos").into(),
                self.reads.saturating_sub(reading),
                self.reads,
            )),
            None => None,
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
                    .child(match &line.branch {
                        Some(name) => div().font_weight(FontWeight::BOLD).child(name.clone()),
                        None => loading(t!("loading_branch")),
                    })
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
            .children((self.setup.is_none() || self.scanning).then(|| Spinner::new().small()))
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
}

impl Render for Keel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A dialog that is open already does not focus a new field itself.
        let asking = self.modals.iter().any(|(m, _)| *m == Modal::Passphrase);
        self.ensure_passphrase_field(asking, window, cx);
        self.sync_modals(window, cx);
        if !self.plugin_opens.is_empty() {
            let tabs = std::mem::take(&mut self.plugin_opens);
            let keel = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                let _ = keel.update(cx, |this, cx| {
                    for tab in tabs {
                        this.open_tab(tab, window, cx);
                    }
                });
            });
        }
        if !self.toasts.is_empty() {
            let toasts = std::mem::take(&mut self.toasts);
            window.defer(cx, move |window, cx| {
                for toast in toasts {
                    window.push_notification(toast, cx);
                }
            });
        }
        let content = match self.tabs.get(self.active) {
            None => nothing(Lucide::PanelLeft, t!("no_tab")).into_any_element(),
            Some(Tab::Overview) => self.overview(cx),
            Some(Tab::Settings) => self.settings(window, cx),
            Some(Tab::Search) => self.search_page(cx),
            Some(Tab::Activity) => self.activity_page(cx),
            Some(Tab::Group(name)) => {
                let name = name.clone();
                self.group_tab(&name, cx)
            }
            Some(Tab::Server(path)) => {
                let path = path.clone();
                match self.server(&path, cx) {
                    Some(server) => {
                        server.update(cx, |server, cx| server.set_bare(false, cx));
                        v_flex()
                            .size_full()
                            .gap_1()
                            .child(self.server_heading(&path, cx))
                            .child(div().flex_1().min_h_0().child(server))
                            .into_any_element()
                    }
                    None => waiting(t!("loading_env"), cx).into_any_element(),
                }
            }
            Some(Tab::Plugin { plugin, page }) => {
                let (plugin, page) = (plugin.clone(), page.clone());
                self.plugin_page(&plugin, &page, cx)
            }
            Some(Tab::Repo(path)) => {
                let path = path.clone();
                self.repo_content(path, window, cx)
            }
        };
        let hidden = self.config.sidebar_hidden;
        let sidebar = (!hidden).then(|| self.sidebar(cx).into_any_element());
        let width = cx
            .try_global::<Panes>()
            .and_then(|panes| panes.0.get("sidebar").copied())
            .unwrap_or(SIDEBAR_WIDTH);
        let peek = (hidden && self.peek.read(cx).is_open()).then(|| {
            div()
                .id("sidebar-peek")
                .absolute()
                .top_0()
                .left_2()
                .bottom_2()
                .w(px(width))
                .occlude()
                .rounded_xl()
                .shadow_lg()
                .child(self.sidebar(cx))
        });
        let main = v_flex()
            .size_full()
            .min_w_0()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(self.tab_bar(cx)))
                    .child(self.theme_switch(cx)),
            )
            .child(v_flex().flex_1().min_h_0().child(content))
            .child(self.status_bar(cx));
        v_flex()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            // Here and not on the overlay: the pointer is past it when it closes.
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                // The overlay, and the margin on both sides of it.
                if this.peek.read(cx).is_open() && event.position.x > px(width + 16.) {
                    this.peek.update(cx, |peek, cx| peek.close(cx));
                }
            }))
            .relative()
            .size_full()
            // The containers float on this.
            .bg(canvas(cx))
            .text_color(cx.theme().foreground)
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                if this.pending.is_none() {
                    // Onto the servers, folders are searched for projects.
                    let servers = this.config.overview_servers
                        && this.tabs.get(this.active) == Some(&Tab::Overview);
                    this.open_tab(Tab::Overview, window, cx);
                    if servers {
                        this.scan_projects(paths.paths().to_vec(), cx);
                    } else {
                        this.show_side(false, cx);
                        this.add_folders(paths.paths().to_vec(), cx);
                    }
                }
            }))
            .child(self.title_bar(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .px_2()
                    .pb_2()
                    .child(split(
                        "sidebar",
                        Axis::Horizontal,
                        SIDEBAR_WIDTH,
                        sidebar,
                        main,
                        cx,
                    ))
                    .children(peek),
            )
    }
}
