use super::nav::switch_targets;
use crate::view::bar::{ActionBar, Btn, Click, MenuLine, click};
use crate::view::style::OffIf as _;
use crate::view::style::Panes;
use crate::view::style::RowHover as _;
use crate::view::style::clickable;
use crate::view::style::split;
use crate::view::style::{Lucide, icon};
use crate::view::style::{loading, nothing, toggle, waiting};
use gpui_kit::component::Size;
use gpui_kit::component::resizable::{resizable_panel, v_resizable};
use gpui_kit::component::skeleton::Skeleton;
use std::borrow::Cow;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use crate::view::modal::{action, frame};
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::{Button, ButtonVariants as _, DropdownButton};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::diff::{Diff, DiffAnnotation, DiffLinePosition, DiffSide};
use gpui_kit::component::input::{Editor, Enter, Textarea};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use keel_git::{Action, Apply, Area, Change, Kind, Line, Operation, PullMode};
use rust_i18n::t;

use super::history::Page;
use super::tree::{self, List, Node};
use super::{Confirm, ListMode, RepoView};
use crate::view::outline::{Outlined, fold_button};
use crate::view::style::{Tone, kind_color, panel, tone};
use crate::view::viewer::{Content, Picture, Rendered, Side, hex_marks, hex_row};

const ROW_HEIGHT: f32 = 28.;
pub(super) const LIST_WIDTH: f32 = 340.;

/// A row of the file list.
#[derive(Clone)]
pub(super) enum Entry {
    Title(Area, usize),
    /// Depth, name, path, open.
    Folder(Area, usize, String, PathBuf, bool),
    /// Depth and name as shown.
    File(Area, Change, usize, String),
}

pub(super) fn indent(depth: usize) -> Pixels {
    px(4. + depth as f32 * 14.)
}

pub(super) fn letter(kind: Option<Kind>) -> &'static str {
    match kind {
        Some(Kind::Added) => "A",
        Some(Kind::Modified) => "M",
        Some(Kind::Deleted) => "D",
        Some(Kind::Renamed) => "R",
        Some(Kind::Copied) => "C",
        Some(Kind::TypeChanged) => "T",
        Some(Kind::Untracked) => "?",
        Some(Kind::Conflicted) => "!",
        None => " ",
    }
}

fn file_size(bytes: usize) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KB", bytes as f64 / 1024.),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.),
    }
}

/// A whole page as one container.
fn floating(page: AnyElement, cx: &App) -> AnyElement {
    panel(cx).size_full().child(page).into_any_element()
}

/// The file on display, and what can be done with it.
struct ViewedFile {
    path: PathBuf,
    area: Area,
    /// Git knows it from before: it has a history and can be blamed.
    past: bool,
    /// The commit it is shown as of, unless it is a change of the working tree.
    revision: Option<String>,
    editable: bool,
    /// The file being edited, and whether it has unsaved text.
    editing: Option<(PathBuf, bool)>,
    svg: bool,
    preview: bool,
    /// A text diff is on screen.
    text: bool,
    /// Rendered Markdown has two sides to show next to each other.
    sides: bool,
    /// Lines of the diff can be staged or unstaged, or also discarded.
    by_line: bool,
    discardable: bool,
    /// The outline of rendered Markdown can be shown.
    outlined: bool,
    unsaved_hidden: bool,
}

impl RepoView {
    fn entries(&self) -> Vec<Entry> {
        let mut entries = Vec::new();
        for area in [Area::Staged, Area::Unstaged] {
            let changes = self.listed(area);
            entries.push(Entry::Title(area, changes.len()));
            let paths: Vec<&Path> = changes.iter().map(|change| change.path.as_path()).collect();
            let list = match area {
                Area::Staged => List::Staged,
                Area::Unstaged => List::Unstaged,
            };
            for row in self.tree_rows(list, &paths) {
                entries.push(match row.node {
                    Node::Folder { path, open } => {
                        Entry::Folder(area, row.depth, row.label, path, open)
                    }
                    Node::File(index) => {
                        let Some(change) = changes.get(index) else {
                            continue;
                        };
                        Entry::File(area, change.as_ref().clone(), row.depth, row.label)
                    }
                });
            }
        }
        entries
    }

    /// Builds the rows of the changes unless they are there already: every
    /// key typed into the commit field draws the page again.
    pub(super) fn ensure_change_rows(&mut self) -> Rc<Vec<Entry>> {
        if let Some((as_list, rows)) = &self.change_rows
            && *as_list == self.prefs.as_list
        {
            return rows.clone();
        }
        let rows = Rc::new(self.entries());
        self.change_rows = Some((self.prefs.as_list, rows.clone()));
        rows
    }

    /// The files of a list, as a tree or one below the other.
    pub(super) fn tree_rows(&self, list: List, paths: &[&Path]) -> Vec<tree::Row> {
        tree::rows(paths, self.prefs.as_list, &|path| {
            self.closed.contains(&(list, path.to_path_buf())) != (list == List::Files)
        })
    }

