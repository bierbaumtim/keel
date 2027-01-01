//! Worktrees, submodules, and what one file went through: history and blame.

use crate::redact;
use crate::view::bar::{ActionBar, Btn, click};
use crate::view::style::RowHover as _;
use crate::view::style::clickable;
use crate::view::style::{Lucide, icon};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use keel_git::{Action, Area, BlameLine, Change, Commit, Submodule, SubmoduleState, Worktree};
use rust_i18n::t;

use super::history::{Page, Purpose, date, tag_chip};
use super::render::{LIST_WIDTH, letter};
use super::{Confirm, Content, RepoView, Source, background};
use crate::view::style::{Tone, kind_color, nothing, panel, split, tone, waiting};

/// Commits of one file read at once.
// shortcut: no "load more" for a file's history, add paging if 500 are too few.
const HISTORY: usize = 500;
const BLAME_ROW: f32 = 20.;

/// What the tab asks of the window, which owns tabs and the repository list.
pub enum Request {
    OpenWorktree {
        path: PathBuf,
        main: PathBuf,
    },
    OpenSubmodule(PathBuf),
    /// Whether the worktree may be removed; its tab may hold unsaved text.
    RemoveWorktree(PathBuf),
    RemovedWorktree(PathBuf),
}

impl EventEmitter<Request> for RepoView {}

pub enum Shown {
    Blame(Option<Result<Rc<Vec<BlameLine>>, String>>),
    History {
        commits: Option<Result<Vec<(Commit, Change)>, String>>,
        chosen: Option<usize>,
    },
}

/// A file looked at from the past; takes the place of the page.
pub struct Inspect {
    pub path: PathBuf,
    pub shown: Shown,
    /// The blame looks past the commits the repository lists for that.
    ignoring: bool,
    /// The working tree file to go back to.
    pub(super) back: Option<(PathBuf, Area)>,
}

/// How a page remembers the chosen folder.
fn key(path: &Path) -> String {
    path.display().to_string()
}

impl RepoView {
    pub(super) fn worktrees(&self) -> &[Worktree] {
        match self.state.as_ref().map(|state| &state.worktrees) {
            Some(Ok(list)) => list,
            _ => &[],
        }
    }

    pub(super) fn submodules(&self) -> &[Submodule] {
        match self.state.as_ref().map(|state| &state.submodules) {
            Some(Ok(list)) => list,
            _ => &[],
        }
    }

    pub(super) fn remove_worktree(&mut self, path: PathBuf, force: bool, cx: &mut Context<Self>) {
        let (again, gone) = (path.clone(), path.clone());
        self.act(
            cx,
            move |git, repo| git.remove_worktree(repo, &path, force),
            move |this, succeeded, cx| {
                if succeeded {
                    cx.emit(Request::RemovedWorktree(gone));
                } else if !force {
                    // Git refuses with changes or a lock; offer to insist.
                    this.dialogs.confirm = Some(Confirm::RemoveWorktree(again, true));
                }
            },
        );
    }

    /// The window found nothing speaking against the removal.
    pub fn confirm_removal(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.dialogs.confirm = Some(Confirm::RemoveWorktree(path, false));
        cx.notify();
    }

    fn take_over(&mut self, path: PathBuf, shown: Shown) {
        let back = match self.dialogs.inspect.take() {
            Some(old) => old.back,
            None => self.shown.selected.take(),
        };
        self.shown.selected = None;
        self.shown.content = None;
        self.shown.text = None;
        self.shown.generation += 1;
        self.dialogs.inspect = Some(Inspect {
            path,
            shown,
            back,
            ignoring: false,
        });
    }

    pub(super) fn close_inspect(&mut self, cx: &mut Context<Self>) {
        let Some(inspect) = self.dialogs.inspect.take() else {
            return;
        };
        self.shown.content = None;
        self.shown.text = None;
        self.shown.generation += 1;
        if let Some(path) = self.file.clone() {
            self.load_chosen(path, cx);
        } else if let Some((path, area)) = inspect.back {
            self.select(path, area, cx);
        } else if let Some(index) = self.history.opened.as_mut().and_then(|o| o.file.take()) {
            self.open_file(index, cx);
        }
        cx.notify();
    }

    pub(super) fn show_blame(
        &mut self,
        path: PathBuf,
        revision: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.take_over(path.clone(), Shown::Blame(None));
        let (git, repo, file) = (self.git.clone(), self.path.clone(), path.clone());
        background(
            cx,
            move || git.blame(&repo, &file, revision.as_deref()),
            move |this, result, cx| {
                if let Some(inspect) = &mut this.dialogs.inspect
                    && inspect.path == path
                    && matches!(inspect.shown, Shown::Blame(None))
                {
                    inspect.ignoring = result.as_ref().is_ok_and(|(_, ignoring)| *ignoring);
                    inspect.shown = Shown::Blame(Some(result.map(|(lines, _)| Rc::new(lines))));
                    cx.notify();
                }
            },
        );
        cx.notify();
    }

