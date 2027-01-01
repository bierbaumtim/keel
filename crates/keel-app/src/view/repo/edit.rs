//! Editing a changed file: the staged version on the left, the file on the
//! right. Unsaved text stays in memory until it is saved or thrown away.

use std::cell::RefCell;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::input::{
    Editor, EditorState, InputEvent, LineDecoration, LineDecorationCollection,
    LineDecorationProvider, Spacer, SpacerProvider,
};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;
use keel_git::{Area, Change, Kind, Saved};
use rust_i18n::t;

use super::super::viewer::Versions;
use super::align::{Document, Side, align};
use super::words::Words;
use super::{Changed, Confirm, RepoView};
use crate::config::Draft;

/// Alignment waits for a pause in typing.
const PAUSE: Duration = Duration::from_millis(150);

struct Marks {
    side: Rc<RefCell<Side>>,
    /// The staged version, whose changed lines are the ones that went away.
    old: bool,
}

impl LineDecorationProvider for Marks {
    fn line_decorations(&self, visible: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let color = if self.old {
            cx.theme().danger
        } else {
            cx.theme().success
        };
        self.side
            .borrow()
            .changed
            .iter()
            .filter(|line| visible.contains(line))
            .map(|&line| LineDecoration::new(line).with_background(color.opacity(0.14)))
            .collect()
    }
}

impl SpacerProvider for Marks {
    fn spacers(&self, lines: Range<usize>, cx: &App) -> Vec<Spacer> {
        let color = cx.theme().muted_foreground.opacity(0.08);
        self.side
            .borrow()
            .gaps
            .iter()
            .filter(|gap| lines.contains(&gap.line))
            .map(|gap| {
                let spacer = if gap.above {
                    Spacer::above(gap.line, gap.rows)
                } else {
                    Spacer::below(gap.line, gap.rows)
                };
                spacer.with_background(color)
            })
            .collect()
    }
}

pub struct Editing {
    pub(super) base_editor: Entity<EditorState>,
    pub(super) editor: Entity<EditorState>,
    sides: [Rc<RefCell<Side>>; 2],
    document: Document,
    /// Bytes of the staged version and of the file, as last read.
    base: Vec<u8>,
    disk: Vec<u8>,
    /// What the editor holds when nothing is unsaved.
    saved_text: String,
    pub(super) dirty: bool,
    scroll: [Pixels; 2],
    typed: u64,
    _marks: [LineDecorationCollection; 2],
    _events: Subscription,
}

impl RepoView {
    /// Whether this file can be changed in place.
    pub(super) fn can_edit(&self, change: &Change) -> bool {
        !change.submodule
            && !matches!(
                change.unstaged,
                None | Some(Kind::Deleted)
            )
            // A link would be followed when written.
            && std::fs::symlink_metadata(self.path.join(&change.path))
                .is_ok_and(|meta| meta.is_file())
    }

    /// The first file with text that is not on disk.
    pub fn unsaved(&self) -> Option<PathBuf> {
        self.edits
            .editors
            .iter()
            .find(|(_, editing)| editing.dirty)
            .map(|(path, _)| path)
            .or_else(|| self.edits.drafts.keys().next())
            .cloned()
    }

    /// The unsaved text, to be kept when the app is quit.
    pub fn drafts(&self, cx: &App) -> Vec<Draft> {
        let typed = self
            .edits
            .editors
            .iter()
            .filter(|(_, editing)| editing.dirty)
            .map(|(file, editing)| Draft {
                repo: self.path.clone(),
                file: file.clone(),
                text: editing.editor.read(cx).value().to_string(),
                disk: String::from_utf8_lossy(&editing.disk).into_owned(),
            });
        typed.chain(self.edits.drafts.values().cloned()).collect()
    }

    /// Takes back what `drafts` kept. The editor is filled once it exists.
    pub fn restore(&mut self, drafts: Vec<Draft>) {
        for draft in drafts {
            self.edits.files.insert(draft.file.clone());
            self.edits.drafts.insert(draft.file.clone(), draft);
        }
    }

