//! Tags and what their releases hold.

use super::*;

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
        let header = h_flex()
            .gap_2()
            .child(div().font_weight(FontWeight::BOLD).child(tag.name.clone()))
            .child(div().flex_1())
            .child(
                self.small("push-tag", t!("push").into())
                    .icon(icon(Lucide::ArrowUpFromLine))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let name = push.clone();
                        this.act(cx, move |git, repo| git.push_tag(repo, &name), |_, _, _| {});
                    })),
            )
            .child(
                self.small("delete-tag", t!("delete").into())
                    .icon(icon(Lucide::Trash))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.confirm = Some(Confirm::DeleteTag(delete.clone()));
                        cx.notify();
                    })),
            );
        let selected = self.history.release_tab;
        let tabs = TabBar::new("release-tabs")
            .segmented()
            .w_full()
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
                        Tab::new().aria_label(label.clone()).child(tab_label(
                            ("release-tab", index),
                            label,
                            index == selected,
                            None,
                            cx,
                        ))
                    }),
            );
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
            .child(tabs)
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
            let waiting = release.commits.is_none() || self.history.hosted.is_none();
            let text = match waiting {
                true => "…".into(),
                false => t!("no_release_notes").into(),
            };
            return self.note(text, cx).into_any_element();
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
        let muted = cx.theme().muted_foreground;
        let commits = match &release.commits {
            None => return self.note("…".into(), cx).into_any_element(),
            Some(Err(error)) => return self.note(error.clone(), cx).into_any_element(),
            Some(Ok(commits)) => commits,
        };
        let rows = commits.iter().map(|commit| {
            let (oid, title) = (commit.oid.clone(), commit.subject.clone());
            let open = self
                .history
                .opened
                .as_ref()
                .is_some_and(|opened| opened.oid == commit.oid);
            h_flex()
                .id(SharedString::from(commit.oid.clone()))
                .tooltip(self.commit_tip(commit))
                .flex_shrink_0()
                .h(px(ROW_HEIGHT))
                .gap_3()
                .px_1()
                .rounded_md()
                .when(open, |row| row.bg(cx.theme().accent))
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
                }))
        });
        v_flex()
            .id(SharedString::from(format!("commits-{tag}")))
            .size_full()
            .overflow_y_scroll()
            .children(rows)
            .into_any_element()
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
            // All rows are as tall as the first, so an empty line must count.
            .h(px(68.))
            .flex_shrink_0()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .when(selected, |row| row.bg(cx.theme().accent))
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
        let mut tags: Vec<_> = self
            .refs()
            .iter()
            .filter(|reference| reference.kind == RefKind::Tag)
            .collect();
        tags.sort_by(|a, b| b.time.cmp(&a.time).then_with(|| b.name.cmp(&a.name)));
        tags
    }

    pub(in crate::view::repo) fn tags_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let tags = self.sorted_tags();
        let chosen = self.history.tag.as_ref().and_then(|(name, release)| {
            let tag = tags.iter().find(|tag| tag.name == *name)?;
            Some((*tag, release))
        });
        let detail = match chosen {
            Some((tag, release)) => self.release(tag, release, cx),
            None => div().child(self.note(t!("select_tag").into(), cx)),
        };
        let order: Vec<String> = tags.iter().map(|tag| tag.full.clone()).collect();
        let rows = uniform_list(
            "tags",
            order.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .filter_map(|index| {
                        let full = order.get(index)?;
                        let tag = this.refs().iter().find(|tag| tag.full == *full)?.clone();
                        Some(this.tag_row(index, &tag, cx))
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0();
        let folded = self.folded();
        let asked = match &self.history.hosted {
            None => Some("…".to_owned()),
            Some(Err(error)) => error.lines().next().map(str::to_owned),
            Some(Ok(_)) => None,
        };
        let bar = h_flex()
            .gap_2()
            .child(
                self.small("new-tag", t!("new_tag").into())
                    .icon(icon(Lucide::TagPlus))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.ask(Purpose::Tag("HEAD".into()), window, cx);
                    })),
            )
            .child(
                Button::new("releases")
                    .icon(icon(Lucide::RefreshCw))
                    .xsmall()
                    .label(t!("reload_releases").to_string())
                    .on_click(cx.listener(|this, _, _, cx| this.load_releases(cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .children(asked),
            )
            .children(self.fold_button(cx));
        v_flex()
            .size_full()
            .gap_2()
            .child(panel(cx).child(bar))
            .children((!folded).then(|| {
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .gap_2()
                    .child(panel(cx).w(px(320.)).h_full().flex_shrink_0().child(rows))
                    .child(panel(cx).flex_1().min_w_0().h_full().child(detail))
            }))
            .children(self.opened(cx).map(|detail| {
                match folded {
                    true => div().flex_1().min_h_0(),
                    false => div().h(relative(0.55)),
                }
                .child(detail)
            }))
            .into_any_element()
    }
}
