//! All files of the working tree, and the chosen one as it is.

use crate::view::style::clickable;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::button::{ButtonVariants as _, DropdownButton};
use gpui_kit::component::input::EditorState;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use keel_git::{Kind, RefKind};
use rust_i18n::t;

use super::render::LIST_WIDTH;
use super::tree::{List, Node};
use super::{Content, Rendered, RepoView, background, viewer};
use crate::redact;
use crate::view::style::OffIf as _;
use crate::view::style::RowHover as _;
use crate::view::style::toggle;
use crate::view::style::{Adaptive, Lucide, icon, nothing, panel, split};

const ROW: f32 = 24.;

impl RepoView {
    /// What the explorer reads of a remote repository.
    pub(super) fn rev(&self) -> &str {
        self.rev.as_deref().unwrap_or("HEAD")
    }

    /// Whether the files come from a revision instead of the working tree.
    fn at_rev(&self) -> bool {
        self.remote || self.rev.is_some()
    }

    fn choose_rev(&mut self, rev: Option<String>, cx: &mut Context<Self>) {
        if self.rev == rev {
            return;
        }
        self.rev = rev;
        self.file = None;
        self.content = None;
        self.text = None;
        self.file_view = None;
        self.file_rows = None;
        self.content_generation += 1;
        self.refresh(cx);
        cx.notify();
    }

    /// What no chosen revision means: the default branch of a copy, or what
    /// is checked out.
    fn no_rev(&self) -> String {
        match self.remote {
            true => t!("default_branch"),
            false => t!("working_tree"),
        }
        .to_string()
    }

