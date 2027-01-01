//! Choosing which folders and files are checked out.

use keel_git::SparseFile;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rust_i18n::t;

use super::render::indent;
use super::tree::{self, List, Node};
use super::{RepoView, background};
use crate::view::modal::{action, frame};
use crate::view::style::{RowHover as _, Tone, tone, waiting};

const ROW: f32 = 24.;

#[derive(Default)]
pub(super) struct Sparse {
    /// Every tracked file; `None` until git has listed them.
    files: Option<Result<Vec<SparseFile>, String>>,
    /// Of each folder, how many of its files are marked and how many it has.
    counts: HashMap<PathBuf, (usize, usize)>,
    /// The tree as shown; built again when a folder is opened or closed.
    rows: Rc<Vec<tree::Row>>,
}

/// The folders above `path`, without the root.
fn above(path: &Path) -> impl Iterator<Item = &Path> {
    path.ancestors()
        .skip(1)
        .filter(|folder| !folder.as_os_str().is_empty())
}

fn count(files: &[SparseFile]) -> HashMap<PathBuf, (usize, usize)> {
    let mut counts: HashMap<PathBuf, (usize, usize)> = HashMap::new();
    for SparseFile { path, wanted } in files {
        for folder in above(path) {
            let (marked, all) = counts.entry(folder.to_path_buf()).or_default();
            *marked += usize::from(*wanted);
            *all += 1;
        }
    }
    counts
}

/// A box that shows a dash while only some of what it stands for is marked.
fn tick(id: impl Into<ElementId>, marked: usize, all: usize) -> Checkbox {
    Checkbox::new(id)
        .cursor_pointer()
        .checked(marked > 0)
        .indeterminate(marked > 0 && marked < all)
}

impl RepoView {
    pub(in crate::view) fn open_sparse(&mut self, cx: &mut Context<Self>) {
        self.dialogs.sparse = Some(Sparse::default());
        self.closed.retain(|(list, _)| *list != List::Sparse);
        let (git, repo) = (self.git.clone(), self.path.clone());
        background(
            cx,
            move || git.sparse_files(&repo),
            |this, files, cx| {
                if let Some(sparse) = &mut this.dialogs.sparse {
                    sparse.counts = files.as_deref().map(count).unwrap_or_default();
                    sparse.files = Some(files);
                    this.sparse_rows();
                    cx.notify();
                }
            },
        );
        cx.notify();
    }

    /// Lays out the tree; its folders start closed.
    pub(super) fn sparse_rows(&mut self) {
        let Some(sparse) = &self.dialogs.sparse else {
            return;
        };
        let Some(Ok(files)) = &sparse.files else {
            return;
        };
        let paths: Vec<&Path> = files.iter().map(|file| file.path.as_path()).collect();
        let rows = tree::rows(&paths, false, &|path| {
            !self.closed.contains(&(List::Sparse, path.to_path_buf()))
        });
        if let Some(sparse) = &mut self.dialogs.sparse {
            sparse.rows = Rc::new(rows);
        }
    }

    /// Marks or unmarks the files `chosen` picks.
    fn mark(&mut self, wanted: bool, chosen: impl Fn(&Path) -> bool, cx: &mut Context<Self>) {
        if let Some(sparse) = &mut self.dialogs.sparse
            && let Some(Ok(files)) = &mut sparse.files
        {
            for file in files.iter_mut() {
                if chosen(&file.path) {
                    file.wanted = wanted;
                }
            }
            sparse.counts = count(files);
        }
        cx.notify();
    }

    fn apply_sparse(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(Ok(files)) = self.dialogs.sparse.take().and_then(|sparse| sparse.files) else {
            return;
        };
        self.act(
            cx,
            move |git, repo| git.set_sparse(repo, &files),
            |_, _, _| {},
        );
    }

    fn sparse_row(&self, position: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sparse = self.dialogs.sparse.as_ref()?;
        let row = sparse.rows.get(position)?;
        let line = h_flex()
            .id(("sparse", position))
            .w_full()
            .h(px(ROW))
            .gap_2()
            .pl(indent(row.depth))
            .rounded_md()
            .cursor_pointer()
            .whitespace_nowrap()
            .row_hover(false, cx);
        Some(match &row.node {
            Node::Folder { path, open } => {
                let (marked, all) = sparse.counts.get(path).copied().unwrap_or_default();
                let (folder, key) = (path.clone(), (List::Sparse, path.clone()));
                line.child(div().w(px(14.)).child(if *open { "▾" } else { "▸" }))
                    .child(
                        tick(("sparse-folder", position), marked, all).on_click(cx.listener(
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                // Some or none become all; all become none.
                                this.mark(marked < all, |path| path.starts_with(&folder), cx);
                            },
                        )),
                    )
                    .child(row.label.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.closed.remove(&key) {
                            this.closed.insert(key.clone());
                        }
                        this.sparse_rows();
                        cx.notify();
                    }))
                    .into_any_element()
            }
            Node::File(index) => {
                let listed = sparse.files.as_ref()?.as_ref().ok()?.get(*index)?;
                let (file, marked) = (listed.path.clone(), listed.wanted);
                line.child(div().w(px(14.)))
                    .child(tick(("sparse-file", position), usize::from(marked), 1))
                    .child(row.label.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mark(!marked, |path| path == file, cx);
                    }))
                    .into_any_element()
            }
        })
    }

    pub(super) fn sparse_dialog(&self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let Some(sparse) = &self.dialogs.sparse else {
            return dialog;
        };
        let mut marked = 0;
        let body = match &sparse.files {
            None => waiting(t!("loading_files"), cx).into_any_element(),
            Some(Err(error)) => div()
                .text_color(tone(Tone::Bad, cx))
                .child(error.clone())
                .into_any_element(),
            Some(Ok(files)) => {
                marked = files.iter().filter(|file| file.wanted).count();
                let all = files.len();
                v_flex()
                    .gap_2()
                    .child(
                        tick("sparse-all", marked, all)
                            .label(t!("sparse_all", n = marked, all = all).to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.mark(marked < all, |_| true, cx);
                            })),
                    )
                    .child(
                        uniform_list(
                            "sparse-tree",
                            sparse.rows.len(),
                            cx.processor(|this, range: Range<usize>, _, cx| {
                                range
                                    .filter_map(|position| this.sparse_row(position, cx))
                                    .collect()
                            }),
                        )
                        .h(px(360.)),
                    )
                    .into_any_element()
            }
        };
        let body = v_flex()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .when(sparse.files.is_some(), |hint| {
                        hint.child(t!("sparse_hint").to_string())
                    }),
            )
            .child(body);
        let leave = |this: &mut Self, cx: &mut Context<Self>| {
            this.dialogs.sparse = None;
            cx.notify();
        };
        let actions = vec![
            action(
                Button::new("sparse-no").label(t!("cancel").to_string()),
                false,
                move |this, _, cx| leave(this, cx),
                cx,
            ),
            action(
                Button::new("sparse-yes")
                    .primary()
                    .label(t!("apply").to_string()),
                marked == 0 || self.busy,
                |this: &mut Self, _, cx| this.apply_sparse(cx),
                cx,
            ),
        ];
        let title = t!("sparse_title").to_string();
        frame(dialog, title, body, actions, leave, cx).w(px(520.))
    }
}
