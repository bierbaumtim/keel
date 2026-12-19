//! All files of the working tree, and the chosen one as it is.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::EditorState;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use keel_git::Kind;
use rust_i18n::t;

use super::render::LIST_WIDTH;
use super::tree::{List, Node};
use super::{Content, Rendered, RepoView, background, viewer};
use crate::view::style::RowHover as _;
use crate::view::style::toggle;
use crate::view::style::{Lucide, icon, nothing, panel, split};

const ROW: f32 = 24.;

impl RepoView {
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
        let (git, repo) = (self.git.clone(), self.path.clone());
        background(
            cx,
            move || viewer::load_file(&git, &repo, &path),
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
        if self.file_view.is_some() {
            return;
        }
        let (Some(path), Some(Content::Source(text, _))) = (&self.file, &self.content) else {
            return;
        };
        let language = path
            .extension()
            .map_or_else(String::new, |e| e.to_string_lossy().into_owned());
        let text = text.clone();
        self.file_view = Some(cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                .soft_wrap(false)
                .default_value(text)
        }));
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
        let outlined = !self.raw_markdown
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
            .children(
                matches!(self.content, Some(Content::Source(_, Some(_)))).then(|| {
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
                Button::new("explorer-history")
                    .cursor_pointer()
                    .xsmall()
                    .ghost()
                    .icon(icon(Lucide::RotateCcwClock))
                    .label(t!("file_history").to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.show_file_history(history.clone(), cx);
                    }))
            }))
            .children((!new).then(|| {
                Button::new("explorer-blame")
                    .cursor_pointer()
                    .xsmall()
                    .ghost()
                    .icon(icon(Lucide::UserSearch))
                    .label("Blame")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.show_blame(blame.clone(), None, cx);
                    }))
            }))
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
            None => panel(cx).child(self.note(t!("pick_file").into(), cx)),
        };
        let tree = panel(cx)
            .size_full()
            .gap_2()
            .child(h_flex().justify_end().child(self.view_toggle(cx)))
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
