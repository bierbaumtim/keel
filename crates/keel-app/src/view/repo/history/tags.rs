//! Tags and what their releases hold.

use super::*;
use crate::view::bar::{ActionBar, Btn, click};
use crate::view::style::{loading, nothing, waiting};
use gpui_kit::component::Size;

/// What is loaded for the selected tag.
#[derive(Default)]
pub struct Release {
    pub(in crate::view::repo) notes: Option<ReleaseText>,
    pub(in crate::view::repo) commits: Option<Result<Vec<Commit>, String>>,
}

/// shortcut: the newest commits of a release; load more if one is longer.
const RELEASE_COMMITS: usize = 100;

impl RepoView {
    /// Asks the hosting service, again if it was asked before.
    pub(in crate::view::repo) fn load_releases(&mut self, cx: &mut Context<Self>) {
        self.history.hosted = None;
        let (git, repo) = (self.git.clone(), self.path.clone());
        background(
            cx,
            move || git.hosted_releases(&repo),
            |this, result, cx| {
                this.history.hosted = Some(result);
                cx.notify();
            },
        );
        cx.notify();
    }

    pub(in crate::view::repo) fn select_tag(&mut self, tag: String, cx: &mut Context<Self>) {
        // The commit on display belongs to the tag that is left.
        self.close_opened(cx);
        if self
            .history
            .tag
            .as_ref()
            .is_some_and(|(name, _)| *name == tag)
        {
            self.history.tag = None;
            return;
        }
        self.history.tag = Some((tag.clone(), Release::default()));
        let (git, repo) = (self.git.clone(), self.path.clone());
        let name = tag.clone();
        background(
            cx,
            move || {
                let notes = git.changelog_entry(&repo, &name);
                (notes, git.release_commits(&repo, &name, RELEASE_COMMITS))
            },
            move |this, (notes, commits), cx| {
                if let Some((selected, release)) = &mut this.history.tag
                    && *selected == tag
                {
                    release.notes = notes;
                    release.commits = Some(commits);
                    cx.notify();
                }
            },
        );
        cx.notify();
    }

