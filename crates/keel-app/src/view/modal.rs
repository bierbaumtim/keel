//! The window's dialogs. State says which one is wanted, as before; here the
//! library's dialogs are opened and closed to match, and they share one frame.
//! Nothing closes a dialog but its state going away.

use std::path::PathBuf;

use gpui_kit::base::actions::Confirm;
use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::{Dialog, DialogEntrance, DialogId};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex};
use gpui_kit::*;

use super::Keel;
use super::repo::RepoModal;
use super::style::OffIf as _;

/// In the order they stack when several open at once.
#[derive(Clone, PartialEq)]
pub(super) enum Modal {
    Palette,
    Clone,
    PluginInstall,
    Cleanup,
    Stash,
    Repo(PathBuf, RepoModal),
    /// The dialog of a plugin, by its id.
    Plugin(String),
    Confirm,
    Passphrase,
    Quit,
}

pub(super) type OpenModals = Vec<(Modal, DialogId)>;

/// Title, content and actions between dividers. `cancel` is what escape and the
/// close button do.
pub(super) fn frame<V: 'static>(
    dialog: Dialog,
    title: String,
    body: impl IntoElement,
    actions: Vec<AnyElement>,
    cancel: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Dialog {
    let line = cx.theme().border;
    let view = cx.weak_entity();
    dialog
        .p_0()
        .entrance(DialogEntrance::None)
        // A stray click must not lose what was typed.
        .overlay_closable(false)
        .title(
            div()
                .px_4()
                .py_2()
                // Clear of the close button.
                .pr(px(48.))
                .border_b_1()
                .border_color(line)
                .truncate()
                .font_weight(FontWeight::BOLD)
                .child(title),
        )
        .child(div().px_4().py_2().child(body))
        .footer(
            h_flex()
                .gap_2()
                .justify_end()
                .px_4()
                .py_3()
                .border_t_1()
                .border_color(line)
                .children(actions),
        )
        // Enter does what the focused control says and nothing else.
        .on_ok(|_, _, _| false)
        .on_cancel(move |_, _, cx| {
            let _ = view.update(cx, |view, cx| cancel(view, cx));
            false
        })
}

/// A button of a dialog. The dialog takes enter wherever the focus is, so the
/// button has to take it first.
pub(super) fn action<V: 'static>(
    button: Button,
    disabled: bool,
    run: impl Fn(&mut V, &mut Window, &mut Context<V>) + Clone + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    let entered = run.clone();
    div()
        .on_action(cx.listener(move |view, _: &Confirm, window, cx| {
            if !disabled {
                entered(view, window, cx);
            }
        }))
        .child(
            button.cursor_pointer().off_if(disabled).on_click(
                cx.listener(move |view, _: &ClickEvent, window, cx| run(view, window, cx)),
            ),
        )
        .into_any_element()
}

impl Keel {
    fn wanted_modals(&self, cx: &App) -> Vec<Modal> {
        let repo = self.shown_repo().and_then(|view| {
            let view = view.read(cx);
            view.modal()
                .map(|kind| Modal::Repo(view.path().to_owned(), kind))
        });
        [
            self.palette.is_some().then_some(Modal::Palette),
            self.clone.is_some().then_some(Modal::Clone),
            self.plugin_install
                .is_some()
                .then_some(Modal::PluginInstall),
            self.cleanup.is_some().then_some(Modal::Cleanup),
            self.stash.is_some().then_some(Modal::Stash),
            repo,
            self.confirm.is_some().then_some(Modal::Confirm),
            self.asking().then_some(Modal::Passphrase),
            self.quit_asked.then_some(Modal::Quit),
        ]
        .into_iter()
        .flatten()
        .chain(self.plugin_dialogs().map(|id| Modal::Plugin(id.clone())))
        .collect()
    }

    /// Called while rendering; dialogs can only be opened after that.
    pub(super) fn sync_modals(&self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.wanted_modals(cx);
        // Not by order: one that opened later is on top, whatever its kind.
        if wanted.len() == self.modals.len()
            && self.modals.iter().all(|(modal, _)| wanted.contains(modal))
        {
            return;
        }
        let keel = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            let _ = keel.update(cx, |this, cx| this.apply_modals(window, cx));
        });
    }

    fn apply_modals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.wanted_modals(cx);
        let (keep, gone): (OpenModals, OpenModals) = std::mem::take(&mut self.modals)
            .into_iter()
            .partition(|(modal, _)| wanted.contains(modal));
        self.modals = keep;
        // The topmost first, so that the focus finds its way back.
        let palette_closed = gone.iter().any(|(modal, _)| *modal == Modal::Palette);
        for (_, id) in gone.into_iter().rev() {
            window.close_dialog_by_id(id, cx);
        }
        // Closing hands focus back to a button, which would take the key-up of a space.
        if palette_closed && self.modals.is_empty() {
            self.focus.focus(window, cx);
        }
        for modal in wanted {
            if self.modals.iter().any(|(open, _)| *open == modal) {
                continue;
            }
            let keel = cx.weak_entity();
            let kind = modal.clone();
            let id = window.open_dialog(cx, move |dialog, window, cx| match keel.upgrade() {
                Some(keel) => keel.update(cx, |this, cx| this.modal(&kind, dialog, window, cx)),
                None => dialog,
            });
            self.modals.push((modal, id));
        }
    }

    fn modal(
        &mut self,
        modal: &Modal,
        dialog: Dialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        // Its state is gone and it closes after this frame: show nothing of it.
        if !self.wanted_modals(cx).contains(modal) {
            return dialog.close_button(false).opacity(0.);
        }
        match modal {
            Modal::Palette => self.palette_dialog(dialog, cx),
            Modal::Clone => self.clone_dialog(dialog, cx),
            Modal::PluginInstall => self.plugin_install_dialog(dialog, cx),
            Modal::Cleanup => self.cleanup_dialog(dialog, cx),
            Modal::Stash => self.stash_dialog(dialog, cx),
            Modal::Repo(path, kind) => match self.shown_repo() {
                Some(view) if view.read(cx).path() == path => {
                    view.update(cx, |view, cx| view.dialog(*kind, dialog, window, cx))
                }
                _ => dialog,
            },
            Modal::Plugin(id) => self.plugin_dialog(id, dialog, cx),
            Modal::Confirm => self.confirm_dialog(dialog, cx),
            Modal::Passphrase => self.passphrase_dialog(dialog, cx),
            Modal::Quit => self.quit_dialog(dialog, cx),
        }
    }
}