    /// Shows the unsaved file and says why nothing was closed.
    pub fn block_close(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.unsaved() else { return };
        self.show_page(super::history::Page::Changes, cx);
        self.edits.files.insert(path.clone());
        self.output = t!("unsaved_close", file = path.display().to_string()).into();
        self.select(path.clone(), Area::Unstaged, cx);
        // Without a change no editor can show the draft: offer to drop it.
        let shown = self
            .shown
            .selected
            .as_ref()
            .is_some_and(|(of, _)| *of == path);
        if !shown && self.edits.drafts.contains_key(&path) {
            self.dialogs.confirm = Some(Confirm::DropEdits(path));
        }
        cx.notify();
    }

    /// The editor to show for the selected file, if it is being edited.
    pub(super) fn editing(&self) -> Option<(&PathBuf, &Editing)> {
        match &self.shown.selected {
            Some((path, Area::Unstaged)) if self.edits.files.contains(path) => {
                self.edits.editors.get_key_value(path)
            }
            _ => None,
        }
    }

    pub(super) fn set_editing(&mut self, path: PathBuf, on: bool, cx: &mut Context<Self>) {
        if on {
            self.edits.files.insert(path);
        } else {
            self.edits.files.remove(&path);
        }
        cx.notify();
    }

    /// Creates the editor of the selected file when one is wanted. Needs the
    /// window, so it runs while drawing.
    pub(super) fn ensure_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, Area::Unstaged)) = self.shown.selected.clone() else {
            return;
        };
        if !self.edits.files.contains(&path) || self.edits.editors.contains_key(&path) {
            return;
        }
        // Still being read.
        let Some((_, versions)) = self.shown.versions.as_ref().filter(|(of, _)| *of == path) else {
            return;
        };
        let Versions { base, disk } = versions.clone();
        let document = self
            .change(&path, Area::Unstaged)
            .filter(|change| self.can_edit(change))
            .and_then(|_| Document::decode(&disk));
        let Some(document) = document else {
            return self.refuse_editing(&path);
        };
        let base_text = Document::decode(&base).map_or_else(
            || String::from_utf8_lossy(&base).replace("\r\n", "\n"),
            |base| base.text,
        );
        let language = path
            .extension()
            .map_or_else(String::new, |e| e.to_string_lossy().into_owned());
        let mut create = |text: String, cx: &mut Context<Self>| {
            let language = language.clone();
            cx.new(|cx| {
                let mut state = EditorState::new(window, cx)
                    .language(language)
                    .soft_wrap(false)
                    .default_value(text);
                state.lsp_mut().completion_provider = Some(Rc::new(Words));
                state
            })
        };
        let base_editor = create(base_text, cx);
        let editor = create(document.text.clone(), cx);
        let sides: [Rc<RefCell<Side>>; 2] = Default::default();
        let both = [(&base_editor, &sides[0], true), (&editor, &sides[1], false)];
        let marks = both.map(|(state, side, old)| {
            let marks = Rc::new(Marks {
                side: side.clone(),
                old,
            });
            state.update(cx, |state, cx| {
                state.set_spacer_provider(Some(marks.clone()), cx);
                state.create_line_decorations_collection(marks, cx)
            })
        });
        let changed = path.clone();
        let events = cx.subscribe(&editor, move |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.typed(changed.clone(), cx);
            }
        });
        // An editor that alters what it loads would save more than was typed.
        if editor.read(cx).value().as_ref() != document.text {
            return self.refuse_editing(&path);
        }
        let saved_text = document.text.clone();
        self.edits.editors.insert(
            path.clone(),
            Editing {
                base_editor,
                editor,
                sides,
                document,
                base,
                disk,
                saved_text,
                dirty: false,
                scroll: Default::default(),
                typed: 0,
                _marks: marks,
                _events: events,
            },
        );
        if let Some(draft) = self.edits.drafts.remove(&path)
            && let Some(editing) = self.edits.editors.get_mut(&path)
        {
            editing.disk = draft.disk.into_bytes();
            editing.dirty = true;
            editing
                .editor
                .update(cx, |state, cx| state.replace_all(draft.text, window, cx));
        }
        self.realign(&path, cx);
    }

    fn typed(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(editing) = self.edits.editors.get_mut(&path) else {
            return;
        };
        editing.dirty = editing.editor.read(cx).value().as_ref() != editing.saved_text;
        editing.typed += 1;
        let typed = editing.typed;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            this.update(cx, |this, cx| {
                if this
                    .edits
                    .editors
                    .get(&path)
                    .is_some_and(|e| e.typed == typed)
                {
                    this.realign(&path, cx);
                }
            })
        })
        .detach();
        cx.notify();
    }

    fn realign(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(editing) = self.edits.editors.get(path) else {
            return;
        };
        let (old, new) = align(
            &editing.base_editor.read(cx).value(),
            &editing.editor.read(cx).value(),
        );
        *editing.sides[0].borrow_mut() = old;
        *editing.sides[1].borrow_mut() = new;
        for state in [&editing.base_editor, &editing.editor] {
            state.update(cx, |state, cx| state.refresh_spacers(cx));
        }
        cx.notify();
    }

    pub(super) fn save_edit(&mut self, path: PathBuf, overwrite: bool, cx: &mut Context<Self>) {
        let Some(editing) = self.edits.editors.get_mut(&path) else {
            return;
        };
        let text = editing.editor.read(cx).value().to_string();
        let bytes = editing.document.encode(&text);
        match self
            .git
            .save_file(&self.path, &path, &editing.disk, &bytes, overwrite)
        {
            Ok(Saved::Written) => {
                editing.disk = bytes;
                editing.saved_text = text;
                editing.dirty = false;
                self.shown.versions = None;
                self.output.clear();
                self.refresh(cx);
                cx.emit(Changed);
            }
            Ok(Saved::ChangedOnDisk) => self.dialogs.confirm = Some(Confirm::Overwrite(path)),
            Err(error) => self.output = error,
        }
        cx.notify();
    }

    fn refuse_editing(&mut self, path: &Path) {
        self.edits.files.remove(path);
        self.output = t!("not_editable").into();
    }

    /// Takes over what was just read of the selected file. An editor without
    /// unsaved text that holds something else is rebuilt.
    pub(super) fn follow(&mut self, versions: Option<Versions>) {
        let Some((path, _)) = &self.shown.selected else {
            return;
        };
        let outdated = self.edits.editors.get(path).is_some_and(|editing| {
            !editing.dirty
                && versions
                    .as_ref()
                    .is_none_or(|read| read.base != editing.base || read.disk != editing.disk)
        });
        if outdated {
            self.edits.editors.remove(path);
        }
        self.shown.versions = versions.map(|versions| (path.clone(), versions));
    }

    /// Editors without unsaved text are only kept while shown.
    pub(super) fn sync_editors(&mut self) {
        let selected = self.shown.selected.as_ref().map(|(path, _)| path);
        self.edits
            .editors
            .retain(|path, editing| editing.dirty || selected == Some(path));
    }

    /// Both versions, scrolled together.
    pub(super) fn editor_view(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let path = self.editing()?.0.clone();
        // The masked diff stands in; the editors keep what was typed.
        if self.hidden().is_some() {
            return None;
        }
        let base = if self.conflicted(&path) {
            t!("version_current")
        } else {
            t!("version_index")
        };
        let editing = self.edits.editors.get_mut(&path)?;
        let states = [editing.base_editor.clone(), editing.editor.clone()];
        let current = states
            .each_ref()
            .map(|state| state.read(cx).scroll_offset().y);
        let moved = current
            .into_iter()
            .zip(editing.scroll)
            .zip([&states[1], &states[0]])
            .find(|((now, seen), _)| now != seen);
        if let Some(((y, _), other)) = moved {
            other.update(cx, |state, cx| {
                let mut offset = state.scroll_offset();
                offset.y = y;
                state.set_scroll_offset(offset, cx);
            });
            editing.scroll = [y; 2];
        }
        let pane = |title: String, state: &Entity<EditorState>, readonly: bool| {
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .border_1()
                .border_color(cx.theme().border)
                .child(div().px_2().text_sm().child(title))
                .child(
                    div().flex_1().min_h_0().child(
                        Editor::new(state)
                            .readonly(readonly)
                            .bordered(false)
                            .size_full(),
                    ),
                )
        };
        let left = pane(base.into(), &states[0], true);
        let right = pane(t!("version_file").into(), &states[1], false);
        Some(
            h_flex()
                .size_full()
                .gap_1()
                .child(left)
                .child(right)
                .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "s" && event.keystroke.modifiers.secondary(cx) {
                        cx.stop_propagation();
                        this.save_edit(path.clone(), false, cx);
                    }
                }))
                .into_any_element(),
        )
    }
}