    /// The selected tag: what was written about it, or its commits. Each
    /// scrolls on its own, with nothing around it that could scroll too.
    pub(super) fn release(
        &self,
        tag: &Reference,
        release: &Release,
        cx: &mut Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let (push, delete) = (tag.name.clone(), tag.name.clone());
        let selected = self.history.release_tab;
        let tabs = TabBar::new("release-tabs")
            .segmented()
            .selected_index(selected)
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                this.history.release_tab = *index;
                cx.notify();
            }))
            .children(
                [t!("release_notes"), t!("commits")]
                    .into_iter()
                    .enumerate()
                    .map(|(index, label)| {
                        let label = label.to_string();
                        Tab::new()
                            .cursor_pointer()
                            .aria_label(label.clone())
                            .child(tab_label(
                                ("release-tab", index),
                                label,
                                index == selected,
                                None,
                                cx,
                            ))
                    }),
            );
        let header = h_flex()
            .gap_2()
            .child(div().font_weight(FontWeight::BOLD).child(tag.name.clone()))
            .child(div().flex_1())
            .child(tabs)
            .children((!self.remote).then(|| {
                self.button("push-tag", t!("push").into())
                    .icon(icon(Lucide::ArrowUpFromLine))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let name = push.clone();
                        this.act(cx, move |git, repo| git.push_tag(repo, &name), |_, _, _| {});
                    }))
            }))
            .children((!self.remote).then(|| {
                self.button("delete-tag", t!("delete").into())
                    .icon(icon(Lucide::Trash))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.confirm = Some(Confirm::DeleteTag(delete.clone()));
                        cx.notify();
                    }))
            }));
        let body = match selected {
            0 => self.release_notes(&tag.name, release, cx),
            _ => self.release_list(&tag.name, release, cx),
        };
        v_flex()
            .size_full()
            .gap_2()
            .child(header)
            .child(div().text_sm().text_color(muted).child(format!(
                "{} · {} · {}",
                tag.author,
                date(tag.time),
                tag.oid.chars().take(8).collect::<String>()
            )))
            .child(div().flex_1().min_h_0().text_sm().child(body))
    }

    pub(super) fn release_notes(
        &self,
        tag: &str,
        release: &Release,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hosted = match &self.history.hosted {
            Some(Ok(releases)) => releases.get(tag),
            _ => None,
        };
        let Some(notes) = hosted.or(release.notes.as_ref()) else {
            let unread = release.commits.is_none() || self.history.hosted.is_none();
            return match unread {
                true => waiting(t!("loading_release_notes"), cx).into_any_element(),
                false => nothing(Lucide::FileText, t!("no_release_notes")).into_any_element(),
            };
        };
        let source = match notes.source {
            TextSource::GitHub => "GitHub",
            TextSource::GitLab => "GitLab",
            TextSource::Changelog => "Changelog",
        };
        v_flex()
            .size_full()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(source),
            )
            .child(div().flex_1().min_h_0().child(
                markdown(format!("notes-{tag}").into(), notes.text.clone().into()).size_full(),
            ))
            .into_any_element()
    }

    pub(super) fn release_list(
        &self,
        tag: &str,
        release: &Release,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let commits = match &release.commits {
            None => return waiting(t!("loading_release_commits"), cx).into_any_element(),
            Some(Err(error)) => return self.note(error.clone(), cx).into_any_element(),
            Some(Ok(commits)) => commits,
        };
        if commits.is_empty() {
            let text = t!("no_release_commits");
            return nothing(Lucide::GitCommitHorizontal, text).into_any_element();
        }
        uniform_list(
            SharedString::from(format!("commits-{tag}")),
            commits.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                range
                    .filter_map(|index| this.release_row(index, cx))
                    .collect()
            }),
        )
        .size_full()
        .into_any_element()
    }

    fn release_row(&self, index: usize, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let (_, release) = self.history.tag.as_ref()?;
        let commit = release.commits.as_ref()?.as_ref().ok()?.get(index)?;
        let muted = cx.theme().muted_foreground;
        let (oid, title) = (commit.oid.clone(), commit.subject.clone());
        let open = self
            .history
            .opened
            .as_ref()
            .is_some_and(|opened| opened.oid == commit.oid);
        let row = h_flex()
            .id(SharedString::from(commit.oid.clone()))
            .cursor_pointer()
            .hoverable_tooltip(self.commit_tip(commit))
            .w_full()
            .h(px(ROW_HEIGHT))
            .gap_3()
            .px_1()
            .rounded_md()
            .when(open, |row| row.bg(cx.theme().accent))
            .row_hover(open, cx)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(commit.subject.clone()),
            )
            .child(div().text_color(muted).child(commit.author.clone()))
            .child(
                div()
                    .w(px(90.))
                    .text_right()
                    .text_color(muted)
                    .child(age(commit.time)),
            )
            .child(
                div()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_color(muted)
                    .child(commit.oid.chars().take(8).collect::<String>()),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_commit(oid.clone(), title.clone(), cx);
            }));
        Some(row)
    }

    pub(super) fn tag_row(
        &self,
        index: usize,
        tag: &Reference,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let name = tag.name.clone();
        let selected = self
            .history
            .tag
            .as_ref()
            .is_some_and(|(chosen, _)| *chosen == tag.name);
        let muted = cx.theme().muted_foreground;
        let line = |text: String| {
            div()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(text)
        };
        v_flex()
            .id(("tag", index))
            .w_full()
            // All rows are as tall as the first, so an empty line must count.
            .h(px(68.))
            .flex_shrink_0()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .when(selected, |row| row.bg(cx.theme().accent))
            .row_hover(selected, cx)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_tag(name.clone(), cx);
            }))
            .child(line(tag.name.clone()).font_weight(FontWeight::BOLD))
            .child(line(tag.subject.clone()).text_sm())
            .child(
                line(format!(
                    "{} · {} · {}",
                    tag.author,
                    date(tag.time),
                    tag.oid.chars().take(8).collect::<String>()
                ))
                .text_xs()
                .text_color(muted),
            )
    }

    /// Newest first.
    pub(in crate::view::repo) fn sorted_tags(&self) -> Vec<&Reference> {
        let refs = self.refs();
        self.tag_order().into_iter().map(|at| &refs[at]).collect()
    }

    /// Where the tags stand in [`RepoView::refs`], newest first.
    fn tag_order(&self) -> Vec<usize> {
        let refs = self.refs();
        let mut order: Vec<usize> = (0..refs.len())
            .filter(|&at| refs[at].kind == RefKind::Tag)
            .collect();
        order.sort_by(|&a, &b| {
            let (a, b) = (&refs[a], &refs[b]);
            b.time.cmp(&a.time).then_with(|| b.name.cmp(&a.name))
        });
        order
    }

    pub(in crate::view::repo) fn tags_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let tags = self.sorted_tags();
        let chosen = self.history.tag.as_ref().and_then(|(name, release)| {
            let tag = tags.iter().find(|tag| tag.name == *name)?;
            Some((*tag, release))
        });
        let detail = match chosen {
            Some((tag, release)) => self.release(tag, release, cx),
            // The list already says that there are none.
            None if tags.is_empty() => div(),
            None => div()
                .size_full()
                .child(nothing(Lucide::Tag, t!("select_tag"))),
        };
        let order = self.tag_order();
        let rows = uniform_list(
            "tags",
            order.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .filter_map(|index| {
                        let tag = this.refs().get(*order.get(index)?)?.clone();
                        Some(this.tag_row(index, &tag, cx))
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0();
        let rows = match tags.is_empty() {
            true => nothing(Lucide::Tag, t!("no_tags")).into_any_element(),
            false => rows.into_any_element(),
        };
        let failed = match &self.history.hosted {
            Some(Err(error)) => error.lines().next().map(str::to_owned),
            _ => None,
        };
        let asking = self.history.hosted.is_none();
        let busy = self.busy;
        let mut bar = ActionBar::new("tag-actions").size(Size::XSmall);
        if !self.remote {
            bar = bar.button(
                Btn::new(
                    "new-tag",
                    click(cx, |this, window, cx| {
                        this.ask(Purpose::Tag("HEAD".into()), window, cx);
                    }),
                )
                .icon(icon(Lucide::TagPlus))
                .text(t!("new_tag").to_string())
                .disabled(busy),
            );
        }
        bar = bar.button(
            Btn::new("releases", click(cx, |this, _, cx| this.load_releases(cx)))
                .icon(icon(Lucide::RefreshCw))
                .text(t!("reload_releases").to_string()),
        );
        if asking {
            let text = t!("loading_releases").to_string();
            bar = bar.custom(None, move |_, _| {
                loading(text.clone()).text_sm().into_any_element()
            });
        }
        bar = bar
            .custom(None, move |_, cx| {
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .children(failed.clone())
                    .into_any_element()
            })
            .spacer();
        if let Some(fold) = self.fold_button(cx) {
            bar = bar.button(fold);
        }
        let tags = split(
            "tags",
            Axis::Horizontal,
            320.,
            Some(panel(cx).size_full().child(rows).into_any_element()),
            panel(cx).size_full().child(detail),
            cx,
        );
        let body = self.above_opened("tags-height", tags.into_any_element(), cx);
        v_flex()
            .size_full()
            .gap_2()
            .child(panel(cx).child(bar))
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }
}