    /// A folder of a file tree; clicking opens or closes it.
    pub(super) fn folder_row(
        &self,
        id: (&'static str, usize),
        key: (List, PathBuf),
        (depth, label, open): (usize, String, bool),
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        h_flex()
            .id(id)
            .cursor_pointer()
            .w_full()
            .h(px(ROW_HEIGHT))
            .rounded_md()
            .row_hover(false, cx)
            .gap_2()
            .pl(indent(depth))
            .text_color(cx.theme().muted_foreground)
            .child(div().w(px(14.)).child(if open { "▾" } else { "▸" }))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(label),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.closed.remove(&key) {
                    this.closed.insert(key.clone());
                }
                match key.0 {
                    List::Files => this.file_rows = None,
                    List::Staged | List::Unstaged => this.change_rows = None,
                    List::Revision | List::Merge | List::Sparse => {}
                }
                cx.notify();
            }))
    }

    /// Switches all file lists between tree and list.
    pub(super) fn view_btn(&self, cx: &mut Context<Self>) -> Btn {
        let (label, glyph) = match self.prefs.as_list {
            true => (t!("view_tree"), Lucide::ListTree),
            false => (t!("view_list"), Lucide::List),
        };
        Btn::new(
            "view-toggle",
            click(cx, |this, _, cx| {
                this.prefs.as_list = !this.prefs.as_list;
                cx.emit(ListMode(this.prefs.as_list));
                cx.notify();
            }),
        )
        .icon(icon(glyph))
        .text(label)
        .ghost()
    }

    pub(super) fn view_toggle(&self, cx: &mut Context<Self>) -> Button {
        self.view_btn(cx).build("view-toggle".into(), Size::XSmall)
    }

    fn top_bar(&self, cx: &mut Context<Self>) -> ActionBar {
        let status = self
            .state
            .as_ref()
            .and_then(|state| state.snapshot.as_ref().ok())
            .map(|snapshot| &snapshot.status);
        let name = self.status_line().branch;
        let (ahead, behind) = status
            .and_then(|status| status.ahead_behind)
            .unwrap_or_default();
        let button = |id: &'static str, glyph: Lucide, text: String, what: Click| {
            Btn::new(id, what)
                .icon(icon(glyph))
                .text(text)
                .disabled(self.busy)
        };
        let branches = std::rc::Rc::new(switch_targets(self.refs()));
        let (view, busy, remote) = (cx.entity(), self.busy, self.remote);
        let mut bar = ActionBar::new("repo-bar")
            .size(Size::Small)
            .custom(None, move |_, _| match &name {
                // The branch is also the way to switch to another.
                Some(name) if !remote && !branches.is_empty() => {
                    let (view, branches) = (view.clone(), branches.clone());
                    DropdownButton::new("repo-branch")
                        .small()
                        .disabled(busy)
                        .button(
                            clickable("repo-branch-button")
                                .icon(icon(Lucide::GitBranch))
                                .label(name.clone()),
                        )
                        .dropdown_menu(move |mut menu, _, _| {
                            // A remote may have more branches than fit.
                            menu = menu.scrollable(true);
                            for target in branches.iter() {
                                let (view, branch) = (view.clone(), target.branch.clone());
                                menu = menu.item(
                                    PopupMenuItem::new(target.label.clone())
                                        .checked(target.head)
                                        .disabled(target.head)
                                        .on_click(move |_, _, cx| {
                                            view.update(cx, |this, cx| {
                                                this.run(Action::Switch(branch.clone()), cx)
                                            })
                                        }),
                                );
                            }
                            menu
                        })
                        .into_any_element()
                }
                Some(name) => div()
                    .font_weight(FontWeight::BOLD)
                    .child(name.clone())
                    .into_any_element(),
                // Named for screen readers, as the placeholder says nothing.
                None => div()
                    .child(
                        div()
                            .id("branch-loading")
                            .aria_label(t!("loading_branch").to_string())
                            .child(Skeleton::new().w(px(120.)).h(px(14.))),
                    )
                    .into_any_element(),
            });
        let fetch = button(
            "repo-fetch",
            Lucide::CloudDownload,
            t!("fetch").into(),
            click(cx, |this, _, cx| {
                let prune = this.prefs.prune;
                this.run(Action::Fetch { prune }, cx)
            }),
        );
        let running = self.busy.then(|| t!("running").to_string());
        if self.remote {
            let fetched = status
                .is_some()
                .then(|| self.state.as_ref()?.snapshot.as_ref().ok()?.last_fetch)
                .flatten()
                .map(|time| format!("{}: {}", t!("last_fetch"), crate::view::render::age(time)));
            bar = bar
                .custom(None, move |_, cx| {
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(fetched.clone().unwrap_or_default())
                        .into_any_element()
                })
                .spacer();
            if let Some(text) = running {
                bar = bar.custom(None, move |_, _| loading(text.clone()).into_any_element());
            }
            return bar.button(fetch.primary());
        }
        if ahead > 0 {
            bar = bar.custom(None, move |_, cx| {
                div()
                    .text_color(tone(Tone::Good, cx))
                    .child(format!("↑{ahead}"))
                    .into_any_element()
            });
        }
        if behind > 0 {
            bar = bar.custom(None, move |_, cx| {
                div()
                    .text_color(tone(Tone::Bad, cx))
                    .child(format!("↓{behind}"))
                    .into_any_element()
            });
        }
        bar = bar.spacer();
        if let Some(text) = running {
            bar = bar.custom(None, move |_, _| loading(text.clone()).into_any_element());
        }
        let (view, default, busy) = (cx.entity(), self.prefs.pull_mode, self.busy);
        let pull_menu = MenuLine {
            title: t!("pull").to_string(),
            disabled: busy,
            click: click(cx, |this, _, cx| {
                let mode = this.prefs.pull_mode;
                this.run(Action::PullHere { mode, stash: false }, cx)
            }),
        };
        let push = button(
            "repo-push",
            Lucide::ArrowUpFromLine,
            t!("push").into(),
            click(cx, |this, _, cx| this.push(false, cx)),
        )
        .primary();
        let push_menu = MenuLine {
            title: t!("push").to_string(),
            disabled: busy,
            click: click(cx, |this, _, cx| this.push(false, cx)),
        };
        let folder = self.path.clone();
        let open = if cfg!(target_os = "macos") {
            t!("open_in_finder")
        } else {
            t!("open_folder")
        };
        bar.button(fetch)
            .custom_short(pull_menu, move |text, _, _| {
                Badge::new()
                    .count(behind as usize)
                    .child(Self::pull_button(&view, default, busy, text))
                    .into_any_element()
            })
            .custom_short(push_menu, move |text, _, _| {
                let push = push.clone();
                let push = if text { push } else { push.icon_only() };
                Badge::new()
                    .count(ahead as usize)
                    .child(push.build("repo-push".into(), Size::Small))
                    .into_any_element()
            })
            .button(
                button(
                    "repo-force-push",
                    Lucide::CloudUpload,
                    t!("force_push").into(),
                    click(cx, |this, _, cx| {
                        this.dialogs.confirm = Some(Confirm::ForcePush);
                        cx.notify();
                    }),
                )
                .ghost(),
            )
            .button(
                Btn::new(
                    "repo-open-folder",
                    Rc::new(move |_, cx| cx.open_with_system(&folder)),
                )
                .icon(icon(Lucide::FolderOpen))
                .text(open.to_string()),
            )
            .button(
                Btn::new("repo-refresh", click(cx, |this, _, cx| this.refresh(cx)))
                    .icon(icon(Lucide::RefreshCw))
                    .text(t!("refresh").to_string()),
            )
    }

    /// Pull with the default mode; the arrow offers each mode once.
    fn pull_button(
        view: &Entity<Self>,
        default: PullMode,
        busy: bool,
        text: bool,
    ) -> DropdownButton {
        let (pull, modes) = (view.clone(), view.clone());
        DropdownButton::new("repo-pull-menu")
            .small()
            .disabled(busy)
            .button(
                clickable("repo-pull")
                    .icon(icon(Lucide::ArrowDownToLine))
                    .tooltip(t!("pull").to_string())
                    .accessibility_label(t!("pull").to_string())
                    .when(text, |button| button.label(t!("pull").to_string()))
                    .on_click(move |_, _, cx| {
                        pull.update(cx, |this, cx| {
                            let mode = this.prefs.pull_mode;
                            this.run(Action::PullHere { mode, stash: false }, cx)
                        });
                    }),
            )
            .dropdown_menu(move |mut menu, _, _| {
                for (mode, label) in [
                    (PullMode::FfOnly, t!("pull_ff_only")),
                    (PullMode::Merge, t!("pull_merge")),
                    (PullMode::Rebase, t!("pull_rebase")),
                ] {
                    let view = modes.clone();
                    let label = format!("{} {label}", t!("pull"));
                    menu = menu.item(PopupMenuItem::new(label).checked(mode == default).on_click(
                        move |_, _, cx| {
                            view.update(cx, |this, cx| {
                                this.run(Action::PullHere { mode, stash: false }, cx)
                            });
                        },
                    ));
                }
                menu
            })
    }

    fn entry(&self, index: usize, entry: Entry, cx: &mut Context<Self>) -> AnyElement {
        let row = h_flex().w_full().h(px(ROW_HEIGHT)).gap_2().pr_1();
        match entry {
            Entry::Title(area, count) => {
                let (title, all) = match area {
                    Area::Staged => (t!("staged", n = count), t!("unstage_all")),
                    Area::Unstaged => (t!("unstaged", n = count), t!("stage_all")),
                };
                row.pl_1()
                    .text_color(cx.theme().muted_foreground)
                    .child(div().flex_1().text_sm().child(title.to_string()))
                    .child(
                        clickable(("all", index))
                            .xsmall()
                            .ghost()
                            .label(all.to_string())
                            .off_if(self.busy || count == 0)
                            .on_click(cx.listener(move |this, _, _, cx| match area {
                                Area::Staged => {
                                    let listed = this.listed(area).into_iter();
                                    this.unstage(listed.map(Cow::into_owned).collect(), cx)
                                }
                                Area::Unstaged => this.stage_all(cx),
                            })),
                    )
                    .into_any_element()
            }
            Entry::Folder(area, depth, label, path, open) => {
                let list = match area {
                    Area::Staged => List::Staged,
                    Area::Unstaged => List::Unstaged,
                };
                self.folder_row(("folder", index), (list, path), (depth, label, open), cx)
                    .into_any_element()
            }
            Entry::File(area, change, depth, label) => {
                let kind = match area {
                    Area::Staged => change.staged,
                    Area::Unstaged => change.unstaged,
                };
                let selected = self
                    .shown
                    .selected
                    .as_ref()
                    .is_some_and(|(path, of)| *path == change.path && *of == area);
                let dirty = self
                    .edits
                    .editors
                    .get(&change.path)
                    .is_some_and(|e| e.dirty);
                let (path, moved, discarded) =
                    (change.path.clone(), change.clone(), change.clone());
                let conflicted = kind == Some(Kind::Conflicted);
                row.id(("file", index))
                    .cursor_pointer()
                    .pl(indent(depth))
                    .rounded_md()
                    .when(selected, |row| row.bg(cx.theme().accent))
                    .row_hover(selected, cx)
                    .text_color(kind_color(kind, cx))
                    .child(div().w(px(14.)).child(letter(kind)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(if dirty { format!("● {label}") } else { label }),
                    )
                    .children((area == Area::Unstaged && !conflicted).then(|| {
                        clickable(("discard", index))
                            .xsmall()
                            .ghost()
                            .icon(icon(Lucide::Undo2))
                            .tooltip(t!("discard").to_string())
                            .off_if(self.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.dialogs.confirm =
                                    Some(Confirm::Discard(vec![discarded.clone()]));
                                cx.notify();
                            }))
                    }))
                    // A conflict is settled in its own view: adding it here
                    // would commit the markers.
                    .children((!conflicted).then(|| {
                        clickable(("move", index))
                            .xsmall()
                            .icon(icon(if area == Area::Staged {
                                Lucide::Minus
                            } else {
                                Lucide::Plus
                            }))
                            .tooltip(if area == Area::Staged {
                                t!("unstage").to_string()
                            } else {
                                t!("stage").to_string()
                            })
                            .off_if(self.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let changes = vec![moved.clone()];
                                match area {
                                    Area::Staged => this.unstage(changes, cx),
                                    Area::Unstaged => this.stage(changes, cx),
                                }
                            }))
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select(path.clone(), area, cx);
                    }))
                    .into_any_element()
            }
        }
    }

    fn may_commit(&self, cx: &App) -> bool {
        !self.busy
            && !self.message.read(cx).value().trim().is_empty()
            && (self.amend || !self.listed(Area::Staged).is_empty())
    }

    fn commit_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let may_commit = self.may_commit(cx);
        v_flex()
            .size_full()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    // Before the field turns it into a line break.
                    .capture_action(cx.listener(|this, enter: &Enter, window, cx| {
                        if enter.secondary {
                            cx.stop_propagation();
                            if this.may_commit(cx) {
                                this.commit(window, cx);
                            }
                        }
                    }))
                    .child(Textarea::new(&self.message).h_full()),
            )
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        Checkbox::new("amend")
                            .cursor_pointer()
                            .label("Amend")
                            .checked(self.amend)
                            .on_click(cx.listener(|this, checked, window, cx| {
                                this.set_amend(*checked, window, cx);
                            })),
                    )
                    .child(
                        Checkbox::new("signoff")
                            .cursor_pointer()
                            .label("Sign-off")
                            .checked(self.signoff.unwrap_or(self.prefs.signoff_default))
                            .on_click(cx.listener(|this, checked, _, cx| {
                                this.signoff = Some(*checked);
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        clickable("commit")
                            .icon(icon(Lucide::GitCommitHorizontal))
                            .primary()
                            .label(t!("commit").to_string())
                            .off_if(!may_commit)
                            .on_click(cx.listener(|this, _, window, cx| this.commit(window, cx))),
                    ),
            )
    }

    fn viewed_file(&self) -> Option<ViewedFile> {
        let staging = self.shown.selected.clone();
        let shown = staging
            .as_ref()
            .map(|(path, _)| path.clone())
            .or_else(|| self.history.shown_path());
        let path = shown?;
        // Files of a commit or stash can only be looked at.
        let area = staging.as_ref().map_or(Area::Staged, |(_, area)| *area);
        let change = staging.as_ref().and_then(|_| self.change(&path, area));
        // A renamed or conflicted file cannot be split up line by line.
        let by_line = change.as_ref().is_some_and(|change| {
            change.original.is_none() && change.unstaged != Some(Kind::Conflicted)
        });
        let untracked = change
            .as_ref()
            .is_some_and(|change| change.unstaged == Some(Kind::Untracked));
        let svg = matches!(
            &self.shown.content,
            Some(Content::Pictures { patch: Some(_), .. })
        );
        let text = self.shown.text.is_some()
            && (matches!(self.shown.content, Some(Content::Text(..))) || self.shown.svg_as_text);
        let editing = self
            .editing()
            .map(|(path, editing)| (path.clone(), editing.dirty));
        let editable = area == Area::Unstaged
            && self.hidden().is_none()
            && matches!(self.shown.content, Some(Content::Text(..)))
            && change.as_ref().is_some_and(|change| self.can_edit(change));
        let hidden = self.hidden().is_some();
        let unsaved_hidden = hidden && editing.as_ref().is_some_and(|(_, dirty)| *dirty);
        // While editing, the diff and what acts on it are not on screen. With
        // hidden values the editors are not either.
        let editors = editing.is_some() && !hidden;
        let preview =
            !editors && !hidden && matches!(self.shown.content, Some(Content::Text(_, Some(_))));
        let text = text && !editors && !(preview && self.rendering.rendered_diff);
        // Only rendered Markdown has two sides to show next to each other.
        let sides = preview
            && self.rendering.rendered_diff
            && self
                .shown
                .text
                .as_ref()
                .is_some_and(|text| text.preview.is_some());
        // Also not below the diff that stands in for hidden editors: discarding
        // there would change the file under unsaved text.
        let by_line = by_line && staging.is_some() && editing.is_none();
        // Git cannot take apart the patch that unstages a new file, or stages a
        // deleted one: only the file as a whole.
        let whole = change.as_ref().is_some_and(|change| match area {
            Area::Staged => change.staged == Some(Kind::Added),
            Area::Unstaged => change.unstaged == Some(Kind::Deleted),
        });

        // Only what git already knows has a past.
        let past = match &change {
            Some(change) => ![change.staged, change.unstaged]
                .iter()
                .any(|kind| matches!(kind, Some(Kind::Untracked | Kind::Added | Kind::Renamed))),
            None => self
                .history
                .shown_revision()
                .is_some_and(|(_, kind)| kind != Some(Kind::Deleted)),
        };
        let revision = staging
            .is_none()
            .then(|| self.history.shown_revision())
            .flatten()
            .map(|(rev, _)| rev);
        let outlined = !editors
            && !hidden
            && self.rendering.rendered_diff
            && matches!(
                self.shown.content,
                Some(Content::Text(_, Some(Rendered::Markdown(_))))
            );
        let discardable = text && by_line && area == Area::Unstaged && !untracked;
        let by_line = text && by_line && !whole;
        Some(ViewedFile {
            path,
            area,
            past,
            revision,
            editable,
            editing,
            svg,
            preview,
            text,
            sides,
            by_line,
            discardable,
            outlined,
            unsaved_hidden,
        })
    }

    /// Actions for the diff, above it.
    pub(super) fn viewer_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let Some(file) = self.viewed_file() else {
            return div();
        };
        h_flex()
            .gap_2()
            .children(file.outlined.then(|| self.outline_toggle(cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(file.path.display().to_string()),
            )
            .children(file.unsaved_hidden.then(|| {
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t!("unsaved_hidden").to_string())
            }))
            .children(self.reveal_toggle(cx))
            .map(|row| self.past_buttons(row, &file, cx))
            .map(|row| self.edit_buttons(row, &file, cx))
            .map(|row| self.view_buttons(row, &file, cx))
            .map(|row| self.line_buttons(row, &file, cx))
    }

    /// History and blame.
    fn past_buttons(&self, row: Div, file: &ViewedFile, cx: &mut Context<Self>) -> Div {
        let (of_history, of_blame) = (file.path.clone(), file.path.clone());
        let (past, revision) = (file.past, file.revision.clone());
        row.children(past.then(|| {
            clickable("file-history")
                .icon(icon(Lucide::RotateCcwClock))
                .xsmall()
                .ghost()
                .label(t!("file_history").to_string())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.show_file_history(of_history.clone(), cx);
                }))
        }))
        .children(past.then(|| {
            clickable("blame")
                .icon(icon(Lucide::UserSearch))
                .xsmall()
                .ghost()
                .label("Blame")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.show_blame(of_blame.clone(), revision.clone(), cx);
                }))
        }))
    }

    /// Switching to the editor, saving and dropping what was typed.
    fn edit_buttons(&self, row: Div, file: &ViewedFile, cx: &mut Context<Self>) -> Div {
        let edit_path = file.path.clone();
        let (editable, editing) = (file.editable, &file.editing);
        row.children((editable || editing.is_some()).then(|| {
            let on = editing.is_some();
            toggle("edit", Lucide::Pencil, t!("edit").into(), editing.is_some())
                .xsmall()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_editing(edit_path.clone(), !on, cx);
                }))
        }))
        .children(editing.iter().filter(|(_, dirty)| *dirty).map(|(path, _)| {
            let (save, drop) = (path.clone(), path.clone());
            h_flex()
                .gap_2()
                .child(
                    clickable("save")
                        .icon(icon(Lucide::Save))
                        .small()
                        .primary()
                        .label(t!("save").to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.save_edit(save.clone(), false, cx);
                        })),
                )
                .child(
                    clickable("drop-edits")
                        .icon(icon(Lucide::Undo2))
                        .small()
                        .ghost()
                        .label(t!("drop_edits").to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.dialogs.confirm = Some(Confirm::DropEdits(drop.clone()));
                            cx.notify();
                        })),
                )
        }))
    }

    /// How the file is shown.
    fn view_buttons(&self, row: Div, file: &ViewedFile, cx: &mut Context<Self>) -> Div {
        let (svg, preview, text, sides) = (file.svg, file.preview, file.text, file.sides);
        row.children(svg.then(|| {
            toggle(
                "svg-text",
                Lucide::Code,
                t!("as_text").into(),
                self.shown.svg_as_text,
            )
            .small()
            .on_click(cx.listener(|this, _, _, cx| {
                this.shown.svg_as_text = !this.shown.svg_as_text;
                cx.notify();
            }))
        }))
        .children(preview.then(|| self.preview_toggle(cx).small()))
        .children((text && !sides).then(|| {
            let jump = |id: &'static str, symbol, tip: String, forward: bool| {
                clickable(id)
                    .icon(icon(symbol))
                    .small()
                    .ghost()
                    .tooltip(tip)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(diff) = &this.shown.text {
                            diff.state.update(cx, |state, cx| match forward {
                                true => state.next_change(cx),
                                false => state.previous_change(cx),
                            });
                        }
                    }))
            };
            h_flex()
                .child(jump(
                    "previous-change",
                    Lucide::ArrowUp,
                    t!("previous_change").into(),
                    false,
                ))
                .child(jump(
                    "next-change",
                    Lucide::ArrowDown,
                    t!("next_change").into(),
                    true,
                ))
        }))
        .children((text || sides).then(|| {
            toggle(
                "split",
                Lucide::Columns2,
                t!("side_by_side").into(),
                self.shown.split,
            )
            .small()
            .on_click(cx.listener(|this, _, _, cx| this.set_split(!this.shown.split, cx)))
        }))
        .children((sides && self.shown.split).then(|| {
            toggle(
                "sync-scroll",
                Lucide::Link,
                t!("sync_scroll").into(),
                self.rendering.sync_scroll,
            )
            .small()
            .on_click(cx.listener(|this, _, _, cx| {
                this.rendering.sync_scroll = !this.rendering.sync_scroll;
                cx.notify();
            }))
        }))
    }

    /// Staging, unstaging and discarding the selected lines.
    fn line_buttons(&self, row: Div, file: &ViewedFile, cx: &mut Context<Self>) -> Div {
        let lines = self.selected_lines(cx);
        let area = file.area;
        let action = match area {
            Area::Staged => Apply::Unstage,
            Area::Unstaged => Apply::Stage,
        };
        let (by_line, discardable) = (file.by_line, file.discardable);
        row.children(by_line.then(|| {
            let lines = lines.clone();
            clickable("lines")
                .small()
                .icon(icon(match area {
                    Area::Staged => Lucide::Minus,
                    Area::Unstaged => Lucide::Plus,
                }))
                .label(match area {
                    Area::Staged => t!("unstage_lines", n = lines.len()).to_string(),
                    Area::Unstaged => t!("stage_lines", n = lines.len()).to_string(),
                })
                .off_if(self.busy || lines.is_empty())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.apply_lines(lines.clone(), action, cx);
                }))
        }))
        .children(discardable.then(|| {
            clickable("discard-lines")
                .icon(icon(Lucide::Undo2))
                .small()
                .ghost()
                .label(t!("discard_lines").to_string())
                .off_if(self.busy || lines.is_empty())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(diff) = &this.shown.text {
                        this.dialogs.confirm =
                            Some(Confirm::DiscardLines(diff.patch.clone(), lines.clone()));
                        cx.notify();
                    }
                }))
        }))
    }

    /// Folds the outline of a rendered Markdown file away and back.
    pub(super) fn outline_toggle(&self, cx: &Context<Self>) -> AnyElement {
        let toggle = cx.listener(|this, _, _, cx| {
            this.rendering.outline_folded = !this.rendering.outline_folded;
            cx.notify();
        });
        fold_button(
            self.rendering.outline_folded,
            &self.rendering.outline_peek,
            toggle,
        )
    }

    /// Switches the diff to the rendered file and back.
    pub(super) fn preview_toggle(&self, cx: &Context<Self>) -> Button {
        toggle(
            "rendered-diff",
            Lucide::Eye,
            t!("preview").into(),
            self.rendering.rendered_diff,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.rendering.rendered_diff = !this.rendering.rendered_diff;
            cx.notify();
        }))
    }

    fn diff(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(text) = &self.shown.text else {
            return nothing(Lucide::Equal, t!("no_difference")).into_any_element();
        };
        let area = self
            .shown
            .selected
            .as_ref()
            .map_or(Area::Staged, |(_, area)| *area);
        let editing = self.editing().is_some();
        let by_hunk = !editing
            && self.shown.selected.as_ref().is_some_and(|(path, area)| {
                self.change(path, *area).is_some_and(|change| {
                    change.original.is_none() && change.unstaged != Some(Kind::Conflicted)
                })
            });
        let hunks = if by_hunk {
            text.hunks.clone()
        } else {
            Rc::from([])
        };
        // A button below the last change of every hunk.
        let annotations: Vec<DiffAnnotation> = hunks
            .iter()
            .enumerate()
            .filter_map(|(index, hunk)| {
                let (side, number) = match *hunk.lines.last()? {
                    Line::Removed(number) => (DiffSide::Original, number),
                    Line::Added(number) => (DiffSide::Modified, number),
                };
                Some(DiffAnnotation::line(
                    ("hunk", index),
                    DiffLinePosition::new(text.file.clone(), side, number as usize),
                ))
            })
            .collect();
        let view = cx.entity().downgrade();
        let busy = self.busy;
        Diff::new(&text.state)
            .annotations(annotations)
            .render_annotation(move |annotation, _, _| {
                let lines = hunks
                    .iter()
                    .enumerate()
                    .find(|(index, _)| annotation.id() == &ElementId::from(("hunk", *index)))
                    .map(|(_, hunk)| hunk.lines.clone());
                let view = view.clone();
                h_flex().justify_end().px_2().children(lines.map(|lines| {
                    clickable(annotation.id().clone())
                        .xsmall()
                        .label(match area {
                            Area::Staged => t!("unstage_hunk").to_string(),
                            Area::Unstaged => t!("stage_hunk").to_string(),
                        })
                        .off_if(busy)
                        .on_click(move |_, _, cx| {
                            let lines = lines.clone();
                            let _ = view.update(cx, |this, cx| {
                                let action = match area {
                                    Area::Staged => Apply::Unstage,
                                    Area::Unstaged => Apply::Stage,
                                };
                                this.apply_lines(lines, action, cx);
                            });
                        })
                }))
            })
            .size_full()
            .into_any_element()
    }

    pub(super) fn note(&self, text: String, cx: &mut Context<Self>) -> AnyElement {
        div()
            .p_3()
            .text_color(cx.theme().muted_foreground)
            .child(text)
            .into_any_element()
    }

    fn picture(&self, title: String, picture: &Picture, cx: &mut Context<Self>) -> Div {
        let dimensions = picture
            .dimensions
            .map(|(width, height)| format!("{width} × {height} · "))
            .unwrap_or_default();
        let image = img(picture.image.clone());
        let image = match (self.shown.zoom, picture.dimensions) {
            (Some(zoom), Some((width, height))) => image
                .w(px(width as f32 * zoom))
                .h(px(height as f32 * zoom))
                .flex_shrink_0(),
            _ => image.size_full().object_fit(ObjectFit::Contain),
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap_1()
            .child(format!("{title} · {dimensions}{}", file_size(picture.size)))
            .child(
                div()
                    .id(SharedString::from(title))
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(image),
            )
    }

    fn pictures(
        &self,
        old: Option<&Picture>,
        new: Option<&Picture>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let zoom = |id: &'static str, label: &str, value: Option<f32>| {
            let button = clickable(id).xsmall().label(label.to_owned());
            let button = if self.shown.zoom == value {
                button.primary()
            } else {
                button
            };
            button.on_click(cx.listener(move |this, _, _, cx| {
                this.shown.zoom = value;
                cx.notify();
            }))
        };
        let bar = h_flex()
            .gap_1()
            .child(zoom("zoom-fit", &t!("fit"), None))
            .child(zoom("zoom-50", "50 %", Some(0.5)))
            .child(zoom("zoom-100", "100 %", Some(1.)))
            .child(zoom("zoom-200", "200 %", Some(2.)))
            .child(zoom("zoom-400", "400 %", Some(4.)));
        let sides = h_flex()
            .flex_1()
            .min_h_0()
            .gap_2()
            .children(old.map(|p| self.picture(t!("old").into(), p, cx)))
            .children(new.map(|p| self.picture(t!("new").into(), p, cx)));
        v_flex()
            .size_full()
            .gap_2()
            .child(bar)
            .child(sides)
            .into_any_element()
    }

    /// A hex dump; of a changed file both versions in one, the differences lit.
    fn hex(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(Content::Binary { old, new }) = &self.shown.content else {
            return div().into_any_element();
        };
        let size = |bytes: &Arc<Vec<u8>>| file_size(bytes.len());
        let (summary, old, new) = match (old, new) {
            (Some(old), Some(new)) => (
                format!("{} {} → {} {}", t!("old"), size(old), t!("new"), size(new)),
                old.clone(),
                new.clone(),
            ),
            (Some(one), None) | (None, Some(one)) => (size(one), one.clone(), one.clone()),
            (None, None) => return div().into_any_element(),
        };
        let rows = self.shown.hex_rows.clone();
        let count = match rows.len() {
            0 => new.len().div_ceil(16),
            compared => compared,
        };
        let (removed, added) = (tone(Tone::Bad, cx), tone(Tone::Good, cx));
        v_flex()
            .size_full()
            .gap_2()
            .child(summary)
            .child(
                uniform_list("hex", count, move |range: Range<usize>, _, _| {
                    range
                        .map(|index| rows.get(index).copied().unwrap_or((index, Side::Same)))
                        .map(|(row, side)| {
                            let (sign, bytes, other, color) = match side {
                                Side::Same => ("  ", &new, &new, None),
                                Side::Old => ("- ", &old, &new, Some(removed)),
                                Side::New => ("+ ", &new, &old, Some(added)),
                            };
                            let marks = hex_marks(bytes, other, row).into_iter().map(|at| {
                                let lit = HighlightStyle {
                                    background_color: color.map(|color| color.opacity(0.45)),
                                    ..Default::default()
                                };
                                (at.start + sign.len()..at.end + sign.len(), lit)
                            });
                            let text = format!("{sign}{}", hex_row(bytes, row));
                            div()
                                .whitespace_nowrap()
                                .when_some(color, |line, color| line.bg(color.opacity(0.12)))
                                .child(StyledText::new(text).with_highlights(marks))
                        })
                        .collect()
                })
                .flex_1()
                .font_family(cx.theme().mono_font_family.clone())
                .text_sm(),
            )
            .into_any_element()
    }

    pub(super) fn viewer(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.shown.content {
            None if self.shown.selected.is_some()
                || self.file.is_some()
                || self.history.shown_path().is_some() =>
            {
                waiting(t!("loading_file"), cx).into_any_element()
            }
            None => nothing(Lucide::FileDiff, t!("pick_file")).into_any_element(),
            Some(Content::Message(message)) => self.note(message.clone(), cx),
            Some(Content::Pictures { .. }) if self.shown.svg_as_text => self.diff(cx),
            Some(Content::Pictures { old, new, .. }) => {
                self.pictures(old.as_ref(), new.as_ref(), cx)
            }
            Some(Content::Binary { .. }) if self.hidden().is_some() => {
                self.note(t!("hidden_content").into(), cx)
            }
            Some(Content::Binary { .. }) => self.hex(cx),
            Some(Content::Text(_, Some(sides)))
                if self.rendering.rendered_diff && self.hidden().is_none() =>
            {
                self.rendered(sides, cx)
            }
            Some(Content::Text(..)) => self.diff(cx),
            Some(Content::Source(_, Some(rendered)))
                if !self.rendering.raw_markdown && self.hidden().is_none() =>
            {
                match rendered {
                    Rendered::Schema(schema) => self.schema_tree(schema, cx),
                    Rendered::Markdown([_, text]) => {
                        let name = self.file.as_deref().unwrap_or_else(|| Path::new(""));
                        let text = text.clone().unwrap_or_default();
                        let id = name.display().to_string();
                        let (folded, peek) = (
                            self.rendering.outline_folded,
                            self.rendering.outline_peek.clone(),
                        );
                        Outlined::new(id, text, folded, peek).into_any_element()
                    }
                }
            }
            Some(Content::Source(..)) => match &self.file_view {
                Some((_, state)) => Editor::new(state)
                    .readonly(true)
                    .bordered(false)
                    .size_full()
                    .into_any_element(),
                None => waiting(t!("loading_file"), cx).into_any_element(),
            },
        }
    }

    pub(super) fn confirm_dialog(&self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let Some(confirm) = &self.dialogs.confirm else {
            return dialog;
        };
        let text = Self::confirm_text(confirm);
        let leave = |this: &mut Self, cx: &mut Context<Self>| {
            this.dialogs.confirm = None;
            cx.notify();
        };
        let actions = vec![
            action(
                Button::new("confirm-no").label(t!("cancel").to_string()),
                false,
                move |this, _, cx| leave(this, cx),
                cx,
            ),
            action(
                Button::new("confirm-yes")
                    .danger()
                    .label(t!("yes_do_it").to_string()),
                self.busy,
                |this: &mut Self, _, cx| this.confirmed(cx),
                cx,
            ),
        ];
        frame(dialog, t!("confirm_title").into(), text, actions, leave, cx).w(px(460.))
    }
}

