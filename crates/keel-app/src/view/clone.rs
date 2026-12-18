//! Adding a repository that is not there yet: by cloning or `git init`.

use crate::view::style::{Lucide, icon};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::*;
use rust_i18n::t;

use super::Keel;
use super::shell::Tab;
use crate::config::RepoEntry;

pub struct CloneDialog {
    url: Entity<InputState>,
    /// The folder the clone is put into.
    folder: Entity<InputState>,
    /// Name of the new folder; taken from the address if empty.
    name: Entity<InputState>,
    cancel: Option<Arc<AtomicBool>>,
    error: String,
}

/// `keel` for `git@host:team/keel.git` or `https://host/team/keel/`.
pub fn folder_name(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches(['/', '\\']);
    let trimmed = trimmed.strip_suffix("/.git").unwrap_or(trimmed);
    let last = trimmed.rsplit(['/', '\\', ':']).next().unwrap_or_default();
    last.strip_suffix(".git").unwrap_or(last).to_owned()
}

impl Keel {
    pub(super) fn open_clone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = cx.new(|cx| InputState::new(window, cx));
        url.update(cx, |url, cx| url.focus(window, cx));
        self.clone = Some(CloneDialog {
            url,
            folder: cx.new(|cx| InputState::new(window, cx)),
            name: cx.new(|cx| InputState::new(window, cx)),
            cancel: None,
            error: String::new(),
        });
        cx.notify();
    }

    /// Asks for a folder and makes it a repository.
    pub(super) fn pick_init_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return Ok(());
            };
            this.update_in(cx, |this, window, cx| {
                if let Some(path) = paths.first() {
                    this.init_folder(path.clone(), window, cx);
                }
            })
        })
        .detach();
    }

    pub(super) fn init_folder(
        &mut self,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(git) = self.git().cloned() else {
            return;
        };
        let (sender, receiver) = async_channel::bounded(1);
        thread::spawn(move || drop(sender.send_blocking(git.init_repository(&folder))));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = receiver.recv().await else {
                return Ok(());
            };
            this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(path) => this.add_and_open(path, window, cx),
                    Err(error) => this.notice = Some(error),
                }
                cx.notify();
            })
        })
        .detach();
    }

    /// Lists the repository, unless it is already, and shows its tab.
    fn add_and_open(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !self.rows.iter().any(|row| row.entry.path == path) {
            let entry = RepoEntry {
                path: path.clone(),
                main: None,
                root: None,
            };
            self.add(vec![entry], cx);
        }
        self.open_tab(Tab::Repo(path), window, cx);
    }

    fn pick_clone_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return Ok(());
            };
            this.update_in(cx, |this, window, cx| {
                if let Some(dialog) = &this.clone
                    && let Some(path) = paths.first()
                {
                    let text = path.display().to_string();
                    dialog
                        .folder
                        .update(cx, |input, cx| input.set_value(text, window, cx));
                }
                cx.notify();
            })
        })
        .detach();
    }

    pub(super) fn run_clone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(git) = self.git().cloned() else {
            return;
        };
        let Some(dialog) = &mut self.clone else {
            return;
        };
        if dialog.cancel.is_some() {
            return;
        }
        let url = dialog.url.read(cx).value().trim().to_owned();
        let folder = PathBuf::from(dialog.folder.read(cx).value().trim());
        let mut name = dialog.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            name = folder_name(&url);
        }
        if url.is_empty() || !folder.is_dir() {
            dialog.error = t!("clone_needs").into();
            return cx.notify();
        }
        let cancel = Arc::new(AtomicBool::new(false));
        dialog.cancel = Some(cancel.clone());
        dialog.error.clear();
        let git = git.cancellable(cancel).with_asker(self.prompts.asker());
        let (sender, receiver) = async_channel::bounded(1);
        thread::spawn(move || {
            drop(sender.send_blocking(git.clone_repository(&url, &folder, &name)));
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = receiver.recv().await else {
                return Ok(());
            };
            this.update_in(cx, |this, window, cx| {
                this.prompts.clear();
                match result {
                    Ok(path) => {
                        this.clone = None;
                        this.add_and_open(path, window, cx);
                    }
                    Err(error) => {
                        if let Some(dialog) = &mut this.clone {
                            dialog.cancel = None;
                            dialog.error = error;
                        }
                    }
                }
                cx.notify();
            })
        })
        .detach();
        cx.notify();
    }

    /// Stops a running clone, or closes the dialog.
    fn cancel_clone(&mut self, cx: &mut Context<Self>) {
        match self.clone.as_ref().and_then(|dialog| dialog.cancel.clone()) {
            Some(cancel) => {
                cancel.store(true, Ordering::Relaxed);
                self.prompts.clear();
            }
            None => self.clone = None,
        }
        cx.notify();
    }

    pub(super) fn clone_dialog(&self, cx: &mut Context<Self>) -> Option<Div> {
        let dialog = self.clone.as_ref()?;
        let running = dialog.cancel.is_some();
        let field = |label: String, input: &Entity<InputState>| {
            v_flex()
                .gap_1()
                .child(label)
                .child(Input::new(input).disabled(running))
        };
        let panel = v_flex()
            .w(px(560.))
            .p_4()
            .gap_3()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .shadow_lg()
            .child(field(t!("clone_url").into(), &dialog.url))
            .child(field(t!("clone_folder").into(), &dialog.folder))
            .child(
                h_flex().child(
                    Button::new("clone-pick")
                        .icon(icon(Lucide::FolderOpen))
                        .label(t!("choose_folder").to_string())
                        .disabled(running)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.pick_clone_folder(window, cx);
                        })),
                ),
            )
            .child(field(t!("clone_name").into(), &dialog.name))
            .children((!dialog.error.is_empty()).then(|| {
                div()
                    .id("clone-error")
                    .max_h(px(120.))
                    .overflow_y_scroll()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(dialog.error.clone())
            }))
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .children(running.then(|| t!("running").to_string()))
                    .child(
                        Button::new("clone-cancel")
                            .label(t!("cancel").to_string())
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_clone(cx))),
                    )
                    .child(
                        Button::new("clone-run")
                            .icon(icon(Lucide::Download))
                            .primary()
                            .label("Clone")
                            .disabled(running || self.git().is_none())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.run_clone(window, cx);
                            })),
                    ),
            );
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().background.opacity(0.8))
                .child(panel),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::folder_name;

    #[test]
    fn names_the_folder_after_the_address() {
        assert_eq!(folder_name("git@host:team/keel.git"), "keel");
        assert_eq!(folder_name("https://host/team/keel/"), "keel");
        assert_eq!(folder_name("/srv/keel/.git"), "keel");
        assert_eq!(folder_name("host:keel"), "keel");
    }
}
