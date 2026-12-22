//! What shows when the pointer rests on a commit.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::avatar::Avatar;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use keel_git::{Commit, Git};
use rust_i18n::t;

use super::{date, tag_chip};
use crate::view::repo::RepoView;
use crate::view::schema::escape;
use crate::view::style::{Lucide, Tone, clickable, icon};
use crate::view::viewer::markdown;

/// One line of the hover that can be selected and copied.
fn line(part: &str, oid: &str, text: &str) -> TextView {
    let id = format!("commit-{part}-{oid}");
    markdown(id.into(), escape(text).into()).scrollable(false)
}

/// A longer message scrolls.
const BODY_HEIGHT: f32 = 320.;

/// Everything after the first paragraph, which is the subject.
fn body(message: &str) -> Option<String> {
    let (_, rest) = message.split_once("\n\n")?;
    let rest = rest.trim();
    (!rest.is_empty()).then(|| rest.to_owned())
}

fn image(bytes: Vec<u8>) -> Option<Arc<Image>> {
    let format = match bytes.get(..2)? {
        [0x89, b'P'] => ImageFormat::Png,
        [0xff, 0xd8] => ImageFormat::Jpeg,
        [b'G', b'I'] => ImageFormat::Gif,
        _ => return None,
    };
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

pub(in crate::view::repo) struct CommitTip {
    commit: Commit,
    chips: Vec<(String, Tone)>,
    /// `None` shows the author's initials.
    avatar: Option<Arc<Image>>,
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
        let (hub, path, author) = (git.clone(), repo.clone(), commit.clone());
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
        let read = cx.background_spawn(async move { hub.avatar(&path, &author).and_then(image) });
        cx.spawn(async move |this, cx| {
            let avatar = read.await;
            this.update(cx, |this: &mut Self, cx| {
                this.avatar = avatar;
                cx.notify();
            })
        })
        .detach();
        Self {
            commit,
            chips,
            avatar: None,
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
        let full = commit.oid.clone();
        let short: String = commit.oid.chars().take(7).collect();
        // Away from the pointer, so that it does not cover the row.
        div().p_3().child(
            v_flex()
                // A click on the card must not reach the row underneath.
                .occlude()
                .debug_selector(|| "commit-tip".into())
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
                .child(
                    h_flex()
                        .gap_2()
                        .pb_2()
                        .border_b_1()
                        .border_color(theme.border)
                        .child({
                            let avatar = Avatar::new().name(commit.author.clone()).small();
                            match &self.avatar {
                                Some(image) => avatar.src(image.clone()),
                                None => avatar,
                            }
                        })
                        // A text view does not take the color of its parent.
                        .child(
                            line("author", &commit.oid, &commit.author)
                                .font_weight(FontWeight::MEDIUM),
                        )
                        .child(
                            line("author-mail", &commit.oid, &format!("<{}>", commit.email))
                                .text_color(muted),
                        ),
                )
                .when(!chips.is_empty(), |tip| {
                    tip.child(h_flex().gap_1().flex_wrap().children(chips))
                })
                .child(
                    div()
                        .text_lg()
                        .child(line("subject", &commit.oid, &commit.subject)),
                )
                .children(self.body.clone().map(|body| {
                    v_flex()
                        .max_h(px(BODY_HEIGHT))
                        .overflow_y_scrollbar()
                        .child(
                            // Room for the scrollbar beside the text.
                            div().pr_3().debug_selector(|| "commit-body".into()).child(
                                markdown(
                                    format!("commit-message-{}", commit.oid).into(),
                                    body.into(),
                                )
                                .scrollable(false)
                                .text_base(),
                            ),
                        )
                }))
                .child(
                    h_flex()
                        .pt_2()
                        .gap_2()
                        .justify_between()
                        .border_t_1()
                        .border_color(theme.border)
                        .text_sm()
                        .text_color(muted)
                        .child(line("date", &commit.oid, &date(commit.time)).text_color(muted))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(icon(Lucide::GitCommitHorizontal))
                                .child(
                                    div()
                                        .font_family(theme.mono_font_family.clone())
                                        .child(line("oid", &commit.oid, &short).text_color(muted)),
                                )
                                .child(div().w(px(1.)).h_4().bg(theme.border))
                                .child(
                                    clickable(SharedString::from(format!("copy-{full}")))
                                        .ghost()
                                        .xsmall()
                                        .icon(icon(Lucide::Copy))
                                        .tooltip(t!("copy").to_string())
                                        .accessibility_label(t!("copy").to_string())
                                        .on_click(move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                full.clone(),
                                            ))
                                        }),
                                ),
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
    use gpui_kit::{ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px};
    use keel_git::Commit;

    use super::{BODY_HEIGHT, CommitTip, body};

    #[test]
    fn takes_the_body() {
        assert_eq!(body("subject"), None);
        assert_eq!(body("two line\nsubject"), None);
        assert_eq!(body("s\n\n  \n"), None);
        assert_eq!(body("s\n\na\n\nb").as_deref(), Some("a\n\nb"));
    }

    #[gpui_kit::test]
    fn a_long_message_scrolls(cx: &mut TestAppContext) {
        cx.update(gpui_kit::component::init);
        let window = cx.add_window(|_, _| CommitTip {
            commit: Commit {
                oid: "0".repeat(40),
                parents: Vec::new(),
                author: "a".into(),
                email: "a@example.com".into(),
                time: 0,
                subject: "s".into(),
            },
            chips: Vec::new(),
            avatar: None,
            body: Some("line\n\n".repeat(60)),
        });
        let cx = &mut VisualTestContext::from_window(*window, cx);
        cx.run_until_parked();
        let card = cx.debug_bounds("commit-tip").unwrap();
        let before = cx.debug_bounds("commit-body").unwrap();
        assert!(before.size.height > px(BODY_HEIGHT));
        assert!(card.size.height < before.size.height);

        cx.simulate_event(ScrollEvent {
            position: card.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(-200.))),
            ..Default::default()
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("commit-body").unwrap().top() < before.top());
    }
}
