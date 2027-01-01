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
                    this.dialogs.confirm = Some(Confirm::DeleteBranch(again, true));
                }
            },
        );
    }

    pub(super) fn branch_row(
        &self,
        index: usize,
        reference: &Reference,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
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
        let (full, name) = (reference.full.clone(), reference.full.clone());
        let selected = self
            .selected_branch()
            .is_some_and(|chosen| chosen.full == reference.full);
        h_flex()
            .id(("branch", index))
            .debug_selector(|| format!("branch-row-{}", reference.name))
            .w_full()
            .h(px(32.))
            .px_1()
            .rounded_md()
            .when(selected, |row| row.bg(cx.theme().accent))
            .row_hover(selected, cx)
            // A cache of a remote repository is only read.
            .when(!self.remote, |row| {
                row.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pick_row(Page::Branches, name.clone(), cx);
                    }))
            })
            .gap_2()
            .child(
                Checkbox::new(("in-graph", index))
                    .cursor_pointer()
                    .checked(self.history.shown.contains(&reference.full))
                    .on_click(cx.listener(move |this, checked, _, cx| {
                        // Ticking does not select the row.
                        cx.stop_propagation();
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
    }

    /// The branch the bar acts on, while it exists.
    pub(in crate::view::repo) fn selected_branch(&self) -> Option<&Reference> {
        let full = self.chosen(Page::Branches)?;
        self.refs().iter().find(|reference| reference.full == full)
    }

    /// A new branch, and what can be done with the selected one.
    fn branch_bar(&self, cx: &mut Context<Self>) -> ActionBar {
        let mut bar = ActionBar::new("branch-actions");
        if !self.remote {
            bar = bar.button(self.act_btn(
                "new-branch",
                Lucide::GitBranchPlus,
                t!("new_branch"),
                click(cx, |this, window, cx| {
                    this.ask(Purpose::Branch("HEAD".into()), window, cx);
                }),
            ));
        }
        let Some(branch) = self.selected_branch().filter(|_| !self.remote).cloned() else {
            return bar.custom(None, |_, cx| {
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t!("graph_hint").to_string())
                    .into_any_element()
            });
        };
        let local = branch.kind == RefKind::Branch;
        let (full, name) = (branch.full, branch.name);
        bar = bar.divider();
        if !branch.head {
            // `origin/x` is switched to as `x`, which then tracks it.
            let target = match name.split_once('/') {
                Some((_, rest)) if !local => rest.to_owned(),
                _ => name.clone(),
            };
            let (merged, merged_name) = (full.clone(), name.clone());
            let (base, base_name) = (full.clone(), name.clone());
            bar = bar
                .button(self.act_btn(
                    "switch",
                    Lucide::GitBranch,
                    t!("switch"),
                    click(cx, move |this, _, cx| {
                        this.run(Action::Switch(target.clone()), cx);
                    }),
                ))
                .button(self.act_btn(
                    "merge",
                    Lucide::GitMerge,
                    "Merge…",
                    click(cx, move |this, _, cx| {
                        this.open_merge(merged.clone(), merged_name.clone(), cx);
                    }),
                ))
                .button(self.act_btn(
                    "rebase",
                    Lucide::GitCompareArrows,
                    "Rebase",
                    click(cx, move |this, _, cx| {
                        this.dialogs.confirm =
                            Some(Confirm::Rebase(base.clone(), base_name.clone()));
                        cx.notify();
                    }),
                ));
        }
        bar = bar.button(self.act_btn(
            "branch-from",
            Lucide::GitBranchPlus,
            t!("new_from_here"),
            click(cx, move |this, window, cx| {
                this.ask(Purpose::Branch(full.clone()), window, cx);
            }),
        ));
        if !local {
            return bar;
        }
        let (rename, upstream) = (name.clone(), name.clone());
        bar = bar
            .button(self.act_btn(
                "rename",
                Lucide::Pencil,
                t!("rename"),
                click(cx, move |this, window, cx| {
                    this.ask(Purpose::Rename(rename.clone()), window, cx);
                }),
            ))
            .button(self.act_btn(
                "upstream",
                Lucide::Link,
                "Upstream",
                click(cx, move |this, window, cx| {
                    this.ask(Purpose::Upstream(upstream.clone()), window, cx);
                }),
            ));
        if branch.head {
            return bar;
        }
        bar.button(self.act_btn(
            "delete",
            Lucide::Trash,
            t!("delete"),
            click(cx, move |this, _, cx| {
                this.dialogs.confirm = Some(Confirm::DeleteBranch(name.clone(), false));
                cx.notify();
            }),
        ))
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
            .child(self.branch_bar(cx))
            .child(rows)
            .into_any_element()
    }

    pub(in crate::view::repo) fn remotes(&self) -> &[Remote] {
        self.state
            .as_ref()
            .and_then(|state| state.remotes.as_deref().ok())
            .unwrap_or_default()
    }

    /// A new remote, and what can be done with the chosen one.
    fn remote_bar(&self, cx: &mut Context<Self>) -> ActionBar {
        let bar = ActionBar::new("remote-actions").button(self.act_btn(
            "new-remote",
            Lucide::Plus,
            t!("new_remote"),
            click(cx, |this, window, cx| {
                this.ask(Purpose::AddRemote, window, cx);
            }),
        ));
        let chosen = self.chosen(Page::Remotes);
        let Some(remote) = self.remotes().iter().find(|r| Some(&*r.name) == chosen) else {
            return bar;
        };
        let (rename, url, removed) = (
            remote.name.clone(),
            remote.name.clone(),
            remote.name.clone(),
        );
        bar.divider()
            .button(self.act_btn(
                "rename-remote",
                Lucide::Pencil,
                t!("rename"),
                click(cx, move |this, window, cx| {
                    this.ask(Purpose::RenameRemote(rename.clone()), window, cx);
                }),
            ))
            .button(self.act_btn(
                "remote-url",
                Lucide::Link,
                t!("change_url"),
                click(cx, move |this, window, cx| {
                    this.ask(Purpose::RemoteUrl(url.clone()), window, cx);
                }),
            ))
            .button(self.act_btn(
                "remove-remote",
                Lucide::Trash,
                t!("delete"),
                click(cx, move |this, _, cx| {
                    this.dialogs.confirm = Some(Confirm::RemoveRemote(removed.clone()));
                    cx.notify();
                }),
            ))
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
                let name = remote.name.clone();
                let chosen = self.chosen(Page::Remotes) == Some(&*name);
                let line = div().text_color(cx.theme().muted_foreground).child(address);
                self.item_row(("remote", index), chosen, name.clone(), vec![], line, cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pick_row(Page::Remotes, name.clone(), cx);
                    }))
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
            .child(self.remote_bar(cx))
            .child(rows)
            .into_any_element()
    }
}
