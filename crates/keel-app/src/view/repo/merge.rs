//! Merging, rebasing, cherry-picking and their conflicts.

use crate::redact;
use crate::view::style::OffIf as _;
use crate::view::style::RowHover as _;
use crate::view::style::clickable;
use crate::view::style::{Lucide, icon};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::view::modal::{action, frame};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use keel_git::{
    Area, Choice, Kind, MergeMode, Operation, Part, Preview, Proceed, RebaseAction, RebaseStep,
    Saved, has_conflict_markers, parse_conflicts, resolve,
};
use rust_i18n::t;

use super::history::{Kept, Page};
use super::render::{indent, letter};
use super::tree::{List, Node};
use super::viewer::Source;
use super::{Confirm, Content, RepoView, background};
use crate::view::style::{kind_color, split, toggle, waiting};

pub struct MergeDialog {
    other: String,
    title: String,
    pub mode: MergeMode,
    pub preview: Option<Result<Preview, String>>,
    /// The file whose diff is shown.
    file: Option<usize>,
    /// The viewer of the page behind, which the dialog borrows.
    back: Kept,
}

pub struct Rebase {
    base: Option<String>,
    pub steps: Vec<RebaseStep>,
    /// Message fields, by commit.
    pub messages: HashMap<String, Entity<TextareaState>>,
}

/// The conflict blocks of the selected file and what was chosen for them.
pub struct Conflict {
    path: PathBuf,
    disk: Vec<u8>,
    pub parts: Vec<Part>,
    pub choices: Vec<Option<Choice>>,
    /// The view in pieces of bounded height, so that only shown ones are built.
    items: Rc<Vec<Piece>>,
    list: ListState,
}

/// Lines of one side drawn at once.
const CHUNK: usize = 100;

enum Piece {
    /// What surrounds the conflicts.
    Text(Vec<SharedString>),
    /// The buttons of a conflict.
    Head(usize),
    Sides(usize, Vec<SharedString>, Vec<SharedString>),
}

fn lines(text: &[u8]) -> Vec<SharedString> {
    String::from_utf8_lossy(text)
        .lines()
        .map(|line| line.to_owned().into())
        .collect()
}

fn pieces(parts: &[Part]) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut block = 0;
    for part in parts {
        match part {
            Part::Text(text) => {
                let mut shown = lines(text);
                if shown.len() > 7 {
                    let end = shown.split_off(shown.len() - 3);
                    shown.truncate(3);
                    shown.push("...".into());
                    shown.extend(end);
                }
                pieces.push(Piece::Text(shown));
            }
            Part::Conflict {
                current, incoming, ..
            } => {
                pieces.push(Piece::Head(block));
                let (mine, theirs) = (lines(current), lines(incoming));
                let count = mine.len().max(theirs.len()).div_ceil(CHUNK).max(1);
                let chunk = |side: &[SharedString], at: usize| {
                    side.chunks(CHUNK)
                        .nth(at)
                        .map_or_else(Vec::new, <[_]>::to_vec)
                };
                for at in 0..count {
                    pieces.push(Piece::Sides(block, chunk(&mine, at), chunk(&theirs, at)));
                }
                block += 1;
            }
        }
    }
    pieces
}

/// A row of the rebase list on its way.
#[derive(Clone)]
struct Dragged(usize, SharedString);

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .rounded_md()
            .bg(cx.theme().accent)
            .child(self.1.clone())
    }
}

const ACTIONS: [(RebaseAction, &str); 6] = [
    (RebaseAction::Pick, "pick"),
    (RebaseAction::Reword, "reword"),
    (RebaseAction::Edit, "edit"),
    (RebaseAction::Squash, "squash"),
    (RebaseAction::Fixup, "fixup"),
    (RebaseAction::Drop, "drop"),
];

fn operation_name(operation: Operation) -> &'static str {
    match operation {
        Operation::Merge => "Merge",
        Operation::Rebase => "Rebase",
        Operation::CherryPick => "Cherry-Pick",
        Operation::Revert => "Revert",
    }
}

