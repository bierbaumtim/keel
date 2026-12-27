//! Asking about the repositories local changes kept a bulk pull from.

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::*;
use keel_git::{Action, PullMode};
use rust_i18n::t;

use super::Keel;
use super::modal::{action, frame};

/// How many changed files a repository lists.
const FILES: usize = 3;

/// What "Retry" runs: a stash is only made after asking, so not again as is.
pub(super) fn again(action: &Action) -> Action {
    match action {
        Action::PullHere { mode, stash: true } => Action::Pull(*mode),
        other => other.clone(),
    }
}

pub(super) struct Refused {
    pub(super) path: PathBuf,
    pub(super) files: Vec<PathBuf>,
    pub(super) checked: bool,
}

pub(super) struct Stash {
    pub(super) mode: PullMode,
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
        let targets = (0..self.rows.len())
            .filter(|&index| {
                let path = &self.rows[index].entry.path;
                stash
                    .repos
                    .iter()
                    .any(|repo| repo.checked && &repo.path == path)
            })
            .collect();
        let pull = Action::PullHere {
            mode: stash.mode,
            stash: true,
        };
        self.run(pull, targets, true, cx);
        cx.notify();
    }

    pub(super) fn stash_dialog(&mut self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let Some(stash) = &self.stash else {
            return dialog;
        };
        let muted = cx.theme().muted_foreground;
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
            .child(div().text_sm().child(t!("stash_pull_hint").to_string()))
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
                    .label(t!("stash_pull_run").to_string()),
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
    use super::{Action, PullMode, again};

    #[test]
    fn retrying_a_stash_pull_asks_again() {
        let stashed = Action::PullHere {
            mode: PullMode::Merge,
            stash: true,
        };
        assert_eq!(again(&stashed), Action::Pull(PullMode::Merge));
        let fetch = Action::Fetch { prune: true };
        assert_eq!(again(&fetch), fetch);
    }
}
