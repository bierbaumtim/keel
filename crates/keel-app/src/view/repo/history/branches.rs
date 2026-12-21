//! Branches and remotes.

use super::*;
use crate::view::style::nothing;

impl RepoView {
    pub(in crate::view::repo) fn delete_branch(
        &mut self,
        name: String,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        let again = name.clone();
        self.act(
            cx,
            move |git, repo| git.delete_branch(repo, &name, force),
            // Git refuses unmerged branches; offer to insist.
            move |this, succeeded, _| {
                if !succeeded && !force {
                    this.confirm = Some(Confirm::DeleteBranch(again, true));
                }
            },
        );
    }

    pub(super) fn branch_row(
        &self,
        index: usize,
        reference: &Reference,
        cx: &mut Context<Self>,
    ) -> Div {
        let local = reference.kind == RefKind::Branch;
        let (track, shade) = match reference.track.as_str() {
            ">" => ("↑", Tone::Good),
            "<" => ("↓", Tone::Bad),
            "<>" => ("↕", Tone::Warn),
            _ => ("", Tone::Info),
        };
        let upstream = reference
            .upstream
            .as_ref()
            .map(|upstream| format!("→ {upstream}"))
            .unwrap_or_default();
        // `origin/x` is switched to as `x`, which then tracks it.
        let target = if local {
            reference.name.clone()
        } else {
            reference
                .name
                .split_once('/')
                .map_or(reference.name.clone(), |(_, name)| name.to_owned())
        };
        let full = reference.full.clone();
        let (rename, up, delete, start) = (
            reference.name.clone(),
            reference.name.clone(),
            reference.name.clone(),
            reference.full.clone(),
        );
        h_flex()
            .w_full()
            .h(px(32.))
            .px_1()
            .rounded_md()
            .row_hover(false, cx)
            .gap_2()
            .child(
                Checkbox::new(("in-graph", index))
                    .cursor_pointer()
                    .checked(self.history.shown.contains(&reference.full))
                    .on_click(cx.listener(move |this, checked, _, cx| {
                        if *checked {
                            this.history.shown.insert(full.clone());
                        } else {
                            this.history.shown.remove(&full);
                        }
                        this.history.first_page();
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .when(reference.head, |name| name.font_weight(FontWeight::BOLD))
                    .child(reference.name.clone()),
            )
            .child(div().text_color(tone(shade, cx)).child(track))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{upstream}  {}", reference.subject)),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{} · {}", reference.author, age(reference.time))),
            )
            .children((!reference.head && !self.remote).then(|| {
                let (full, name) = (reference.full.clone(), reference.name.clone());
                self.xsmall(("merge", index), "Merge…".into())
                    .icon(icon(Lucide::GitMerge))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_merge(full.clone(), name.clone(), cx);
                    }))
            }))
            .children((!reference.head && !self.remote).then(|| {
                let (full, name) = (reference.full.clone(), reference.name.clone());
                self.xsmall(("rebase", index), "Rebase".into())
                    .icon(icon(Lucide::GitCompareArrows))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.confirm = Some(Confirm::Rebase(full.clone(), name.clone()));
                        cx.notify();
                    }))
            }))
            .children((!reference.head && !self.remote).then(|| {
                self.xsmall(("switch", index), t!("switch").into())
                    .icon(icon(Lucide::GitBranch))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.run(Action::Switch(target.clone()), cx);
                    }))
            }))
            .children((!self.remote).then(|| {
                self.xsmall(("branch-from", index), t!("new_from_here").into())
                    .icon(icon(Lucide::GitBranchPlus))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ask(Purpose::Branch(start.clone()), window, cx);
                    }))
            }))
            .children((local && !self.remote).then(|| {
                self.xsmall(("rename", index), t!("rename").into())
                    .icon(icon(Lucide::Pencil))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ask(Purpose::Rename(rename.clone()), window, cx);
                    }))
            }))
            .children((local && !self.remote).then(|| {
                self.xsmall(("upstream", index), "Upstream".into())
                    .icon(icon(Lucide::Link))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ask(Purpose::Upstream(up.clone()), window, cx);
                    }))
            }))
            .children((local && !reference.head && !self.remote).then(|| {
                self.xsmall(("delete", index), t!("delete").into())
                    .icon(icon(Lucide::Trash))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.confirm = Some(Confirm::DeleteBranch(delete.clone(), false));
                        cx.notify();
                    }))
            }))
    }

    pub(in crate::view::repo) fn branches_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let shown: Vec<usize> = self
            .refs()
            .iter()
            .enumerate()
            .filter(|(_, reference)| reference.kind != RefKind::Tag)
            .map(|(at, _)| at)
            .collect();
        let rows = uniform_list(
            "branches",
            shown.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .filter_map(|index| {
                        let reference = this.refs().get(*shown.get(index)?)?.clone();
                        Some(this.branch_row(index, &reference, cx))
                    })
                    .collect()
            }),
        )
        .flex_1()
        .min_h_0();
        let rows = match self
            .refs()
            .iter()
            .all(|reference| reference.kind == RefKind::Tag)
        {
            true => nothing(Lucide::GitBranch, t!("no_branches")).into_any_element(),
            false => rows.into_any_element(),
        };
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .children((!self.remote).then(|| {
                        self.xsmall("new-branch", t!("new_branch").into())
                            .icon(icon(Lucide::GitBranchPlus))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.ask(Purpose::Branch("HEAD".into()), window, cx);
                            }))
                    }))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(t!("graph_hint").to_string()),
                    ),
            )
            .child(rows)
            .into_any_element()
    }

    pub(in crate::view::repo) fn remotes(&self) -> &[Remote] {
        self.state
            .as_ref()
            .and_then(|state| state.remotes.as_deref().ok())
            .unwrap_or_default()
    }

    pub(in crate::view::repo) fn remotes_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self
            .remotes()
            .iter()
            .enumerate()
            .map(|(index, remote)| {
                let address = match &remote.push_url {
                    Some(push) => format!("{}  ·  Push: {push}", remote.url),
                    None => remote.url.clone(),
                };
                let (rename, url, removed) = (
                    remote.name.clone(),
                    remote.name.clone(),
                    remote.name.clone(),
                );
                h_flex()
                    .gap_2()
                    .py_1()
                    .px_1()
                    .rounded_md()
                    .row_hover(false, cx)
                    .child(remote.name.clone())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_color(cx.theme().muted_foreground)
                            .child(address),
                    )
                    .child(
                        self.xsmall(("rename-remote", index), t!("rename").into())
                            .icon(icon(Lucide::Pencil))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.ask(Purpose::RenameRemote(rename.clone()), window, cx);
                            })),
                    )
                    .child(
                        self.xsmall(("remote-url", index), t!("change_url").into())
                            .icon(icon(Lucide::Link))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.ask(Purpose::RemoteUrl(url.clone()), window, cx);
                            })),
                    )
                    .child(
                        self.xsmall(("remove-remote", index), t!("delete").into())
                            .icon(icon(Lucide::Trash))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm = Some(Confirm::RemoveRemote(removed.clone()));
                                cx.notify();
                            })),
                    )
            })
            .collect::<Vec<_>>();
        let rows = match rows.is_empty() {
            true => nothing(Lucide::Cloud, t!("no_remotes")).into_any_element(),
            false => v_flex()
                .id("remotes")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(rows)
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex().child(
                    self.xsmall("new-remote", t!("new_remote").into())
                        .icon(icon(Lucide::Plus))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.ask(Purpose::AddRemote, window, cx);
                        })),
                ),
            )
            .child(rows)
            .into_any_element()
    }
}