impl RepoView {
    fn operation(&self) -> Option<Operation> {
        self.state.as_ref()?.snapshot.as_ref().ok()?.operation
    }

    #[cfg(test)]
    pub(super) fn operation_under_way(&self) -> bool {
        self.operation().is_some()
    }

    fn labels_of_sides(&self) -> (String, String) {
        self.state
            .as_ref()
            .and_then(|state| state.sides.clone())
            .unwrap_or_else(|| ("Current".into(), "Incoming".into()))
    }

    pub(super) fn conflicted(&self, path: &PathBuf) -> bool {
        self.change(path, Area::Unstaged)
            .is_some_and(|change| change.unstaged == Some(Kind::Conflicted))
    }

    /// Runs a step that may stop at a conflict; then the changes are shown.
    pub(super) fn may_conflict(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&keel_git::Git, &PathBuf) -> Result<String, String> + Send + 'static,
    ) {
        self.act(cx, work, |this, succeeded, cx| {
            if succeeded {
                this.announce(true, cx);
            } else {
                this.show_page(Page::Changes, cx);
            }
        });
    }

    /// Takes the conflict blocks from the file just read, keeping the choices
    /// if it is still the same.
    pub(super) fn follow_conflict(&mut self) {
        let fresh = self.versions.as_ref().and_then(|(path, versions)| {
            if !self.conflicted(path) {
                return None;
            }
            let parts = parse_conflicts(&versions.disk)?;
            Some((path.clone(), versions.disk.clone(), parts))
        });
        match fresh {
            Some((path, disk, parts)) => {
                let same = self
                    .conflict
                    .as_ref()
                    .is_some_and(|old| old.path == path && old.disk == disk);
                if !same {
                    let count = parts
                        .iter()
                        .filter(|part| matches!(part, Part::Conflict { .. }))
                        .count();
                    let items = Rc::new(pieces(&parts));
                    let list = ListState::new(items.len(), ListAlignment::Top, px(200.));
                    self.conflict = Some(Conflict {
                        path,
                        disk,
                        items,
                        list,
                        parts,
                        choices: vec![None; count],
                    });
                }
            }
            None => self.conflict = None,
        }
    }

    pub(super) fn choose(&mut self, block: usize, choice: Option<Choice>, cx: &mut Context<Self>) {
        if let Some(slot) = self
            .conflict
            .as_mut()
            .and_then(|conflict| conflict.choices.get_mut(block))
        {
            *slot = choice;
            cx.notify();
        }
    }

    /// Writes the chosen sides and marks the file resolved.
    pub(super) fn resolve_file(&mut self, cx: &mut Context<Self>) {
        let Some(conflict) = &self.conflict else {
            return;
        };
        let path = conflict.path.clone();
        let Some(change) = self.change(&path, Area::Unstaged) else {
            return;
        };
        let content = resolve(&conflict.parts, &conflict.choices);
        match self
            .git
            .save_file(&self.path, &path, &conflict.disk, &content, false)
        {
            Ok(Saved::Written) => self.stage(vec![change], cx),
            Ok(Saved::ChangedOnDisk) => {
                self.output = t!("changed_meanwhile").into();
                self.refresh(cx);
            }
            Err(error) => self.output = error,
        }
        cx.notify();
    }

    pub(super) fn open_merge(&mut self, other: String, title: String, cx: &mut Context<Self>) {
        let mut back = Kept::default();
        self.swap_viewer(&mut back);
        self.merge = Some(MergeDialog {
            other: other.clone(),
            title,
            mode: MergeMode::Ff,
            preview: None,
            file: None,
            back,
        });
        let (git, repo, wanted) = (self.git.clone(), self.path.clone(), other.clone());
        background(
            cx,
            move || git.merge_preview(&repo, &other),
            move |this, preview, cx| {
                if let Some(dialog) = &mut this.merge
                    && dialog.other == wanted
                {
                    let any = preview
                        .as_ref()
                        .is_ok_and(|p| !p.commits.is_empty() && !p.files.is_empty());
                    dialog.preview = Some(preview);
                    if any {
                        this.show_merge_file(0, cx);
                    }
                    cx.notify();
                }
            },
        );
        cx.notify();
    }

    /// The file whose diff the merge dialog shows.
    pub(super) fn merge_path(&self) -> Option<PathBuf> {
        let dialog = self.merge.as_ref()?;
        let preview = dialog.preview.as_ref()?.as_ref().ok()?;
        Some(preview.files.get(dialog.file?)?.path.clone())
    }

    /// Shows what the merge brings to one file.
    pub(super) fn show_merge_file(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.merge else {
            return;
        };
        let Some(Ok(preview)) = &dialog.preview else {
            return;
        };
        let Some(change) = preview.files.get(index).cloned() else {
            return;
        };
        let source = Source::Revision {
            base: Some(preview.base.clone()),
            rev: dialog.other.clone(),
        };
        if dialog.file != Some(index) {
            dialog.file = Some(index);
            self.svg_as_text = false;
            self.zoom = None;
            self.content = None;
            self.text = None;
        }
        self.load(change, source, cx);
    }

    /// Exchanges what the viewer shows; the list behind stays where it is.
    fn swap_viewer(&mut self, kept: &mut Kept) {
        let scroll = self.scroll.clone();
        self.swap_kept(kept);
        self.scroll = scroll;
        // Drops an answer still on its way.
        self.content_generation += 1;
    }

    /// Closes the merge dialog and gives the page its viewer back.
    pub(super) fn close_merge(&mut self, cx: &mut Context<Self>) -> Option<MergeDialog> {
        let mut dialog = self.merge.take()?;
        self.swap_viewer(&mut dialog.back);
        self.resume_page(cx);
        self.refresh(cx);
        Some(dialog)
    }

    pub(super) fn run_merge(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.close_merge(cx) else {
            return;
        };
        self.may_conflict(cx, move |git, repo| {
            git.merge(repo, &dialog.other, dialog.mode)
        });
        cx.notify();
    }

    /// Lists the commits from `from` up to HEAD to be rearranged.
    pub(super) fn open_rebase(&mut self, from: String, cx: &mut Context<Self>) {
        let (git, repo) = (self.git.clone(), self.path.clone());
        background(
            cx,
            move || git.rebase_steps(&repo, &from),
            |this, result, cx| {
                match result {
                    Ok((base, steps)) => {
                        this.rebase = Some(Rebase {
                            base,
                            steps,
                            messages: HashMap::new(),
                        });
                    }
                    Err(error) => this.output = error,
                }
                cx.notify();
            },
        );
    }

    pub(super) fn set_action(
        &mut self,
        index: usize,
        action: RebaseAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rebase) = &mut self.rebase else {
            return;
        };
        let Some(step) = rebase.steps.get_mut(index) else {
            return;
        };
        step.action = action;
        let oid = step.oid.clone();
        let wants = matches!(action, RebaseAction::Reword | RebaseAction::Squash);
        if wants && !rebase.messages.contains_key(&oid) {
            // Rewording starts from the old message; an empty field for a
            // squash keeps what git combines.
            let text = match action {
                RebaseAction::Reword => self.git.message(&self.path, &oid).unwrap_or_default(),
                _ => String::new(),
            };
            let field = cx.new(|cx| {
                let mut field = TextareaState::new(window, cx);
                field.set_value(text, window, cx);
                field
            });
            rebase.messages.insert(oid, field);
        }
        cx.notify();
    }

    pub(super) fn move_step(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if let Some(rebase) = &mut self.rebase
            && from < rebase.steps.len()
            && to < rebase.steps.len()
        {
            let step = rebase.steps.remove(from);
            rebase.steps.insert(to, step);
            cx.notify();
        }
    }

    pub(super) fn run_rebase(&mut self, cx: &mut Context<Self>) {
        let Some(rebase) = &self.rebase else { return };
        let mut steps = rebase.steps.clone();
        for step in &mut steps {
            step.message = rebase
                .messages
                .get(&step.oid)
                .filter(|_| matches!(step.action, RebaseAction::Reword | RebaseAction::Squash))
                .map(|field| field.read(cx).value().trim().to_owned())
                .filter(|text| !text.is_empty());
        }
        let base = rebase.base.clone();
        self.rebase = None;
        self.may_conflict(cx, move |git, repo| {
            git.rebase_interactive(repo, base.as_deref(), &steps)
        });
        cx.notify();
    }

    /// Goes on; what stands in the commit field is what gets committed.
    pub(super) fn continue_operation(
        &mut self,
        operation: Operation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let message = self.message.read(cx).value();
        if operation != Operation::Rebase && !message.trim().is_empty() {
            // Committing concludes a merge, cherry-pick or revert.
            return self.commit(window, cx);
        }
        self.may_conflict(cx, move |git, repo| {
            git.proceed(repo, operation, Proceed::Continue)
        });
    }

    fn squash_bar(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.state.as_ref()?.squash {
            return None;
        }
        Some(
            h_flex()
                .gap_2()
                .p_2()
                .rounded_xl()
                .border_1()
                .border_color(cx.theme().warning)
                .bg(cx.theme().background)
                .child(div().flex_1().child(t!("squash_pending").to_string()))
                .child(
                    clickable("abort-squash")
                        .icon(icon(Lucide::X))
                        .small()
                        .danger()
                        .label(t!("abort").to_string())
                        .off_if(self.busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirm = Some(Confirm::AbortSquash);
                            cx.notify();
                        })),
                ),
        )
    }

    /// After a pull whose stash did not restore cleanly: git keeps the stash
    /// as a copy, to be deleted once the conflicts are settled.
    fn stash_left_bar(&self, cx: &mut Context<Self>) -> Option<Div> {
        let before = self.stashed_before.as_ref()?;
        let conflicted = |change: &keel_git::Change| change.unstaged == Some(Kind::Conflicted);
        if self.changes().iter().any(conflicted) {
            return None;
        }
        let stash = self
            .stash_list()
            .iter()
            .find(|stash| stash.message == "autostash" && !before.contains(&stash.oid))?
            .clone();
        Some(
            h_flex()
                .gap_2()
                .p_2()
                .rounded_xl()
                .border_1()
                .border_color(cx.theme().warning)
                .bg(cx.theme().background)
                .child(div().flex_1().child(t!("stash_left").to_string()))
                .child(
                    clickable("drop-autostash")
                        .icon(icon(Lucide::X))
                        .small()
                        .label(t!("delete_stash").to_string())
                        .off_if(self.busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.confirm = Some(Confirm::DropStash(stash.clone()));
                            cx.notify();
                        })),
                ),
        )
    }

    /// Says what is under way, and how to get on.
    pub(super) fn operation_bar(&self, cx: &mut Context<Self>) -> Option<Div> {
        let Some(operation) = self.operation() else {
            return self.squash_bar(cx).or_else(|| self.stash_left_bar(cx));
        };
        let conflicts = self
            .changes()
            .iter()
            .filter(|change| change.unstaged == Some(Kind::Conflicted))
            .count();
        let (current, incoming) = self.labels_of_sides();
        let button =
            |id: &'static str, label: String| clickable(id).small().label(label).off_if(self.busy);
        Some(
            h_flex()
                .gap_2()
                .p_2()
                .rounded_xl()
                .border_1()
                .border_color(cx.theme().warning)
                .bg(cx.theme().background)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(format!(
                            "{} · {current}  ←  {incoming}{}",
                            t!("in_progress", name = operation_name(operation)),
                            if conflicts > 0 {
                                format!(" · {}", t!("conflicts_left", n = conflicts))
                            } else {
                                String::new()
                            }
                        )),
                )
                .child(
                    button("continue", t!("continue").into())
                        .icon(icon(Lucide::Play))
                        .primary()
                        .off_if(self.busy || conflicts > 0)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.continue_operation(operation, window, cx);
                        })),
                )
                .children((operation != Operation::Merge).then(|| {
                    button("skip", t!("skip_commit").into())
                        .icon(icon(Lucide::SkipForward))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.may_conflict(cx, move |git, repo| {
                                git.proceed(repo, operation, Proceed::Skip)
                            });
                        }))
                }))
                .child(
                    button("abort", t!("abort").into())
                        .icon(icon(Lucide::X))
                        .danger()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.confirm = Some(Confirm::Abort(operation));
                            cx.notify();
                        })),
                ),
        )
    }

    /// The selected conflicted file: its blocks, and ways to settle it.
    pub(super) fn conflict_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (path, area) = self.selected.clone()?;
        if area != Area::Unstaged || !self.conflicted(&path) || self.editing().is_some() {
            return None;
        }
        let (current, incoming) = self.labels_of_sides();
        let dirty = self.editors.get(&path).is_some_and(|editing| editing.dirty);
        let read = self.versions.as_ref().filter(|(of, _)| *of == path);
        let change = self.change(&path, area)?;
        let conflict = self.conflict.as_ref().filter(|c| c.path == path);
        let button =
            |id: &'static str, label: String| clickable(id).small().label(label).off_if(self.busy);
        let side = |incoming: bool| {
            let path = path.clone();
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                this.confirm = Some(Confirm::TakeSide(path.clone(), incoming));
                cx.notify();
            })
        };
        let edited = path.clone();
        // Without markers the file may have been settled by hand.
        let marked = read.is_some_and(|(_, versions)| has_conflict_markers(&versions.disk));
        let settled = conflict.is_none() && read.is_some() && !marked;
        let chosen = conflict.is_some_and(|c| c.choices.iter().all(Option::is_some));
        let actions =
            h_flex()
                .gap_2()
                .flex_wrap()
                .child(
                    button("take-current", t!("take_file", side = current).into())
                        .icon(icon(Lucide::ArrowLeft))
                        .off_if(self.busy || dirty)
                        .on_click(side(false)),
                )
                .child(
                    button("take-incoming", t!("take_file", side = incoming).into())
                        .icon(icon(Lucide::ArrowRight))
                        .off_if(self.busy || dirty)
                        .on_click(side(true)),
                )
                .children(self.can_edit(&change).then(|| {
                    button("edit-conflict", t!("edit_by_hand").into())
                        .icon(icon(Lucide::Pencil))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_editing(edited.clone(), true, cx)
                        }))
                }))
                .children(chosen.then(|| {
                    button("resolve", t!("save_resolved").into())
                        .icon(icon(Lucide::Check))
                        .primary()
                        .on_click(cx.listener(|this, _, _, cx| this.resolve_file(cx)))
                }))
                .children(settled.then(|| {
                    let change = change.clone();
                    button("mark-resolved", t!("mark_resolved").into())
                        .icon(icon(Lucide::Check))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.stage(vec![change.clone()], cx)),
                        )
                }));

        let muted = cx.theme().muted_foreground;
        let blocks = conflict.map(|conflict| {
            let view = cx.entity();
            list(conflict.list.clone(), move |index, _, cx| {
                view.update(cx, |this, cx| this.conflict_piece(index, cx))
            })
            .size_full()
        });
        // Binary files and pictures have no blocks to choose from.
        let note = if self.content.is_none() {
            Some(waiting(t!("loading_file"), cx))
        } else if conflict.is_none() {
            let text = if marked {
                t!("unclear_markers")
            } else {
                t!("no_markers")
            };
            Some(div().text_color(muted).child(text.to_string()))
        } else {
            None
        };
        Some(
            v_flex()
                .size_full()
                .gap_2()
                .child(actions)
                .children(note)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .text_sm()
                        .font_family(cx.theme().mono_font_family.clone())
                        .children(blocks),
                )
                .into_any_element(),
        )
    }

    fn conflict_piece(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(conflict) = &self.conflict else {
            return div().into_any_element();
        };
        let hidden = self.hidden();
        let muted = cx.theme().muted_foreground;
        let code = |lines: &[SharedString]| {
            v_flex().children(
                lines
                    .iter()
                    .map(|line| {
                        let shown = match hidden {
                            // The dots stand for lines left out.
                            Some(rule) if line.as_ref() != "..." => redact::line(rule, line).into(),
                            _ => line.clone(),
                        };
                        div().whitespace_nowrap().child(shown)
                    })
                    .collect::<Vec<_>>(),
            )
        };
        match conflict.items.get(index) {
            None => div().into_any_element(),
            Some(Piece::Text(lines)) => code(lines).py_1().text_color(muted).into_any_element(),
            Some(&Piece::Head(block)) => {
                let choice = conflict.choices[block];
                let pick = |id: &'static str, label: String, value: Option<Choice>| {
                    let button = clickable((id, block)).xsmall().label(label);
                    let button = if choice == value && value.is_some() {
                        button.primary()
                    } else {
                        button
                    };
                    button.on_click(cx.listener(move |this, _, _, cx| {
                        this.choose(block, value, cx);
                    }))
                };
                let (current, incoming) = self.labels_of_sides();
                h_flex()
                    .gap_1()
                    .p_1()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(pick("current", "Current".into(), Some(Choice::Current)))
                    .child(pick("incoming", "Incoming".into(), Some(Choice::Incoming)))
                    .child(pick("both", t!("both").into(), Some(Choice::Both)))
                    .children(choice.map(|_| pick("undo", t!("undo").into(), None)))
                    .child(
                        div()
                            .flex_1()
                            .text_color(muted)
                            .child(format!("{current}  |  {incoming}")),
                    )
                    .into_any_element()
            }
            Some(Piece::Sides(block, mine, theirs)) => {
                let choice = conflict.choices[*block];
                let column = |side: &str, lines: &[SharedString], taken: Choice| {
                    let taken = matches!(choice, Some(c) if c == taken || c == Choice::Both);
                    v_flex()
                        .id(SharedString::from(format!("{side}-{index}")))
                        .flex_1()
                        .min_w_0()
                        .overflow_x_scroll()
                        .px_1()
                        .when(taken, |column| column.bg(cx.theme().success.opacity(0.15)))
                        .child(code(lines))
                };
                h_flex()
                    .items_start()
                    .gap_2()
                    .px_1()
                    .child(column("current", mine, Choice::Current))
                    .child(column("incoming", theirs, Choice::Incoming))
                    .into_any_element()
            }
        }
    }

    pub(super) fn merge_dialog(
        &self,
        frame_of: Dialog,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let Some(dialog) = &self.merge else {
            return frame_of;
        };
        let muted = cx.theme().muted_foreground;
        let mode = |id: &'static str, label: String, value: MergeMode| {
            let button = clickable(id).small().label(label);
            let button = if dialog.mode == value {
                button.primary()
            } else {
                button
            };
            button.on_click(cx.listener(move |this, _, _, cx| {
                if let Some(dialog) = &mut this.merge {
                    dialog.mode = value;
                    cx.notify();
                }
            }))
        };
        let modes = h_flex()
            .gap_1()
            .child(mode("merge-ff", "Fast-forward".into(), MergeMode::Ff))
            .child(mode("merge-no-ff", "--no-ff".into(), MergeMode::NoFf))
            .child(mode("merge-squash", "Squash".into(), MergeMode::Squash));
        let (body, possible) =
            match &dialog.preview {
                None => {
                    let waiting = waiting(t!("loading_merge_preview"), cx);
                    (v_flex().child(waiting), false)
                }
                Some(Err(error)) => (v_flex().child(error.clone()), false),
                Some(Ok(preview)) if preview.commits.is_empty() => {
                    (v_flex().child(t!("nothing_to_merge").to_string()), false)
                }
                Some(Ok(preview)) => {
                    let verdict = if !preview.conflicts.is_empty() {
                        t!("expected_conflicts", n = preview.conflicts.len())
                    } else if preview.fast_forward {
                        t!("can_fast_forward")
                    } else {
                        t!("merges_cleanly")
                    };
                    let commits = preview
                        .commits
                        .iter()
                        .take(100)
                        .map(|(oid, subject)| {
                            div()
                                .rounded_md()
                                .row_hover(false, cx)
                                .whitespace_nowrap()
                                .child(format!("{}  {subject}", &oid[..8.min(oid.len())]))
                        })
                        .collect::<Vec<_>>();
                    let paths: Vec<&Path> = preview
                        .files
                        .iter()
                        .take(200)
                        .map(|change| change.path.as_path())
                        .collect();
                    let files = self
                        .tree_rows(List::Merge, &paths)
                        .into_iter()
                        .enumerate()
                        .map(|(position, row)| {
                            let index = match row.node {
                                Node::Folder { path, open } => {
                                    return self
                                        .folder_row(
                                            ("merge-folder", position),
                                            (List::Merge, path),
                                            (row.depth, row.label, open),
                                            cx,
                                        )
                                        .into_any_element();
                                }
                                Node::File(index) => index,
                            };
                            let change = &preview.files[index];
                            let conflict = preview.conflicts.contains(&change.path);
                            let color = if conflict {
                                cx.theme().danger
                            } else {
                                kind_color(change.staged, cx)
                            };
                            let shown = dialog.file == Some(index);
                            div()
                                .id(("merge-file", index))
                                .cursor_pointer()
                                .rounded_md()
                                .when(shown, |row| row.bg(cx.theme().accent))
                                .row_hover(shown, cx)
                                .pl(indent(row.depth))
                                .whitespace_nowrap()
                                .text_color(color)
                                .child(format!(
                                    "{}  {}",
                                    if conflict { "!" } else { letter(change.staged) },
                                    row.label
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.show_merge_file(index, cx);
                                }))
                                .into_any_element()
                        })
                        .collect::<Vec<_>>();
                    let list = v_flex()
                        .size_full()
                        .gap_2()
                        .child(
                            h_flex()
                                .justify_between()
                                .child(div().text_color(muted).child(
                                    t!("affected_files", n = preview.files.len()).to_string(),
                                ))
                                .child(self.view_toggle(true, cx)),
                        )
                        .child(
                            v_flex()
                                .id("merge-files")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .children(files),
                        );
                    let diff = v_flex()
                        .size_full()
                        .gap_2()
                        .children(
                            dialog
                                .file
                                .and_then(|index| preview.files.get(index))
                                .map(|change| self.merge_diff_bar(&change.path, cx)),
                        )
                        .child(div().flex_1().min_h_0().child(match &self.content {
                            None if dialog.file.is_some() => {
                                waiting(t!("loading_file"), cx).into_any_element()
                            }
                            _ => self.viewer(cx),
                        }));
                    let body =
                        v_flex()
                            .h(window.viewport_size().height * 0.6)
                            .gap_2()
                            .child(verdict.to_string())
                            .child(div().text_color(muted).child(
                                t!("incoming_commits", n = preview.commits.len()).to_string(),
                            ))
                            .child(
                                v_flex()
                                    .id("merge-commits")
                                    .max_h(px(100.))
                                    .overflow_y_scroll()
                                    .children(commits),
                            )
                            .child(div().flex_1().min_h_0().child(split(
                                "merge",
                                Axis::Horizontal,
                                280.,
                                Some(list.into_any_element()),
                                diff,
                                cx,
                            )));
                    (body, true)
                }
            };
        let content = v_flex().gap_3().child(modes).child(body.text_sm());
        let leave = |this: &mut Self, cx: &mut Context<Self>| {
            this.close_merge(cx);
            cx.notify();
        };
        let actions = vec![
            action(
                Button::new("merge-cancel").label(t!("cancel").to_string()),
                false,
                move |this, _, cx| leave(this, cx),
                cx,
            ),
            action(
                Button::new("merge-run")
                    .icon(icon(Lucide::GitMerge))
                    .primary()
                    .label("Merge"),
                !possible || self.busy,
                |this: &mut Self, _, cx| this.run_merge(cx),
                cx,
            ),
        ];
        let title = t!("merge_into", name = dialog.title).to_string();
        frame(frame_of, title, content, actions, leave, cx).w(window.viewport_size().width * 0.9)
    }

    /// The path of the file on display, and how its diff is laid out. The
    /// viewer's own bar acts on the page behind the dialog.
    fn merge_diff_bar(&self, path: &Path, cx: &mut Context<Self>) -> Div {
        let svg = matches!(
            &self.content,
            Some(Content::Pictures { patch: Some(_), .. })
        );
        let preview = matches!(self.content, Some(Content::Text(_, Some(_))));
        let text = self.text.is_some()
            && (matches!(self.content, Some(Content::Text(..))) || self.svg_as_text);
        h_flex()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(path.display().to_string()),
            )
            .children(self.reveal_toggle(cx))
            .children(svg.then(|| {
                toggle(
                    "merge-svg-text",
                    Lucide::Code,
                    t!("as_text").into(),
                    self.svg_as_text,
                )
                .small()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.svg_as_text = !this.svg_as_text;
                    cx.notify();
                }))
            }))
            .children(preview.then(|| self.preview_toggle(cx).small()))
            .children(text.then(|| {
                toggle(
                    "merge-split",
                    Lucide::Columns2,
                    t!("side_by_side").into(),
                    self.split,
                )
                .small()
                .on_click(cx.listener(|this, _, _, cx| this.set_split(!this.split, cx)))
            }))
    }

    pub(super) fn rebase_dialog(
        &self,
        dialog: Dialog,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let Some(rebase) = &self.rebase else {
            return dialog;
        };
        let count = rebase.steps.len();
        let rows = rebase
            .steps
            .iter()
            .enumerate()
            .map(|(index, step)| {
                let actions = ACTIONS.map(|(action, name)| {
                    let button = clickable(SharedString::from(format!("{name}-{index}")))
                        .xsmall()
                        .label(name);
                    let button = if step.action == action {
                        button.primary()
                    } else {
                        button
                    };
                    button.on_click(cx.listener(move |this, _, window, cx| {
                        this.set_action(index, action, window, cx);
                    }))
                });
                let arrow = |id: &'static str, sign: Lucide, to: Option<usize>| {
                    clickable((id, index))
                        .xsmall()
                        .ghost()
                        .icon(icon(sign))
                        .off_if(to.is_none())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(to) = to {
                                this.move_step(index, to, cx);
                            }
                        }))
                };
                let field = rebase
                    .messages
                    .get(&step.oid)
                    .filter(|_| matches!(step.action, RebaseAction::Reword | RebaseAction::Squash));
                let dragged = Dragged(index, step.subject.clone().into());
                v_flex()
                    .id(("step", index))
                    .px_1()
                    .rounded_md()
                    .row_hover(false, cx)
                    .gap_1()
                    .py_1()
                    .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                    .drag_over::<Dragged>(|style, _, _, cx| style.bg(cx.theme().accent))
                    .on_drop(cx.listener(move |this, dragged: &Dragged, _, cx| {
                        this.move_step(dragged.0, index, cx);
                    }))
                    .child(
                        h_flex()
                            .gap_1()
                            .child(arrow("up", Lucide::ArrowUp, index.checked_sub(1)))
                            .child(arrow(
                                "down",
                                Lucide::ArrowDown,
                                (index + 1 < count).then_some(index + 1),
                            ))
                            .children(actions)
                            .child(step.oid.chars().take(8).collect::<String>())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(step.subject.clone()),
                            ),
                    )
                    .children(
                        field.map(|field| div().h(px(70.)).child(Textarea::new(field).h_full())),
                    )
            })
            .collect::<Vec<_>>();
        // Most of the window: the dialog's own width and height go by pixels.
        let size = window.viewport_size();
        let content = v_flex()
            .id("steps")
            .h(size.height * 0.55)
            .overflow_y_scroll()
            .text_sm()
            .children(rows);
        let leave = |this: &mut Self, cx: &mut Context<Self>| {
            this.rebase = None;
            cx.notify();
        };
        let actions = vec![
            action(
                Button::new("rebase-cancel").label(t!("cancel").to_string()),
                false,
                move |this, _, cx| leave(this, cx),
                cx,
            ),
            action(
                Button::new("rebase-run")
                    .primary()
                    .label(t!("start_rebase").to_string()),
                self.busy,
                |this: &mut Self, _, cx| this.run_rebase(cx),
                cx,
            ),
        ];
        let title = t!("rebase_title", n = count).to_string();
        frame(dialog, title, content, actions, leave, cx).w(size.width * 0.9)
    }
}
