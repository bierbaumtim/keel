//! Where servers and repositories meet: the repository a project lies in, and
//! the question before git changes the files under a running server.

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::*;
use keel_git::Action;
use rust_i18n::t;

use super::Keel;
use super::modal::{action, frame};

/// A bulk action that waits to be confirmed.
pub(super) struct Confirm {
    pub(super) action: Action,
    pub(super) repos: Vec<PathBuf>,
    /// Running servers from these repositories.
    pub(super) servers: usize,
}

impl Keel {
    /// The listed repository `project` lies in: the nearest, so that a
    /// worktree or nested repository wins over the one around it.
    pub(super) fn repo_of(&self, project: &Path) -> Option<usize> {
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, row)| project.starts_with(&row.entry.path))
            .max_by_key(|(_, row)| row.entry.path.components().count())
            .map(|(index, _)| index)
    }

    /// Like [`Keel::run`] for several repositories, but asks first if a pull or
    /// switch would change files under a running server.
    pub(super) fn run_checked(
        &mut self,
        action: Action,
        targets: Vec<usize>,
        cx: &mut Context<Self>,
    ) {
        let changes_files = matches!(
            action,
            Action::Pull(_) | Action::Switch(_) | Action::StashSwitch(_)
        );
        // Plugins say which projects they run.
        let servers = self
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
            .filter_map(|&index| self.rows.get(index))
            .map(|row| row.entry.path.clone())
            .collect();
        self.confirm = Some(Confirm {
            action,
            repos,
            servers,
        });
        cx.notify();
    }

    pub(super) fn confirmed(&mut self, cx: &mut Context<Self>) {
        let Some(confirm) = self.confirm.take() else {
            return;
        };
        // The list may have changed while the question was open.
        let targets = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| confirm.repos.contains(&row.entry.path))
            .map(|(index, _)| index)
            .collect();
        self.run(confirm.action, targets, true, cx);
        cx.notify();
    }

    pub(super) fn confirm_dialog(&self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let Some(confirm) = &self.confirm else {
            return dialog;
        };
        let messages = self.busy_messages();
        let text = if messages.is_empty() {
            t!("servers_in_repos", n = confirm.servers).to_string()
        } else {
            format!("{}\n{}", messages.join("\n"), t!("busy_pull_note"))
        };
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
