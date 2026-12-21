//! Adding a plugin from a git repository at a tag: clone it, build it, add it.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::*;
use rust_i18n::t;

use super::Keel;
use super::clone::folder_name;
use super::modal::{action, frame};
use super::style::{Lucide, icon};
use crate::config::PluginSource;
use crate::plugin;

pub struct PluginInstall {
    url: Entity<InputState>,
    tag: Entity<InputState>,
    /// Set while it works.
    cancel: Option<Arc<AtomicBool>>,
    error: String,
}

/// A folder name for the source: the repository and the tag, nothing odd.
fn source_folder(url: &str, tag: &str) -> String {
    format!("{}-{tag}", folder_name(url))
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

impl Keel {
    pub(super) fn open_plugin_install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.plugin_install = Some(PluginInstall {
            url: cx.new(|cx| InputState::new(window, cx)),
            tag: cx.new(|cx| InputState::new(window, cx)),
            cancel: None,
            error: String::new(),
        });
        cx.notify();
    }

    fn run_plugin_install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(git), Some(config)) = (self.git().cloned(), self.config_path.clone()) else {
            return;
        };
        let Some(dialog) = &mut self.plugin_install else {
            return;
        };
        if dialog.cancel.is_some() {
            return;
        }
        let url = dialog.url.read(cx).value().trim().to_owned();
        let tag = dialog.tag.read(cx).value().trim().to_owned();
        if url.is_empty() || tag.is_empty() {
            dialog.error = t!("plugin_git_needs").into();
            return cx.notify();
        }
        let cancel = Arc::new(AtomicBool::new(false));
        dialog.cancel = Some(cancel.clone());
        dialog.error.clear();
        let git = git
            .cancellable(cancel.clone())
            .with_asker(self.prompts.asker(cancel.clone()));
        let env = self
            .setup
            .as_ref()
            .map(|setup| setup.env.clone())
            .unwrap_or_default();
        let source = PluginSource {
            url: url.clone(),
            tag: tag.clone(),
        };
        let (sender, receiver) = async_channel::bounded(1);
        thread::spawn(move || {
            let parent = config.with_file_name("plugin-src");
            let result = std::fs::create_dir_all(&parent)
                .map_err(|error| error.to_string())
                .and_then(|()| {
                    let name = source_folder(&url, &tag);
                    git.clone_at_tag(&url, &tag, &parent, &name)
                })
                .and_then(|dir| plugin::build(&dir, &env));
            drop(sender.send_blocking(result));
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = receiver.recv().await else {
                return Ok(());
            };
            this.update(cx, |this, cx| {
                this.prompts.end(&cancel);
                match result {
                    Ok(program) => {
                        this.plugin_install = None;
                        let tag = source.tag.clone();
                        this.toasts
                            .push(Notification::success(t!("plugin_installed", tag = tag)));
                        this.add_plugins_from(vec![program], Some(source), cx);
                    }
                    Err(error) => {
                        if let Some(dialog) = &mut this.plugin_install {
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

    /// Stops a running install, or closes the dialog.
    fn cancel_plugin_install(&mut self, cx: &mut Context<Self>) {
        match self
            .plugin_install
            .as_ref()
            .and_then(|dialog| dialog.cancel.clone())
        {
            Some(cancel) => {
                self.prompts.end(&cancel);
            }
            None => self.plugin_install = None,
        }
        cx.notify();
    }

    pub(super) fn plugin_install_dialog(&self, frame_of: Dialog, cx: &mut Context<Self>) -> Dialog {
        let Some(dialog) = &self.plugin_install else {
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
            .child(field(t!("plugin_git_tag").into(), &dialog.tag))
            .child(div().text_sm().child(t!("plugin_git_build").to_string()))
            .children((!dialog.error.is_empty()).then(|| {
                div()
                    .id("plugin-install-error")
                    .max_h(px(160.))
                    .overflow_y_scroll()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(dialog.error.clone())
            }))
            .children(running.then(|| t!("running").to_string()));
        let actions = vec![
            action(
                Button::new("plugin-install-cancel").label(t!("cancel").to_string()),
                false,
                |this: &mut Self, _, cx| this.cancel_plugin_install(cx),
                cx,
            ),
            action(
                Button::new("plugin-install-run")
                    .icon(icon(Lucide::Download))
                    .primary()
                    .label(t!("plugin_git_install").to_string()),
                running || self.git().is_none(),
                |this: &mut Self, window, cx| this.run_plugin_install(window, cx),
                cx,
            ),
        ];
        let cancel = |this: &mut Self, cx: &mut Context<Self>| this.cancel_plugin_install(cx);
        frame(
            frame_of,
            t!("add_plugin_git").into(),
            body,
            actions,
            cancel,
            cx,
        )
        .w(px(560.))
    }
}

#[cfg(test)]
mod tests {
    use super::source_folder;

    #[test]
    fn names_the_folder_after_repository_and_tag() {
        assert_eq!(source_folder("git@host:team/tool.git", "v1.2"), "tool-v1.2");
        assert_eq!(source_folder("https://h/t/tool", "a/b c"), "tool-a-b-c");
    }
}
