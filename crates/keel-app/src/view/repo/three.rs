//! The merge editor: current, result and incoming side by side.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{
    Editor, EditorState, InputEvent, LineDecoration, LineDecorationProvider, Position, Spacer,
    SpacerProvider,
};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use keel_git::{Area, Choice, Saved, ThreeWay};
use rust_i18n::t;

use super::align::Document;
use super::columns::{Column, Columns};
use super::{Confirm, RepoView, background};
use crate::view::modal::{action, frame};
use crate::view::style::{OffIf as _, clickable};

const COLUMNS: [Column; 3] = [Column::Current, Column::Result, Column::Incoming];

/// What was read, until a window is there to build the editors in.
pub struct Read {
    path: PathBuf,
    disk: Vec<u8>,
    three: ThreeWay,
    /// Not while the question about edits made by hand is open.
    pub(super) allowed: bool,
}

pub struct Three {
    path: PathBuf,
    /// The file as read, which saving must still find.
    disk: Vec<u8>,
    document: Document,
    columns: Rc<RefCell<Columns>>,
    initial: String,
    pub(super) editors: [Entity<EditorState>; 3],
    /// The conflict last gone to, shared with the line backgrounds.
    current: Rc<Cell<usize>>,
    scroll: [Pixels; 3],
    /// Closing was asked for once with changes that would be lost.
    pub(super) closing: bool,
    error: Option<String>,
    _events: Vec<Subscription>,
}

struct Marks {
    columns: Rc<RefCell<Columns>>,
    column: Column,
    current: Rc<Cell<usize>>,
}

