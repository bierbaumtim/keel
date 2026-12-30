//! Asking about the repositories local changes kept a bulk pull or switch from.

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::*;
use keel_git::Action;
use rust_i18n::t;

use super::Keel;
use super::modal::{action, frame};

/// How many changed files a repository lists.
const FILES: usize = 3;

/// The same action with the local changes set aside, once the user agreed.
pub(super) fn stashing(action: &Action) -> Option<Action> {
    match action {
        Action::Pull(mode) | Action::PullHere { mode, .. } => Some(Action::PullHere {
            mode: *mode,
            stash: true,
        }),
        Action::Switch(branch) | Action::StashSwitch(branch) => {
            Some(Action::StashSwitch(branch.clone()))
        }
        Action::Fetch { .. } | Action::UpdateSubmodules => None,
    }
}

/// What "Retry" runs: a stash is only made after asking, so not again as is.
pub(super) fn again(action: &Action) -> Action {
    match action {
        Action::PullHere { mode, stash: true } => Action::Pull(*mode),
        Action::StashSwitch(branch) => Action::Switch(branch.clone()),
        other => other.clone(),
    }
}

pub(super) struct Refused {
    pub(super) path: PathBuf,
    pub(super) files: Vec<PathBuf>,
    pub(super) checked: bool,
}

pub(super) struct Stash {
    /// What to run for the ticked ones.
    pub(super) then: Action,
    pub(super) repos: Vec<Refused>,
}

impl Keel {
    pub(super) fn stash_confirmed(&mut self, cx: &mut Context<Self>) {
        // A run under way would drop this one, and the question with it.
        if self.running.is_some() {
            return;
        }
        let Some(stash) = self.stash.take() else {
            return;
        };
        let targets = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                let path = &row.entry.path;
                stash
                    .repos
                    .iter()
                    .any(|repo| repo.checked && &repo.path == path)
            })
            .map(|(index, _)| index)
            .collect();
        self.run(stash.then, targets, true, cx);
        cx.notify();
    }

    pub(super) fn stash_dialog(&mut self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let Some(stash) = &self.stash else {
            return dialog;
        };
        let muted = cx.theme().muted_foreground;
        let (hint, run) = match stash.then {
            Action::StashSwitch(_) => ("stash_switch_hint", "stash_switch_run"),
            _ => ("stash_pull_hint", "stash_pull_run"),
        };
        let rows: Vec<Div> = stash
            .repos
            .iter()
            .enumerate()
            .map(|(index, repo)| {
                let name = repo.path.file_name().unwrap_or_default().to_string_lossy();
                let mut files: Vec<String> = repo
                    .files
                    .iter()
                    .take(FILES)
                    .map(|file| file.display().to_string())
                    .collect();
                if repo.files.len() > FILES {
                    files.push(t!("more", n = repo.files.len() - FILES).to_string());
                }
                v_flex()
                    .child(
                        Checkbox::new(("refused", index))
                            .cursor_pointer()
                            .label(name.into_owned())
                            .checked(repo.checked)
                            .on_click(cx.listener(move |this, checked, _, cx| {
                                if let Some(stash) = &mut this.stash
                                    && let Some(repo) = stash.repos.get_mut(index)
                                {
                                    repo.checked = *checked;
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .pl_6()
                            .text_xs()
                            .text_color(muted)
                            .child(files.join(", ")),
                    )
            })
            .collect();
        let body = v_flex()
            .gap_2()
            .child(div().text_sm().child(t!(hint).to_string()))
            .child(
                v_flex()
                    .id("refused-repos")
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .gap_2()
                    .children(rows),
            );
        let none = !stash.repos.iter().any(|repo| repo.checked);
        let leave = |this: &mut Self, cx: &mut Context<Self>| {
            this.stash = None;
            cx.notify();
        };
        let actions = vec![
            action(
                Button::new("stash-no").label(t!("cancel").to_string()),
                false,
                move |this, _, cx| leave(this, cx),
                cx,
            ),
            action(
                Button::new("stash-yes")
                    .primary()
                    .label(t!(run).to_string()),
                none,
                |this: &mut Self, _, cx| this.stash_confirmed(cx),
                cx,
            ),
        ];
        let title = t!("stash_pull_title").to_string();
        frame(dialog, title, body, actions, leave, cx).w(px(520.))
    }
}

#[cfg(test)]
mod tests {
    use keel_git::PullMode;

    use super::{Action, again};

    #[test]
    fn retrying_a_stash_pull_asks_again() {
        let stashed = Action::PullHere {
            mode: PullMode::Merge,
            stash: true,
        };
        assert_eq!(again(&stashed), Action::Pull(PullMode::Merge));
        let switched = Action::StashSwitch("x".into());
        assert_eq!(again(&switched), Action::Switch("x".into()));
        let fetch = Action::Fetch { prune: true };
        assert_eq!(again(&fetch), fetch);
    }
}