impl RepoView {
    fn changes_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let entries = self.ensure_change_rows();
        let list = uniform_list(
            "files",
            entries.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .filter_map(|index| Some((index, entries.get(index)?.clone())))
                    .map(|(index, entry)| this.entry(index, entry, cx))
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1();
        let clean = self
            .ensure_change_rows()
            .iter()
            .all(|entry| matches!(entry, Entry::Title(_, 0)));
        let list = match clean {
            true => nothing(Lucide::CircleCheck, t!("no_changes")).into_any_element(),
            false => list.into_any_element(),
        };
        let changed = panel(cx)
            .size_full()
            .child(h_flex().justify_end().child(self.view_toggle(cx)))
            .child(list);
        // Like `split`, but it is the lower pane that keeps its height.
        let height = cx
            .try_global::<Panes>()
            .and_then(|panes| panes.0.get("commit").copied())
            .unwrap_or(170.);
        let files = v_resizable("commit")
            .child(resizable_panel().child(v_flex().size_full().pb_1().child(changed)))
            .child(
                resizable_panel()
                    .size(px(height))
                    .size_range(px(140.)..px(600.))
                    .fixed()
                    .child(
                        v_flex()
                            .size_full()
                            .pt_1()
                            .child(panel(cx).size_full().child(self.commit_panel(cx))),
                    ),
            )
            .on_resize(|state, _, cx| {
                if let Some(size) = state.read(cx).sizes().last() {
                    let size = f32::from(*size);
                    cx.default_global::<Panes>().0.insert("commit".into(), size);
                }
            });
        // Saving also works while hidden values keep the editors, which have
        // their own shortcut, off the screen.
        let unsaved = self
            .editing()
            .filter(|(_, editing)| editing.dirty)
            .map(|(path, _)| path.clone())
            .filter(|_| self.hidden().is_some());
        let detail = panel(cx)
            .size_full()
            .when_some(unsaved, |detail, path| {
                detail.capture_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "s" && event.keystroke.modifiers.secondary(cx) {
                        cx.stop_propagation();
                        this.save_edit(path.clone(), false, cx);
                    }
                }))
            })
            .gap_2()
            .child(self.viewer_bar(cx))
            .child(
                div().flex_1().min_h_0().child(
                    self.editor_view(cx)
                        .or_else(|| self.conflict_view(cx))
                        .unwrap_or_else(|| self.viewer(cx)),
                ),
            );
        split(
            "changes",
            Axis::Horizontal,
            LIST_WIDTH,
            Some(files.into_any_element()),
            detail,
            cx,
        )
        .into_any_element()
    }
}