    pub(super) fn show_file_history(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.take_over(
            path.clone(),
            Shown::History {
                commits: None,
                chosen: None,
            },
        );
        let (git, repo, file) = (self.git.clone(), self.path.clone(), path.clone());
        // A remote repository shows the past of the branch chosen in the explorer.
        let rev = self.rev.clone();
        background(
            cx,
            move || git.file_history(&repo, &file, rev.as_deref(), HISTORY),
            move |this, result, cx| {
                if let Some(inspect) = &mut this.dialogs.inspect
                    && inspect.path == path
                    && let Shown::History { commits, .. } = &mut inspect.shown
                {
                    let any = result.as_ref().is_ok_and(|list| !list.is_empty());
                    *commits = Some(result);
                    if any {
                        this.choose_revision(0, cx);
                    }
                    cx.notify();
                }
            },
        );
        cx.notify();
    }

    pub(super) fn choose_revision(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(Inspect {
            shown: Shown::History { commits, chosen },
            ..
        }) = &mut self.dialogs.inspect
        else {
            return;
        };
        let Some((commit, change)) = commits
            .as_ref()
            .and_then(|list| list.as_ref().ok())
            .and_then(|list| list.get(index))
            .cloned()
        else {
            return;
        };
        // A second click hides the revision again.
        if *chosen == Some(index) {
            *chosen = None;
            self.shown.content = None;
            self.shown.text = None;
            self.shown.generation += 1;
            return cx.notify();
        }
        *chosen = Some(index);
        self.shown.content = None;
        self.shown.text = None;
        let source = Source::Revision {
            base: commit.parents.first().cloned(),
            rev: commit.oid,
        };
        self.load(change, source, cx);
    }

