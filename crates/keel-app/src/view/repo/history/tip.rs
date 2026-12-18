//! What shows when the pointer rests on a commit.

use std::path::PathBuf;

use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use keel_git::{Commit, Git};

use super::{date, tag_chip};
use crate::view::repo::RepoView;
use crate::view::style::Tone;
use crate::view::viewer::markdown;

/// Longer bodies are cut: a hover cannot be scrolled.
const BODY_LINES: usize = 20;

/// Everything after the first paragraph, which is the subject.
fn body(message: &str) -> Option<String> {
    let (_, rest) = message.split_once("\n\n")?;
    let rest = rest.trim();
    let mut lines = rest.lines();
    let mut shown: Vec<&str> = lines.by_ref().take(BODY_LINES).collect();
    if lines.next().is_some() {
        shown.push("…");
    }
    (!rest.is_empty()).then(|| shown.join("\n"))
}

pub(in crate::view::repo) struct CommitTip {
    commit: Commit,
    chips: Vec<(String, Tone)>,
    /// `None` until git has answered, and for a commit of one line.
    pub(in crate::view::repo) body: Option<String>,
}

impl CommitTip {
    fn new(
        git: Git,
        repo: PathBuf,
        commit: Commit,
        chips: Vec<(String, Tone)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let oid = commit.oid.clone();
        // The head shows at once; the rest of the message follows.
        let read = cx.background_spawn(async move { git.message(&repo, &oid) });
        cx.spawn(async move |this, cx| {
            let message = read.await;
            this.update(cx, |this: &mut Self, cx| {
                this.body = message.ok().as_deref().and_then(body);
                cx.notify();
            })
        })
        .detach();
        Self {
            commit,
            chips,
            body: None,
        }
    }
}

impl Render for CommitTip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let commit = &self.commit;
        let chips: Vec<Div> = self
            .chips
            .iter()
            .map(|(name, shade)| tag_chip(name.clone(), *shade, cx))
            .collect();
        // Away from the pointer, so that it does not cover the row.
        div().p_3().child(
            v_flex()
                .max_w(px(560.))
                .p_3()
                .gap_2()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .text_color(theme.popover_foreground)
                .font_family(theme.font_family.clone())
                .shadow_lg()
                .when(!chips.is_empty(), |tip| {
                    tip.child(h_flex().gap_1().flex_wrap().children(chips))
                })
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::BOLD)
                        .child(commit.subject.clone()),
                )
                .children(self.body.clone().map(|body| {
                    markdown(format!("commit-message-{}", commit.oid).into(), body.into())
                        .scrollable(false)
                        .text_sm()
                }))
                .child(
                    v_flex()
                        .pt_2()
                        .gap_1()
                        .border_t_1()
                        .border_color(theme.border)
                        .text_xs()
                        .text_color(muted)
                        .child(format!(
                            "{} <{}> · {}",
                            commit.author,
                            commit.email,
                            date(commit.time)
                        ))
                        .child(
                            div()
                                .font_family(theme.mono_font_family.clone())
                                .child(commit.oid.clone()),
                        ),
                ),
        )
    }
}

impl RepoView {
    /// Builds the hover of `commit`; the message is read when it shows.
    pub(in crate::view::repo) fn commit_tip(
        &self,
        commit: &Commit,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        let (git, repo) = (self.git.clone(), self.path.clone());
        let (commit, chips) = (commit.clone(), self.chips(&commit.oid));
        move |_, cx| {
            let (git, repo) = (git.clone(), repo.clone());
            let (commit, chips) = (commit.clone(), chips.clone());
            cx.new(|cx| CommitTip::new(git, repo, commit, chips, cx))
                .into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BODY_LINES, body};

    #[test]
    fn takes_the_body_and_cuts_a_long_one() {
        assert_eq!(body("subject"), None);
        assert_eq!(body("two line\nsubject"), None);
        assert_eq!(body("s\n\n  \n"), None);
        assert_eq!(body("s\n\na\n\nb").as_deref(), Some("a\n\nb"));
        let long = format!("s\n\n{}", "x\n".repeat(30));
        let shown = body(&long).unwrap();
        assert_eq!(shown.lines().count(), BODY_LINES + 1);
        assert!(shown.ends_with('…'));
    }
}