impl Render for RepoView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_redaction(cx);
        self.ensure_editor(window, cx);
        self.ensure_three(window, cx);
        self.ensure_file_view(window, cx);
        if self.history.page == Page::Files {
            self.ensure_file_rows();
        }
        // After a merge or squash git has a message ready.
        // A rebase keeps its own messages, so there is nothing to edit there.
        if let Some(state) = &self.state {
            let rebasing = state
                .snapshot
                .as_ref()
                .is_ok_and(|snapshot| snapshot.operation == Some(Operation::Rebase));
            let pending = state.pending.clone().filter(|_| !rebasing);
            if pending != self.prefilled {
                let current = self.message.read(cx).value();
                let text = match (&pending, &self.prefilled) {
                    (Some(text), _) if current.is_empty() => Some(text.clone()),
                    // Done or aborted: what was only filled in goes again.
                    (None, Some(old)) if current.as_ref() == old.as_str() => Some(String::new()),
                    _ => None,
                };
                if let Some(text) = text {
                    self.message
                        .update(cx, |field, cx| field.set_value(text, window, cx));
                }
                self.prefilled = pending;
            }
        }
        let error = self.state.as_ref().and_then(|state| {
            state
                .snapshot
                .as_ref()
                .err()
                .or(state.changes.as_ref().err())
                .or(state.refs.as_ref().err())
                .or(state.stashes.as_ref().err())
                .or(state.remotes.as_ref().err())
                .cloned()
        });
        // Lists that are not read yet must not pass for empty ones.
        let unread = match self.history.page {
            // Keeps its search bar and waits in the list below it.
            Page::History => None,
            // Unread until first visited: files are only listed for this page.
            Page::Files => self
                .state
                .as_ref()
                .is_none_or(|state| state.files.is_none())
                .then(|| t!("loading_files")),
            Page::Reflog => self
                .state
                .as_ref()
                .is_none_or(|state| state.reflog.is_none())
                .then(|| t!("loading_reflog")),
            page => self.state.is_none().then(|| match page {
                Page::Branches => t!("loading_branches"),
                Page::Tags => t!("loading_tags"),
                Page::Stashes => t!("loading_stashes"),
                Page::Remotes => t!("loading_remotes"),
                Page::Worktrees => t!("loading_worktrees"),
                Page::Submodules => t!("loading_submodules"),
                _ => t!("loading_changes"),
            }),
        };
        let page = match self.history.page {
            _ if unread.is_some() => {
                let text = unread.unwrap_or_default();
                floating(waiting(text, cx).into_any_element(), cx)
            }
            Page::Changes => self.changes_page(cx),
            Page::History => self.history_page(cx),
            Page::Files => self.files_page(cx),
            Page::Branches => floating(self.branches_page(cx), cx),
            Page::Tags => self.tags_page(cx),
            Page::Stashes => self.stashes_page(cx),
            Page::Remotes => floating(self.remotes_page(cx), cx),
            Page::Worktrees => self.worktrees_page(cx),
            Page::Submodules => self.submodules_page(cx),
            Page::Reflog => self.reflog_page(cx),
        };
        let page = self.inspect_page(cx).unwrap_or(page);

        v_flex()
            .relative()
            .size_full()
            .gap_2()
            .child(
                panel(cx)
                    .gap_2()
                    .child(self.top_bar(cx))
                    .child(self.page_bar(cx)),
            )
            .children(self.operation_bar(cx))
            .children(error.map(|error| div().text_color(cx.theme().danger).child(error)))
            .child(div().flex_1().min_h_0().child(page))
    }
}