impl LineDecorationProvider for Marks {
    fn line_decorations(&self, visible: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let columns = self.columns.borrow();
        (0..columns.blocks())
            .flat_map(|block| {
                let color = match self.column {
                    Column::Current => cx.theme().success,
                    Column::Incoming => cx.theme().info,
                    Column::Result if columns.is_resolved(block) => cx.theme().muted_foreground,
                    Column::Result => cx.theme().warning,
                };
                let strength = if block == self.current.get() {
                    0.3
                } else {
                    0.12
                };
                columns
                    .lines(block, self.column)
                    .filter(|line| visible.contains(line))
                    .map(move |line| {
                        LineDecoration::new(line).with_background(color.opacity(strength))
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }
}

impl SpacerProvider for Marks {
    fn spacers(&self, lines: Range<usize>, cx: &App) -> Vec<Spacer> {
        let color = cx.theme().muted_foreground.opacity(0.08);
        self.columns
            .borrow()
            .padding(self.column)
            .into_iter()
            .filter(|(line, ..)| lines.contains(line))
            .map(|(line, rows, above)| {
                let spacer = if above {
                    Spacer::above(line, rows)
                } else {
                    Spacer::below(line, rows)
                };
                spacer.with_background(color)
            })
            .collect()
    }
}

impl RepoView {
    /// Reads the three versions of the conflicted file on display.
    pub(in crate::view) fn open_three(&mut self, cx: &mut Context<Self>) {
        let Some((path, disk)) = self.conflict_file_read() else {
            return;
        };
        let (git, repo, file) = (self.git.clone(), self.path.clone(), path.clone());
        background(
            cx,
            move || git.three_way(&repo, &file),
            move |this, three, cx| {
                match three {
                    Ok(three) => {
                        let allowed = three.untouched(&disk);
                        if !allowed {
                            this.confirm = Some(Confirm::MergeEditor(path.clone()));
                        }
                        this.three_read = Some(Read {
                            path,
                            disk,
                            three,
                            allowed,
                        });
                    }
                    Err(error) => this.output = error,
                }
                cx.notify();
            },
        );
    }

    /// Opens the selected file by itself, once, if the settings say so.
    pub(super) fn follow_merge_default(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected.as_ref().map(|(path, _)| path.clone());
        if self.auto_merged != selected {
            self.auto_merged = None;
        }
        if self.merge_editor_default && self.auto_merged.is_none() && self.merge_editor_offered() {
            self.auto_merged = selected;
            self.open_three(cx);
        }
    }

    /// Builds the editors for what was read.
    pub(super) fn ensure_three(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.three_read.as_ref().is_some_and(|read| read.allowed) {
            return;
        }
        let Some(read) = self.three_read.take() else {
            return;
        };
        let parsed = Document::decode(&read.disk).zip(Columns::new(&read.three.parts));
        let Some((document, columns)) = parsed else {
            self.output = t!("not_editable").into();
            return;
        };
        let language = read
            .path
            .extension()
            .map_or_else(String::new, |e| e.to_string_lossy().into_owned());
        let initial = columns.text(Column::Result).to_owned();
        let columns = Rc::new(RefCell::new(columns));
        let current = Rc::new(Cell::new(0));
        let editors = COLUMNS.map(|column| {
            let text = columns.borrow().text(column).to_owned();
            let language = language.clone();
            let state = cx.new(|cx| {
                EditorState::new(window, cx)
                    .language(language)
                    .soft_wrap(false)
                    .default_value(text)
            });
            let marks = Rc::new(Marks {
                columns: columns.clone(),
                column,
                current: current.clone(),
            });
            state.update(cx, |state, cx| {
                state.set_spacer_provider(Some(marks.clone()), cx);
                state.create_line_decorations_collection(marks, cx)
            });
            state
        });
        // An editor that alters what it loads would save more than was typed.
        if editors[1].read(cx).value().as_ref() != initial {
            self.output = t!("not_editable").into();
            return;
        }
        let typed = cx.subscribe(&editors[1], |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.three_typed(cx);
            }
        });
        // The conflict acted on goes by the cursor.
        let moved = cx.observe(&editors[1], |_, _, cx| cx.notify());
        self.three = Some(Three {
            path: read.path,
            disk: read.disk,
            document,
            columns,
            initial,
            editors,
            current,
            scroll: Default::default(),
            closing: false,
            error: None,
            _events: vec![typed, moved],
        });
        // This runs while rendering, where a notify is dropped; the window
        // opens the dialog on the next one.
        cx.defer_in(window, |_, _, cx| cx.notify());
    }

    fn three_typed(&mut self, cx: &mut Context<Self>) {
        let Some(three) = &mut self.three else {
            return;
        };
        let text = three.editors[1].read(cx).value();
        three.columns.borrow_mut().edited(&text);
        three.closing = false;
        for editor in &three.editors {
            editor.update(cx, |state, cx| state.refresh_spacers(cx));
        }
        cx.notify();
    }

    /// The conflict the cursor of the result is in, else the one last gone to.
    fn three_block(three: &Three, cx: &App) -> usize {
        let result = three.editors[1].read(cx);
        let (text, cursor) = (result.value(), result.cursor());
        let line = text.as_bytes()[..cursor.min(text.len())]
            .iter()
            .filter(|&&byte| byte == b'\n')
            .count();
        let at = three.columns.borrow().block_at(line);
        at.unwrap_or_else(|| three.current.get())
    }

    fn three_go(&mut self, block: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(three) = &self.three else {
            return;
        };
        three.current.set(block);
        let line = three.columns.borrow().lines(block, Column::Result).start;
        three.editors[1].update(cx, |state, cx| {
            state.set_cursor_position(Position::new(line as u32, 0), window, cx);
        });
        cx.notify();
    }

    fn three_step(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(three) = &self.three else {
            return;
        };
        let count = three.columns.borrow().blocks();
        let step = if back { count - 1 } else { 1 };
        let next = (Self::three_block(three, cx) + step) % count;
        self.three_go(next, window, cx);
    }

    pub(super) fn three_accept(
        &mut self,
        choice: Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(three) = &self.three else {
            return;
        };
        let block = Self::three_block(three, cx);
        three.columns.borrow_mut().accept(block, choice);
        // Nothing may hold the columns while the editors read them.
        let text = three.columns.borrow().text(Column::Result).to_owned();
        let editors = three.editors.clone();
        editors[1].update(cx, |state, cx| state.replace_all(text, window, cx));
        for editor in &editors {
            editor.update(cx, |state, cx| state.refresh_spacers(cx));
        }
        self.three_go(block, window, cx);
    }

    pub(super) fn three_save(&mut self, cx: &mut Context<Self>) {
        let Some(three) = &mut self.three else {
            return;
        };
        if self.busy || !three.columns.borrow().resolved() {
            return;
        }
        let text = three.editors[1].read(cx).value();
        // The stored versions carry the byte order mark that `encode` adds.
        let text = text
            .strip_prefix('\u{feff}')
            .filter(|_| three.document.bom())
            .unwrap_or(&text);
        let content = three.document.encode(text);
        match self
            .git
            .save_file(&self.path, &three.path, &three.disk, &content, false)
        {
            Ok(Saved::Written) => {
                let path = three.path.clone();
                self.three = None;
                if let Some(change) = self.change(&path, Area::Unstaged) {
                    self.stage(vec![change], cx);
                }
            }
            Ok(Saved::ChangedOnDisk) => three.error = Some(t!("changed_meanwhile").into()),
            Err(error) => three.error = Some(error),
        }
        cx.notify();
    }

    /// Closes, after a second press if that throws work away.
    pub(super) fn close_three(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(three) = &mut self.three else {
            return false;
        };
        let columns = three.columns.borrow();
        let worked = columns.touched() || columns.text(Column::Result) != three.initial;
        drop(columns);
        if worked && !three.closing {
            three.closing = true;
        } else {
            self.three = None;
        }
        cx.notify();
        true
    }

    /// The toolbar and the three columns.
    pub(super) fn three_body(&mut self, cx: &mut Context<Self>) -> Div {
        let (current, incoming) = self.labels_of_sides();
        let Some(three) = &mut self.three else {
            return div();
        };
        // Scrolled together, whichever was moved.
        let now = [0, 1, 2].map(|i| three.editors[i].read(cx).scroll_offset().y);
        if let Some(source) = (0..3).find(|&i| now[i] != three.scroll[i]) {
            for (index, editor) in three.editors.iter().enumerate() {
                if index != source {
                    editor.update(cx, |state, cx| {
                        let mut offset = state.scroll_offset();
                        offset.y = now[source];
                        state.set_scroll_offset(offset, cx);
                    });
                }
            }
            three.scroll = [now[source]; 3];
        }
        let block = Self::three_block(three, cx);
        three.current.set(block);
        let count = three.columns.borrow().blocks();
        let button = |id: &'static str, label: String| clickable(id).small().label(label);
        let accept = |id: &'static str, label: String, choice: Choice| {
            button(id, label)
                .off_if(self.busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.three_accept(choice, window, cx);
                }))
        };
        let toolbar = h_flex()
            .gap_2()
            .flex_wrap()
            .child(
                button("three-previous", t!("previous_conflict").into())
                    .on_click(cx.listener(|this, _, window, cx| this.three_step(true, window, cx))),
            )
            .child(
                button("three-next", t!("next_conflict").into()).on_click(
                    cx.listener(|this, _, window, cx| this.three_step(false, window, cx)),
                ),
            )
            .child(t!("conflict_position", n = block + 1, of = count).to_string())
            .child(accept(
                "three-current",
                t!("accept_current").into(),
                Choice::Current,
            ))
            .child(accept(
                "three-incoming",
                t!("accept_incoming").into(),
                Choice::Incoming,
            ))
            .child(accept("three-both", t!("accept_both").into(), Choice::Both));
        let titles = [current, t!("merge_result").into(), incoming];
        let panes = titles.into_iter().enumerate().map(|(index, title)| {
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .border_1()
                .border_color(cx.theme().border)
                .child(div().px_2().text_sm().truncate().child(title))
                .child(
                    div().flex_1().min_h_0().child(
                        Editor::new(&three.editors[index])
                            .readonly(index != 1)
                            .bordered(false)
                            .size_full(),
                    ),
                )
        });
        v_flex()
            .size_full()
            .gap_2()
            .child(toolbar)
            .children(three.error.clone())
            .child(h_flex().flex_1().min_h_0().gap_1().children(panes))
    }

    pub(super) fn three_dialog(
        &mut self,
        dialog: Dialog,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let size = window.viewport_size();
        let body = self.three_body(cx).h(size.height * 0.75);
        let Some(three) = &self.three else {
            return dialog;
        };
        let title = t!(
            "merge_editor_title",
            file = three.path.display().to_string()
        )
        .to_string();
        let closing = three.closing;
        let open = !three.columns.borrow().resolved();
        let close = if closing {
            t!("discard_merge")
        } else {
            t!("close")
        };
        let leave = |this: &mut Self, cx: &mut Context<Self>| {
            this.close_three(cx);
        };
        let actions = vec![
            action(
                Button::new("three-close").label(close.to_string()),
                false,
                move |this, _, cx| leave(this, cx),
                cx,
            ),
            action(
                Button::new("three-save")
                    .primary()
                    .label(t!("save_resolved").to_string()),
                open || self.busy,
                |this: &mut Self, _, cx| this.three_save(cx),
                cx,
            ),
        ];
        frame(dialog, title, body, actions, leave, cx).w(size.width * 0.98)
    }
}