    /// Picks the branch or tag the files are shown at.
    fn rev_picker(&self, cx: &mut Context<Self>) -> DropdownButton {
        let view = cx.entity();
        let current = self.rev.clone();
        let shown = self
            .refs()
            .iter()
            .find(|r| Some(&r.full) == current.as_ref())
            .map_or_else(|| self.no_rev(), |r| r.name.clone());
        let refs: Vec<(String, String, bool)> = self
            .refs()
            .iter()
            .map(|r| (r.full.clone(), r.name.clone(), r.kind == RefKind::Tag))
            .collect();
        let none = self.no_rev();
        DropdownButton::new("remote-rev")
            .small()
            .button(
                clickable("remote-rev-button")
                    .icon(icon(Lucide::GitBranch))
                    .label(shown),
            )
            .dropdown_menu(move |mut menu, _, _| {
                let pick = |rev: Option<String>| {
                    let view = view.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        let rev = rev.clone();
                        view.update(cx, |this, cx| this.choose_rev(rev, cx));
                    }
                };
                menu = menu.item(
                    PopupMenuItem::new(none.clone())
                        .checked(current.is_none())
                        .on_click(pick(None)),
                );
                for tags in [false, true] {
                    menu = menu.separator();
                    for (full, name, _) in refs.iter().filter(|r| r.2 == tags) {
                        menu = menu.item(
                            PopupMenuItem::new(name.clone())
                                .checked(current.as_ref() == Some(full))
                                .on_click(pick(Some(full.clone()))),
                        );
                    }
                }
                menu
            })
    }

    pub(super) fn files(&self) -> &[PathBuf] {
        match self.state.as_ref().and_then(|state| state.files.as_ref()) {
            Some(Ok(files)) => files,
            _ => &[],
        }
    }

    /// Builds the explorer's tree unless it is there already. A large
    /// repository has too many files to sort them on every draw.
    pub(super) fn ensure_file_rows(&mut self) {
        if matches!(&self.file_rows, Some((as_list, _)) if *as_list == self.as_list) {
            return;
        }
        let paths: Vec<&Path> = self.files().iter().map(PathBuf::as_path).collect();
        let rows = Rc::new(self.tree_rows(List::Files, &paths));
        self.file_rows = Some((self.as_list, rows));
    }

    /// A click on a file: shows it, or hides it if it is shown.
    pub(super) fn choose_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.content = None;
        self.text = None;
        self.file_view = None;
        self.content_generation += 1;
        if self.file.as_ref() == Some(&path) {
            self.file = None;
            return cx.notify();
        }
        self.zoom = None;
        self.load_chosen(path, cx);
    }

    /// Reads the chosen file again; also how it is followed when it changes.
    pub(super) fn load_chosen(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.file = Some(path.clone());
        self.content_generation += 1;
        let generation = self.content_generation;
        let (git, repo, at_rev) = (self.git.clone(), self.path.clone(), self.at_rev());
        let rev = self.rev().to_owned();
        background(
            cx,
            move || match at_rev {
                true => viewer::load_blob(&git, &repo, &rev, &path),
                false => viewer::load_file(&git, &repo, &path),
            },
            move |this, content, cx| {
                if this.content_generation == generation {
                    this.show(content, cx);
                }
            },
        );
        cx.notify();
    }

    /// The read-only editor showing a text file. Needs the window, so it is
    /// made while drawing.
    pub(super) fn ensure_file_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(path), Some(Content::Source(text, _))) = (&self.file, &self.content) else {
            return;
        };
        let masked = self.hidden_file(path);
        if matches!(&self.file_view, Some((made, _)) if *made == masked) {
            return;
        }
        let language = path
            .extension()
            .map_or_else(String::new, |e| e.to_string_lossy().into_owned());
        let text = match masked {
            Some(rule) => redact::text(rule, text).into(),
            None => text.clone(),
        };
        let wrap = self.wrap;
        let state = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                .soft_wrap(wrap)
                .default_value(text)
        });
        self.file_view = Some((masked, state));
    }

    /// Name of the chosen file, and the way into its past.
    fn file_bar(&self, path: &Path, cx: &mut Context<Self>) -> Div {
        // Only what git already knows has a past.
        let new = self.changes().iter().any(|change| {
            change.path == path
                && [change.staged, change.unstaged]
                    .iter()
                    .any(|kind| matches!(kind, Some(Kind::Untracked | Kind::Added | Kind::Renamed)))
        });
        let (history, blame) = (path.to_path_buf(), path.to_path_buf());
        let hidden = self.hidden().is_some();
        let outlined = !hidden
            && !self.raw_markdown
            && matches!(
                self.content,
                Some(Content::Source(_, Some(Rendered::Markdown(_))))
            );
        h_flex()
            .gap_2()
            .children(outlined.then(|| self.outline_toggle(cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(path.display().to_string()),
            )
            .children(self.reveal_toggle(cx))
            .children(
                (!hidden && matches!(self.content, Some(Content::Source(_, Some(_))))).then(|| {
                    toggle(
                        "raw-markdown",
                        Lucide::Code,
                        t!("as_text").into(),
                        self.raw_markdown,
                    )
                    .xsmall()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.raw_markdown = !this.raw_markdown;
                        cx.notify();
                    }))
                }),
            )
            .children((!new).then(|| {
                clickable("explorer-history")
                    .xsmall()
                    .ghost()
                    .icon(icon(Lucide::RotateCcwClock))
                    .label(t!("file_history").to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.show_file_history(history.clone(), cx);
                    }))
            }))
            .children((!new).then(|| {
                clickable("explorer-blame")
                    .xsmall()
                    .ghost()
                    .icon(icon(Lucide::UserSearch))
                    .label("Blame")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let rev = this.rev.clone();
                        this.show_blame(blame.clone(), rev, cx);
                    }))
            }))
    }

    /// Which folders are checked out, and the way to change that.
    fn sparse_bar(&self, cx: &mut Context<Self>) -> Adaptive {
        let (small, large) = (self.bar(false, cx), self.bar(true, cx));
        Adaptive::new("explorer-bar", small, large)
    }

    /// The bar with labels on its buttons, or without.
    fn bar(&self, text: bool, cx: &mut Context<Self>) -> Div {
        if self.at_rev() {
            return h_flex()
                .gap_2()
                .child(self.rev_picker(cx))
                .child(div().flex_1())
                .child(self.view_toggle(text, cx));
        }
        let folders = self.sparse_folders();
        let note = folders.as_ref().map(|folders| {
            t!(
                "sparse_only",
                folders = folders
                    .iter()
                    // Patterns outside cone mode are written with slashes around.
                    .map(|folder| folder.trim_matches('/'))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
            .to_string()
        });
        let picker = self.rev_picker(cx);
        let sparse = clickable("sparse")
            .small()
            .icon(icon(Lucide::FolderTree))
            .tooltip(t!("sparse_checkout").to_string())
            .when(text, |button| {
                button.label(t!("sparse_checkout").to_string())
            })
            .off_if(self.busy)
            .on_click(cx.listener(|this, _, _, cx| this.open_sparse(cx)));
        h_flex()
            .gap_2()
            .child(picker)
            .child(sparse)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .children(note),
            )
            .child(self.view_toggle(text, cx))
    }

    pub(super) fn sparse_folders(&self) -> Option<Vec<String>> {
        self.state.as_ref()?.sparse.as_ref()?.as_ref().ok()?.clone()
    }

    pub(super) fn files_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self
            .file_rows
            .as_ref()
            .map(|(_, rows)| rows.clone())
            .unwrap_or_default();
        let list = uniform_list(
            "explorer",
            rows.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .filter_map(|position| Some((position, rows.get(position)?)))
                    .map(|(position, row)| match &row.node {
                        Node::Folder { path, open } => this
                            .folder_row(
                                ("explorer-folder", position),
                                (List::Files, path.clone()),
                                (row.depth, row.label.clone(), *open),
                                cx,
                            )
                            .into_any_element(),
                        Node::File(index) => {
                            let Some(path) = this.files().get(*index).cloned() else {
                                return div().into_any_element();
                            };
                            let chosen = this.file.as_ref() == Some(&path);
                            h_flex()
                                .id(("explorer-file", position))
                                .cursor_pointer()
                                .w_full()
                                .h(px(ROW))
                                .pl(super::render::indent(row.depth))
                                .rounded_md()
                                .when(chosen, |row| row.bg(cx.theme().accent))
                                .row_hover(chosen, cx)
                                .child(
                                    div()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(row.label.clone()),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.choose_file(path.clone(), cx);
                                }))
                                .into_any_element()
                        }
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1();
        let list = match self.files().is_empty() {
            true => nothing(Lucide::Files, t!("no_files")).into_any_element(),
            false => list.into_any_element(),
        };
        let detail = match &self.file {
            Some(path) => panel(cx)
                .gap_2()
                .child(self.file_bar(path, cx))
                .child(div().flex_1().min_h_0().child(self.viewer(cx))),
            None => panel(cx).child(nothing(Lucide::FileText, t!("pick_file"))),
        };
        let tree = panel(cx)
            .size_full()
            .gap_2()
            .child(self.sparse_bar(cx))
            .child(list);
        split(
            "files",
            Axis::Horizontal,
            LIST_WIDTH,
            Some(tree.into_any_element()),
            detail.size_full(),
            cx,
        )
        .into_any_element()
    }
}
