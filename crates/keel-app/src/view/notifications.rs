//! What GitHub and GitLab want you to look at, read through their own CLI
//! (`gh`, `glab`) and the login it already has. Nothing is stored.

use crate::worker;
use std::time::{Duration, Instant};

use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use keel_git::{Git, HostNotification, TextSource};
use rust_i18n::t;

use super::Keel;
use super::style::{Lucide, RowHover as _, clickable, icon, nothing, panel, waiting};

/// A page that is shown again after this long reads again.
const STALE: Duration = Duration::from_secs(60);

/// The most that are listed.
const SHOWN: usize = 100;

#[derive(Default)]
pub(super) struct Notifications {
    items: Vec<HostNotification>,
    /// What went wrong, by service.
    errors: Vec<(&'static str, String)>,
    loading: bool,
    read: Option<Instant>,
}

impl Notifications {
    pub(super) fn unread(&self) -> usize {
        self.items.iter().filter(|item| item.unread).count()
    }

    /// Read again at the next showing, if it has been a while.
    pub(super) fn age(&mut self) {
        if self.read.is_some_and(|at| at.elapsed() > STALE) {
            self.read = None;
        }
    }
}

fn service(source: TextSource) -> &'static str {
    match source {
        TextSource::GitLab => "GitLab",
        _ => "GitHub",
    }
}

/// Only web addresses are opened.
fn web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

impl Keel {
    pub(super) fn read_notifications(&mut self, cx: &mut Context<Self>) {
        let Some(git) = self.git().cloned() else {
            return;
        };
        if self.notifications.loading {
            return;
        }
        self.notifications.loading = true;
        let (sender, receiver) = async_channel::bounded(1);
        worker::spawn(move || {
            let read = |source| (source, git.host_notifications(source));
            let both = [TextSource::GitHub, TextSource::GitLab].map(read);
            drop(sender.send_blocking(both));
        });
        cx.spawn(async move |this, cx| {
            let Ok(both) = receiver.recv().await else {
                return Ok(());
            };
            this.update(cx, |this, cx| {
                let state = &mut this.notifications;
                state.items.clear();
                state.errors.clear();
                for (source, result) in both {
                    match result {
                        Ok(items) => state.items.extend(items),
                        Err(error) => state.errors.push((service(source), error)),
                    }
                }
                state.items.sort_by(|a, b| b.time.cmp(&a.time));
                state.loading = false;
                state.read = Some(Instant::now());
                cx.notify();
            })
        })
        .detach();
        cx.notify();
    }

    pub(super) fn notifications_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if self.notifications.read.is_none() && !self.notifications.loading {
            self.read_notifications(cx);
        }
        let state = &self.notifications;
        let bar = h_flex()
            .gap_2()
            .child(
                clickable("reread-notifications")
                    .small()
                    .icon(icon(Lucide::RotateCw))
                    .tooltip(t!("refresh").to_string())
                    .accessibility_label(t!("refresh").to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.notifications.read = None;
                        this.read_notifications(cx);
                    })),
            )
            .child(t!("notifications_unread", n = state.unread()).to_string());
        let errors = state.errors.iter().map(|(name, error)| {
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(format!("{name}: {error}"))
        });
        let rows: Vec<_> = state
            .items
            .iter()
            .take(SHOWN)
            .enumerate()
            .map(|(index, item)| {
                let url = item.url.clone().filter(|url| web(url));
                let title = format!("{} · {}", service(item.source), item.repo);

                v_flex()
                    .id(("notification", index))
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .row_hover(false, cx)
                    .when_some(url, |row, url| {
                        let git = self.git().cloned();
                        let repo_url = item.repo_url.clone().filter(|url| web(url));
                        let source = item.source;

                        row.cursor_pointer().on_click(move |_, _, cx| {
                            cx.open_url(&Self::get_notification_target_url(
                                git.clone(),
                                source,
                                &url,
                                &repo_url,
                            ))
                        })
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Tag::secondary().small().child(item.kind.clone()))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .when(item.unread, |d| d.font_weight(FontWeight::SEMIBOLD))
                                    .child(item.title.clone()),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{title} · {}", item.reason)),
                    )
            })
            .collect();
        let body = if rows.is_empty() {
            if state.loading {
                waiting(t!("running"), cx).into_any_element()
            } else {
                nothing(Lucide::Bell, t!("no_notifications")).into_any_element()
            }
        } else {
            div()
                .id("notifications")
                .size_full()
                .overflow_y_scroll()
                .children(rows)
                .into_any_element()
        };
        v_flex()
            .size_full()
            .gap_2()
            .child(panel(cx).gap_1().child(bar).children(errors))
            .child(panel(cx).flex_1().min_h_0().child(body))
            .into_any_element()
    }

    fn get_notification_target_url(
        git: Option<Git>,
        source: TextSource,
        url: &str,
        fallback_url: &Option<String>,
    ) -> String {
        let Some(git) = git else {
            return url.to_string();
        };

        git.notification_target_url(source, url, fallback_url)
    }
}

#[cfg(test)]
mod tests {
    use super::web;

    #[test]
    fn opens_only_web_addresses() {
        assert!(web("https://github.com/a/b") && web("http://x"));
        assert!(!web("file:///etc/passwd") && !web("javascript:1") && !web(""));
    }
}
