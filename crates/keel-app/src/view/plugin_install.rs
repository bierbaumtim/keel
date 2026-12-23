//! Adding a plugin from a git repository at a tag: clone it, build it, add it.

use crate::worker;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::*;
use keel_git::Git;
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
    /// The package in the repository; empty for the one at its root.
    name: Entity<InputState>,
    /// Set while it works.
    cancel: Option<Arc<AtomicBool>>,
    error: String,
}

/// A folder name for the source: the repository and the tag, nothing odd.
fn source_folder(url: &str, tag: &str, name: Option<&str>) -> String {
    let name = name.map_or_else(String::new, |name| format!("{name}-"));
    format!("{}-{name}{tag}", folder_name(url))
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

/// Clones and builds `source` in a folder of its own below `parent`. What an
/// earlier try left there is replaced, unless one of the `installed` programs is
/// in it.
fn fetch_and_build(
    git: &Git,
    parent: &Path,
    source: &PluginSource,
    installed: &[PathBuf],
    env: &[(OsString, OsString)],
) -> Result<PathBuf, String> {
    let name = source.name.as_deref();
    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let folder = source_folder(&source.url, &source.tag, name);
    // Compared by their real paths, but a link itself is removed, not its target.
    let target = parent.join(&folder);
    if let Ok(old) = target.canonicalize() {
        let within = |program: &PathBuf| program.canonicalize().is_ok_and(|p| p.starts_with(&old));
        if !installed.iter().any(within) {
            std::fs::remove_dir_all(&target).map_err(|error| error.to_string())?;
        }
    }
    let dir = git.clone_at_tag(&source.url, &source.tag, parent, &folder)?;
    plugin::build(&dir, name, env).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&dir);
    })
}

impl Keel {
    pub(super) fn open_plugin_install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.plugin_install = Some(PluginInstall {
            url: cx.new(|cx| InputState::new(window, cx)),
            tag: cx.new(|cx| InputState::new(window, cx)),
            name: cx.new(|cx| InputState::new(window, cx)),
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
        let name = Some(dialog.name.read(cx).value().trim().to_owned()).filter(|n| !n.is_empty());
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
        let source = PluginSource { url, tag, name };
        let wanted = source.clone();
        let installed: Vec<PathBuf> = self
            .config
            .plugins
            .iter()
            .map(|entry| entry.program.clone())
            .collect();
        let (sender, receiver) = async_channel::bounded(1);
        worker::spawn(move || {
            let parent = config.with_file_name("plugin-src");
            let result = fetch_and_build(&git, &parent, &wanted, &installed, &env);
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
                        this.add_built_plugin(program, source, cx);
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

    /// Asks the repository of each plugin built by Keel for its newest tag, once.
    pub(super) fn check_plugin_updates(&mut self, cx: &mut Context<Self>) {
        let Some(git) = self.git().cloned() else {
            return;
        };
        let sources: Vec<(String, PluginSource)> = self
            .config
            .plugins
            .iter()
            .filter_map(|entry| Some((entry.id.clone(), entry.source.clone()?)))
            .collect();
        if sources.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn(async move {
                    sources
                        .into_iter()
                        .filter_map(|(id, source)| {
                            let latest = git.latest_tag(&source.url, &source.tag).ok()??;
                            (latest != source.tag).then_some((id, latest))
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |this, cx| {
                for (id, tag) in found {
                    this.toasts.push(Notification::info(t!(
                        "plugin_update",
                        plugin = id.clone(),
                        tag = tag.clone()
                    )));
                    this.plugin_updates.insert(id, tag);
                }
                cx.notify();
            })
        })
        .detach();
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
            .child(field(t!("plugin_git_name").into(), &dialog.name))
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
    use std::fs;

    use keel_git::Git;

    use super::{fetch_and_build, source_folder};
    use crate::config::PluginSource;
    use crate::view::tests::{git, isolation};

    #[test]
    fn a_failed_or_left_over_install_does_not_block_the_next() {
        let root = std::env::temp_dir().join(format!("keel plugin again {}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (repo, parent) = (root.join("tool"), root.join("plugin-src"));
        fs::create_dir_all(repo.join("src")).unwrap();
        let commit = |main: &str| {
            fs::write(repo.join("src/main.rs"), main).unwrap();
            git(&repo, &["add", "."]);
            git(&repo, &["commit", "-q", "-m", "x"]);
            git(&repo, &["tag", "-f", "v1"]);
        };
        git(&repo, &["init", "-q", "-b", "main"]);
        fs::write(
            repo.join("Cargo.toml"),
            "[package]\nname = \"tool\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n",
        )
        .unwrap();
        let source = PluginSource {
            url: repo.to_str().unwrap().into(),
            tag: "v1".into(),
            name: None,
        };
        let runner = Git::new(isolation(), None);
        let install = |installed: &[_]| fetch_and_build(&runner, &parent, &source, installed, &[]);

        commit("not rust");
        assert!(install(&[]).is_err());
        assert_eq!(fs::read_dir(&parent).unwrap().count(), 0);
        commit("fn main() {}");
        let program = install(&[]).unwrap();
        // One that is installed is left alone, one that no longer is gets replaced.
        let error = install(std::slice::from_ref(&program)).unwrap_err();
        assert!(error.contains("already exists"), "{error}");
        assert!(program.is_file());
        assert_eq!(install(&[]).unwrap(), program);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn names_the_folder_after_repository_and_tag() {
        assert_eq!(
            source_folder("git@host:team/tool.git", "v1.2", None),
            "tool-v1.2"
        );
        assert_eq!(
            source_folder("https://h/t/tool", "a/b c", None),
            "tool-a-b-c"
        );
        assert_eq!(
            source_folder("https://h/t/tool", "v1", Some("p")),
            "tool-p-v1"
        );
    }
}
