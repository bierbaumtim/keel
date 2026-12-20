//! Deleting finished branches, in one repository or many.

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use keel_git::Finished;
use rust_i18n::t;

use super::Keel;
use super::modal::{action, frame};
use super::style::{Tone, loading, tone};

pub(super) struct Branch {
    pub(super) repo: PathBuf,
    pub(super) found: Finished,
    pub(super) checked: bool,
}

#[derive(Default)]
pub(super) struct Cleanup {
    pub(super) branches: Vec<Branch>,
    errors: Vec<String>,
    /// Repositories not looked at yet.
    pub(super) left: usize,
    generation: u64,
}

pub(super) fn folder(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

impl Keel {
    /// Lists what can go in the checked repositories, or all shown.
    pub(super) fn open_cleanup(&mut self, cx: &mut Context<Self>) {
        // Worktrees share their branches: look once.
        let mut families = std::collections::HashSet::new();
        let paths: Vec<PathBuf> = self
            .targets()
            .into_iter()
            .filter_map(|index| {
                let entry = &self.rows.get(index)?.entry;
                families
                    .insert(entry.family().to_owned())
                    .then(|| entry.path.clone())
            })
            .collect();
        self.generation += 1;
        let generation = self.generation;
        self.cleanup = Some(Cleanup {
            left: paths.len(),
            generation,
            ..Default::default()
        });
        self.gather(
            paths,
            Default::default(),
            |git, repo| git.finished_branches(repo),
            move |this, repo, result| {
                let Some(cleanup) = &mut this.cleanup else {
                    return;
                };
                if cleanup.generation != generation {
                    return;
                }
                cleanup.left -= 1;
                match result {
                    Ok(found) => {
                        cleanup
                            .branches
                            .extend(found.into_iter().map(|found| Branch {
                                repo: repo.clone(),
                                // Losing commits takes a tick of its own.
                                checked: found.merged,
                                found,
                            }));
                        cleanup.branches.sort_by(|a, b| {
                            (&a.repo, &a.found.name).cmp(&(&b.repo, &b.found.name))
                        });
                    }
                    Err(error) => cleanup.errors.push(format!("{}: {error}", folder(&repo))),
                }
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn delete_checked_branches(&mut self, cx: &mut Context<Self>) {
        let Some(cleanup) = self.cleanup.take() else {
            return;
        };
        let Some(git) = self.git().cloned() else {
            return;
        };
        let chosen: Vec<(PathBuf, Finished)> = cleanup
            .branches
            .into_iter()
            .filter(|branch| branch.checked)
            .map(|branch| (branch.repo, branch.found))
            .collect();
        let task = cx.background_spawn(async move {
            let (mut done, mut errors) = (Vec::new(), Vec::new());
            for (repo, branch) in chosen {
                match git.delete_finished(&repo, &branch) {
                    // Says which commit the branch was at.
                    Ok(said) => done.push((repo, said)),
                    Err(error) => errors.push(format!("{}: {}", folder(&repo), error.trim())),
                }
            }
            (done, errors)
        });
        cx.spawn(async move |this, cx| {
            let (done, errors) = task.await;
            this.update(cx, |this, cx| {
                let text = t!("branches_deleted", n = done.len()).to_string();
                let lines: Vec<String> = std::iter::once(text)
                    .chain(
                        done.iter()
                            .map(|(repo, said)| format!("{}: {said}", folder(repo))),
                    )
                    .chain(errors.iter().cloned())
                    .collect();
                let text = lines.join("\n");
                // Stays until closed: the hashes are needed to get one back.
                this.toasts.push(match errors.is_empty() {
                    true => Notification::success(text).autohide(false),
                    false => Notification::error(text).autohide(false),
                });
                let mut repos: Vec<PathBuf> = done.into_iter().map(|(repo, _)| repo).collect();
                repos.dedup();
                this.refresh(repos, cx);
                this.refresh_repo_tab(cx);
                cx.notify();
            })
        })
        .detach();
        cx.notify();
    }

    pub(super) fn cleanup_dialog(&mut self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let Some(cleanup) = &self.cleanup else {
            return dialog;
        };
        let muted = cx.theme().muted_foreground;
        let rows: Vec<Div> = cleanup
            .branches
            .iter()
            .enumerate()
            .map(|(index, branch)| {
                let why = match (branch.found.merged, branch.found.gone) {
                    (true, true) => t!("branch_merged_gone"),
                    (true, false) => t!("branch_merged"),
                    (false, _) => t!("branch_unmerged_gone"),
                };
                h_flex()
                    .gap_2()
                    .child(
                        Checkbox::new(("finished", index))
                            .cursor_pointer()
                            .label(format!("{} · {}", folder(&branch.repo), branch.found.name))
                            .checked(branch.checked)
                            .on_click(cx.listener(move |this, checked, _, cx| {
                                if let Some(cleanup) = &mut this.cleanup
                                    && let Some(branch) = cleanup.branches.get_mut(index)
                                {
                                    branch.checked = *checked;
                                }
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .when(!branch.found.merged, |note| {
                                note.text_color(tone(Tone::Bad, cx))
                            })
                            .child(why.to_string()),
                    )
                    .child(
                        div().text_xs().text_color(muted).child(
                            branch
                                .found
                                .oid
                                .get(..8)
                                .unwrap_or(&branch.found.oid)
                                .to_owned(),
                        ),
                    )
            })
            .collect();
        let body = v_flex()
            .gap_2()
            .child(div().text_sm().child(t!("cleanup_hint").to_string()))
            .child(
                v_flex()
                    .id("finished-branches")
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .gap_1()
                    .children(rows),
            )
            .children((cleanup.left > 0).then(|| loading(t!("scanning").to_string())))
            .children(
                (cleanup.left == 0 && cleanup.branches.is_empty())
                    .then(|| div().text_color(muted).child(t!("no_finished").to_string())),
            )
            .children(cleanup.errors.iter().map(|error| {
                div()
                    .text_xs()
                    .text_color(tone(Tone::Bad, cx))
                    .child(error.clone())
            }));
        let chosen = cleanup.branches.iter().filter(|b| b.checked).count();
        let waiting = cleanup.left > 0;
        let leave = |this: &mut Self, cx: &mut Context<Self>| {
            this.cleanup = None;
            cx.notify();
        };
        let actions = vec![
            action(
                Button::new("cleanup-no").label(t!("cancel").to_string()),
                false,
                move |this, _, cx| leave(this, cx),
                cx,
            ),
            action(
                Button::new("cleanup-yes")
                    .danger()
                    .label(t!("delete_branches", n = chosen).to_string()),
                waiting || chosen == 0,
                |this: &mut Self, _, cx| this.delete_checked_branches(cx),
                cx,
            ),
        ];
        let title = t!("cleanup_branches").to_string();
        frame(dialog, title, body, actions, leave, cx).w(px(560.))
    }
}
