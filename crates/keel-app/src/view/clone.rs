//! Adding a repository that is not there yet: by cloning or `git init`.

use super::style::OffIf as _;
use crate::view::style::clickable;
use crate::view::style::{Lucide, icon, loading};
use crate::worker;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;
use rust_i18n::t;

use super::Keel;
use super::modal::{action, frame};
use super::shell::Tab;
use crate::config::RepoEntry;
use crate::remote::{Refused, cache_path};

pub struct CloneDialog {
    /// Adds a read-only cache of a repository that stays where it is, instead of
    /// a clone in a folder.
    remote: bool,
    /// For a remote repository: no directory listings either, for huge ones.
    lean: bool,
    url: Entity<InputState>,
    /// The folder the clone is put into.
    folder: Entity<InputState>,
    /// Name of the new folder; taken from the address if empty.
    name: Entity<InputState>,
    cancel: Option<Arc<AtomicBool>>,
    error: String,
}

/// Clones `url` as a cache at `target`, or finds it there already. Whether it
/// holds no file contents is told too: not every server can filter.
fn add_cache(
    git: &keel_git::Git,
    url: &str,
    target: &std::path::Path,
    lean: bool,
) -> Result<(PathBuf, bool), String> {
    let path = if keel_git::is_cache(target) {
        keel_git::normalize(target)
    } else {
        git.clone_bare_cache(url, target, lean)?
    };
    let partial = git.cache_is_partial(&path);
    Ok((path, partial))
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
        self.open_clone_dialog(false, window, cx);
    }

    pub(super) fn open_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_clone_dialog(true, window, cx);
    }

    /// Where the caches of remote repositories live: beside the settings.
    pub(super) fn cache_root(&self) -> Option<PathBuf> {
        Some(self.config_path.as_ref()?.with_file_name("remote"))
    }

    fn open_clone_dialog(&mut self, remote: bool, window: &mut Window, cx: &mut Context<Self>) {
        let url = cx.new(|cx| InputState::new(window, cx));
        self.clone = Some(CloneDialog {
            remote,
            lean: false,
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
        worker::spawn(move || drop(sender.send_blocking(git.init_repository(&folder))));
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
        let cache_root = self.cache_root();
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
        let (remote, lean) = (dialog.remote, dialog.lean);
        let (folder, name) = if remote {
            let target = cache_root
                .ok_or(Refused::Address)
                .and_then(|root| cache_path(&root, &url));
            match target {
                Ok(target) => (target.parent().map(PathBuf::from).unwrap_or_default(), {
                    target
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                }),
                Err(refused) => {
                    dialog.error = match refused {
                        Refused::Address => t!("remote_needs"),
                        Refused::Credentials => t!("remote_credentials"),
                    }
                    .into();
                    return cx.notify();
                }
            }
        } else if url.is_empty() || !folder.is_dir() {
            dialog.error = t!("clone_needs").into();
            return cx.notify();
        } else {
            (folder, name)
        };
        let cancel = Arc::new(AtomicBool::new(false));
        dialog.cancel = Some(cancel.clone());
        let over = cancel.clone();
        dialog.error.clear();
        let git = git
            .cancellable(cancel.clone())
            .with_asker(self.prompts.asker(cancel));
        let (sender, receiver) = async_channel::bounded(1);
        worker::spawn(move || {
            let result = if remote {
                add_cache(&git, &url, &folder.join(&name), lean)
            } else {
                git.clone_repository(&url, &folder, &name)
                    .map(|path| (path, true))
            };
            drop(sender.send_blocking(result));
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = receiver.recv().await else {
                return Ok(());
            };
            this.update_in(cx, |this, window, cx| {
                this.prompts.end(&over);
                match result {
                    Ok((path, partial)) => {
                        this.clone = None;
                        let repo = path.display().to_string();
                        this.toasts
                            .push(Notification::success(t!("cloned", repo = repo)));
                        if !partial {
                            this.toasts
                                .push(Notification::warning(t!("remote_not_partial")));
                        }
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
                self.prompts.end(&cancel);
            }
            None => self.clone = None,
        }
        cx.notify();
    }

    pub(super) fn clone_dialog(&self, frame_of: Dialog, cx: &mut Context<Self>) -> Dialog {
        let Some(dialog) = &self.clone else {
            return frame_of;
        };
        let running = dialog.cancel.is_some();
        let field = |label: String, input: &Entity<InputState>| {
            v_flex()
                .gap_1()
                .child(label)
                .child(Input::new(input).disabled(running))
        };
        let body = v_flex()
            .gap_3()
            .child(field(t!("clone_url").into(), &dialog.url))
            .children(dialog.remote.then(|| {
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t!("remote_hint").to_string())
            }))
            .children(dialog.remote.then(|| {
                Checkbox::new("remote-lean")
                    .cursor_pointer()
                    .label(t!("remote_lean").to_string())
                    .checked(dialog.lean)
                    .on_click(cx.listener(|this, checked, _, cx| {
                        if let Some(dialog) = this.clone.as_mut().filter(|d| d.cancel.is_none()) {
                            dialog.lean = *checked;
                        }
                        cx.notify();
                    }))
            }))
            .children((!dialog.remote).then(|| field(t!("clone_folder").into(), &dialog.folder)))
            .children((!dialog.remote).then(|| {
                h_flex().child(
                    clickable("clone-pick")
                        .icon(icon(Lucide::FolderOpen))
                        .label(t!("choose_folder").to_string())
                        .off_if(running)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.pick_clone_folder(window, cx);
                        })),
                )
            }))
            .children((!dialog.remote).then(|| field(t!("clone_name").into(), &dialog.name)))
            .children((!dialog.error.is_empty()).then(|| {
                div()
                    .id("clone-error")
                    .max_h(px(120.))
                    .overflow_y_scroll()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(dialog.error.clone())
            }))
            .children(running.then(|| loading(t!("running")).into_any_element()));
        let actions = vec![
            action(
                Button::new("clone-cancel").label(t!("cancel").to_string()),
                false,
                |this: &mut Self, _, cx| this.cancel_clone(cx),
                cx,
            ),
            action(
                Button::new("clone-run")
                    .icon(icon(Lucide::Download))
                    .primary()
                    .label(match dialog.remote {
                        true => t!("remote_add").to_string(),
                        false => "Clone".to_string(),
                    }),
                running || self.git().is_none(),
                |this: &mut Self, window, cx| this.run_clone(window, cx),
                cx,
            ),
        ];
        let title = match dialog.remote {
            true => t!("remote_title"),
            false => t!("clone_title"),
        }
        .into();
        let cancel = |this: &mut Self, cx: &mut Context<Self>| this.cancel_clone(cx);
        frame(frame_of, title, body, actions, cancel, cx).w(px(560.))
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
