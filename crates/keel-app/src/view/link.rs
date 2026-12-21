//! Where servers and repositories meet: the repository a project lies in, and
//! the question before git changes the files under a running server.

use crate::view::style::clickable;
use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::{Sizable as _, h_flex};
use gpui_kit::*;
use keel_git::Action;
use rust_i18n::t;

use super::Keel;
use super::modal::{action, frame};
use super::shell::{Tab, badge};
use super::style::tone;

/// A bulk action that waits to be confirmed.
pub(super) struct Confirm {
    action: Action,
    repos: Vec<PathBuf>,
    /// Running servers from these repositories.
    pub(super) servers: usize,
}

impl Keel {
    /// The listed repository `project` lies in: the nearest, so that a
    /// worktree or nested repository wins over the one around it.
    fn repo_of(&self, project: &Path) -> Option<usize> {
        (0..self.rows.len())
            .filter(|&index| project.starts_with(&self.rows[index].entry.path))
            .max_by_key(|&index| self.rows[index].entry.path.components().count())
    }

    /// Branch and changes of the project's repository, leading to it.
    pub(super) fn repo_link(&self, project: &Path, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = &self.rows[self.repo_of(project)?];
        let path = row.entry.path.clone();
        let branch = row.branch();
        let label = if branch.is_empty() {
            row.entry.name()
        } else {
            format!("{} · {branch}", row.entry.name())
        };
        let marks: Vec<_> = badge(row)
            .into_iter()
            .map(|(text, shade)| div().text_color(tone(shade, cx)).child(text))
            .collect();
        let open = cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| {
            // Not also the row it is in.
            cx.stop_propagation();
            this.open_tab(Tab::Repo(path.clone()), window, cx);
        });
        Some(
            h_flex()
                .gap_1()
                .min_w_0()
                .text_xs()
                .child(
                    clickable(SharedString::from(format!("repo {}", project.display())))
                        .link()
                        .xsmall()
                        .label(label)
                        .on_click(open),
                )
                .children(marks)
                .into_any_element(),
        )
    }

    /// Like [`Keel::run`] for several repositories, but asks first if a pull or
    /// switch would change files under a running server.
    pub(super) fn run_checked(
        &mut self,
        action: Action,
        targets: Vec<usize>,
        cx: &mut Context<Self>,
    ) {
        let changes_files = matches!(action, Action::Pull(_) | Action::Switch(_));
        let servers = self
            .config
            .servers
            .iter()
            .filter(|server| self.server_state(&server.path, cx).active())
            .filter(|server| {
                self.repo_of(&server.path)
                    .is_some_and(|repo| targets.contains(&repo))
            })
            .count();
        // Servers of plugins say which projects they run.
        let servers = servers
            + self
                .busy_plugin_paths()
                .iter()
                .filter(|path| {
                    self.repo_of(path)
                        .is_some_and(|repo| targets.contains(&repo))
                })
                .count();
        if !changes_files || servers == 0 {
            return self.run(action, targets, true, cx);
        }
        let repos = targets
            .iter()
            .map(|&index| self.rows[index].entry.path.clone())
            .collect();
        self.confirm = Some(Confirm {
            action,
            repos,
            servers,
        });
        cx.notify();
    }

    fn confirmed(&mut self, cx: &mut Context<Self>) {
        let Some(confirm) = self.confirm.take() else {
            return;
        };
        // The list may have changed while the question was open.
        let targets = (0..self.rows.len())
            .filter(|&index| confirm.repos.contains(&self.rows[index].entry.path))
            .collect();
        self.run(confirm.action, targets, true, cx);
        cx.notify();
    }

    pub(super) fn confirm_dialog(&self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let Some(confirm) = &self.confirm else {
            return dialog;
        };
        let text = t!("servers_in_repos", n = confirm.servers).to_string();
        let leave = |this: &mut Self, cx: &mut Context<Self>| {
            this.confirm = None;
            cx.notify();
        };
        let actions = vec![
            action(
                Button::new("confirm-cancel").label(t!("cancel").to_string()),
                false,
                move |this, _, cx| leave(this, cx),
                cx,
            ),
            action(
                Button::new("confirm-run")
                    .primary()
                    .label(t!("continue").to_string()),
                false,
                |this: &mut Self, _, cx| this.confirmed(cx),
                cx,
            ),
        ];
        frame(
            dialog,
            t!("servers_running_title").into(),
            text,
            actions,
            leave,
            cx,
        )
        .w(px(440.))
    }
}