    pub(super) fn inspect_page(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let inspect = self.dialogs.inspect.as_ref()?;
        let title = match inspect.shown {
            Shown::Blame(_) => t!("blame_of", file = inspect.path.display().to_string()),
            Shown::History { .. } => t!("history_of", file = inspect.path.display().to_string()),
        };
        let head = h_flex()
            .gap_2()
            .child(div().flex_1().min_w_0().child(title.to_string()))
            .children(inspect.ignoring.then(|| {
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t!("blame_ignoring", file = keel_git::IGNORED_REVS).to_string())
            }))
            .children(self.reveal_toggle(cx))
            .children(
                (self.hidden().is_none()
                    && matches!(self.shown.content, Some(Content::Text(_, Some(_)))))
                .then(|| self.preview_toggle(cx).small()),
            )
            .child(
                clickable("close-inspect")
                    .icon(icon(Lucide::X))
                    .small()
                    .label(t!("close").to_string())
                    .on_click(cx.listener(|this, _, _, cx| this.close_inspect(cx))),
            );
        let body = match &inspect.shown {
            Shown::Blame(None) => waiting(t!("loading_blame"), cx).into_any_element(),
            Shown::History { commits: None, .. } => {
                waiting(t!("loading_file_history"), cx).into_any_element()
            }
            Shown::Blame(Some(Err(error))) => self.note(error.clone(), cx),
            Shown::History {
                commits: Some(Err(error)),
                ..
            } => self.note(error.clone(), cx),
            Shown::Blame(Some(Ok(lines))) if lines.is_empty() => {
                nothing(Lucide::UserSearch, t!("no_blame")).into_any_element()
            }
            Shown::History {
                commits: Some(Ok(commits)),
                ..
            } if commits.is_empty() => {
                nothing(Lucide::RotateCcwClock, t!("no_file_history")).into_any_element()
            }
            Shown::Blame(Some(Ok(lines))) => self.blame_list(lines.clone(), cx),
            Shown::History {
                commits: Some(Ok(commits)),
                chosen,
            } => {
                let rows = commits.iter().enumerate().map(|(index, (commit, change))| {
                    v_flex()
                        .id(("file-commit", index))
                        .cursor_pointer()
                        .px_1()
                        .py_1()
                        .rounded_md()
                        .when(*chosen == Some(index), |row| row.bg(cx.theme().accent))
                        .row_hover(*chosen == Some(index), cx)
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    div()
                                        .text_color(kind_color(change.staged, cx))
                                        .child(letter(change.staged)),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(commit.subject.clone()),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!(
                                    "{} · {} · {}",
                                    commit.oid.get(..8).unwrap_or(&commit.oid),
                                    commit.author,
                                    date(commit.time)
                                )),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.choose_revision(index, cx);
                        }))
                });
                let commits = v_flex()
                    .id("file-commits")
                    .size_full()
                    .overflow_y_scroll()
                    .children(rows.collect::<Vec<_>>());
                split(
                    "file-history",
                    Axis::Horizontal,
                    LIST_WIDTH,
                    Some(commits.into_any_element()),
                    div().size_full().child(self.viewer(cx)),
                    cx,
                )
                .into_any_element()
            }
        };
        Some(
            panel(cx)
                .size_full()
                .gap_2()
                .child(head)
                .child(div().flex_1().min_h_0().child(body))
                .into_any_element(),
        )
    }

    fn blame_list(&self, lines: Rc<Vec<BlameLine>>, cx: &mut Context<Self>) -> AnyElement {
        let count = lines.len();
        let hidden = self.hidden();
        uniform_list(
            "blame",
            count,
            cx.processor(move |_, range: Range<usize>, _, cx| {
                range
                    .filter_map(|index| Some((index, lines.get(index)?)))
                    .map(|(index, line)| {
                        // Named once at the top of a block of the same commit.
                        let first = index
                            .checked_sub(1)
                            .and_then(|before| lines.get(before))
                            .is_none_or(|before| before.oid != line.oid);
                        let origin = match (&line.oid, first) {
                            (_, false) => String::new(),
                            (None, true) => t!("not_committed").into(),
                            (Some(oid), true) => format!(
                                "{}  {}  {}",
                                oid.get(..8).unwrap_or(oid),
                                date(line.time),
                                line.author
                            ),
                        };
                        let (oid, summary) = (line.oid.clone(), line.summary.clone());
                        h_flex()
                            .id(("blame-line", index))
                            .cursor_pointer()
                            .w_full()
                            .row_hover(false, cx)
                            .h(px(BLAME_ROW))
                            .gap_2()
                            .whitespace_nowrap()
                            .child(
                                div()
                                    .w(px(300.))
                                    .flex_shrink_0()
                                    .overflow_hidden()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(origin),
                            )
                            .child(
                                div()
                                    .w(px(48.))
                                    .flex_shrink_0()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!("{}", index + 1)),
                            )
                            .child(match hidden {
                                Some(rule) => redact::line(rule, &line.text),
                                None => line.text.clone(),
                            })
                            .when(line.oid.is_none(), |row| {
                                row.text_color(tone(Tone::Good, cx))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(oid) = oid.clone() {
                                    this.show_page(Page::History, cx);
                                    this.open_commit(oid, summary.clone(), cx);
                                }
                            }))
                    })
                    .collect()
            }),
        )
        .size_full()
        .font_family(cx.theme().mono_font_family.clone())
        .text_sm()
        .into_any_element()
    }

    /// A new worktree, what can be done with the chosen one, and the cleanup.
    fn worktree_bar(&self, cx: &mut Context<Self>) -> ActionBar {
        let list = self.worktrees();
        let mut bar = ActionBar::new("worktree-actions").button(self.act_btn(
            "new-worktree",
            Lucide::Plus,
            t!("new_worktree"),
            click(cx, |this, window, cx| {
                this.ask(Purpose::Worktree, window, cx);
            }),
        ));
        let chosen = self.chosen(Page::Worktrees);
        let here = keel_git::normalize(&self.path);
        if let Some(tree) = list.iter().find(|tree| Some(&*key(&tree.path)) == chosen)
            && let Some(main) = list.first().map(|tree| tree.path.clone())
        {
            let current = tree.path == here;
            let (open, locked, removed) = (tree.path.clone(), tree.path.clone(), tree.path.clone());
            let is_locked = tree.locked.is_some();
            // The main worktree has nothing to offer where it is open.
            if !(tree.main && (current || tree.prunable)) {
                bar = bar.divider();
            }
            if !current && !tree.prunable {
                bar = bar.button(
                    self.act_btn(
                        "open-tree",
                        Lucide::FolderOpen,
                        t!("open"),
                        click(cx, move |_, _, cx| {
                            cx.emit(Request::OpenWorktree {
                                path: open.clone(),
                                main: main.clone(),
                            });
                        }),
                    )
                    .primary(),
                );
            }
            if !tree.main {
                let label = if is_locked { t!("unlock") } else { t!("lock") };
                bar = bar.button(self.act_btn(
                    "lock-tree",
                    Lucide::Lock,
                    label,
                    click(cx, move |this, _, cx| {
                        let path = locked.clone();
                        this.act(
                            cx,
                            move |git, repo| git.lock_worktree(repo, &path, !is_locked),
                            |_, _, _| {},
                        );
                    }),
                ));
            }
            if !tree.main && !current && !tree.prunable {
                bar = bar.button(self.act_btn(
                    "remove-tree",
                    Lucide::Trash,
                    t!("delete"),
                    click(cx, move |_, _, cx| {
                        cx.emit(Request::RemoveWorktree(removed.clone()));
                    }),
                ));
            }
        }
        bar.spacer().button(
            self.act_btn(
                "prune-worktrees",
                Lucide::BrushCleaning,
                t!("prune_worktrees"),
                click(cx, |this, _, cx| {
                    this.act(cx, |git, repo| git.prune_worktrees(repo), |_, _, _| {});
                }),
            )
            .ghost()
            .disabled(self.busy || !list.iter().any(|tree| tree.prunable)),
        )
    }

    pub(super) fn worktrees_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let here = keel_git::normalize(&self.path);
        let rows = self.worktrees().iter().enumerate().map(|(index, tree)| {
            let branch = tree
                .branch
                .clone()
                .unwrap_or_else(|| format!("({})", tree.head.get(..8).unwrap_or(&tree.head)));
            let marks = [
                (tree.main, t!("worktree_main"), Tone::Info),
                (tree.path == here, t!("worktree_current"), Tone::Good),
                (tree.locked.is_some(), t!("worktree_locked"), Tone::Warn),
                (tree.prunable, t!("worktree_missing"), Tone::Bad),
            ]
            .into_iter()
            .filter(|(on, ..)| *on)
            .map(|(_, text, shade)| tag_chip(text.to_string(), shade, cx))
            .collect();
            let path = key(&tree.path);
            let chosen = self.chosen(Page::Worktrees) == Some(&*path);
            let line = div()
                .text_color(cx.theme().muted_foreground)
                .child(path.clone());
            self.item_row(("worktree", index), chosen, branch, marks, line, cx)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pick_row(Page::Worktrees, path.clone(), cx);
                }))
        });
        let rows = rows.collect::<Vec<_>>();
        panel(cx)
            .size_full()
            .gap_2()
            .child(self.worktree_bar(cx))
            .child(
                v_flex()
                    .id("worktrees")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }

    /// The update of all, and the way into the chosen one.
    fn submodule_bar(&self, cx: &mut Context<Self>) -> ActionBar {
        let list = self.submodules();
        let bar = ActionBar::new("submodule-actions").button(
            self.act_btn(
                "update-submodules",
                Lucide::RefreshCw,
                t!("update_submodules"),
                click(cx, |this, _, cx| this.run(Action::UpdateSubmodules, cx)),
            )
            .disabled(self.busy || list.is_empty()),
        );
        let chosen = self.chosen(Page::Submodules);
        let module = list
            .iter()
            .filter(|module| module.state != SubmoduleState::Missing)
            .find(|module| Some(&*key(&module.path)) == chosen);
        let Some(module) = module else {
            return bar;
        };
        let path = self.path.join(&module.path);
        bar.divider().button(
            Btn::new(
                "open-module",
                click(cx, move |_, _, cx| {
                    cx.emit(Request::OpenSubmodule(path.clone()));
                }),
            )
            .icon(icon(Lucide::FolderOpen))
            .text(t!("open_as_repo")),
        )
    }

    pub(super) fn submodules_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.submodules().iter().enumerate().map(|(index, module)| {
            let (state, shade) = match module.state {
                SubmoduleState::Missing => (t!("submodule_missing"), Tone::Bad),
                SubmoduleState::Changed => (t!("submodule_changed"), Tone::Warn),
                SubmoduleState::Clean => (t!("submodule_clean"), Tone::Good),
            };
            let path = key(&module.path);
            let chosen = self.chosen(Page::Submodules) == Some(&*path);
            let line = div().text_color(tone(shade, cx)).child(state.to_string());
            self.item_row(("submodule", index), chosen, path.clone(), vec![], line, cx)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pick_row(Page::Submodules, path.clone(), cx);
                }))
        });
        let rows = rows.collect::<Vec<_>>();
        let rows = match rows.is_empty() {
            true => nothing(Lucide::Package, t!("no_submodules")).into_any_element(),
            false => v_flex()
                .id("submodules")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(rows)
                .into_any_element(),
        };
        panel(cx)
            .size_full()
            .gap_2()
            .child(self.submodule_bar(cx))
            .child(rows)
            .into_any_element()
    }
}
