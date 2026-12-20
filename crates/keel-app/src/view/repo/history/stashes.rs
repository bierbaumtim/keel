//! Stashes.

use super::*;
use crate::view::style::nothing;

impl RepoView {
    pub(in crate::view::repo) fn stash_list(&self) -> &[Stash] {
        self.state
            .as_ref()
            .and_then(|state| state.stashes.as_deref().ok())
            .unwrap_or_default()
    }

    pub(in crate::view::repo) fn stash(
        &mut self,
        verb: &'static str,
        stash: Stash,
        cx: &mut Context<Self>,
    ) {
        if verb == "drop" {
            self.act(
                cx,
                move |git, repo| git.stash(repo, verb, &stash),
                |_, _, _| {},
            );
        } else {
            // Conflicts are settled among the changes; the stash is kept then.
            self.may_conflict(cx, move |git, repo| git.stash(repo, verb, &stash));
        }
    }

    pub(in crate::view::repo) fn stashes_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.history.opened.as_ref().and_then(|opened| {
            self.stash_list()
                .iter()
                .find(|stash| stash.oid == opened.oid)
        });
        let rows = self
            .stash_list()
            .iter()
            .enumerate()
            .map(|(index, stash)| {
                let (oid, title) = (stash.oid.clone(), stash.message.clone());
                let muted = cx.theme().muted_foreground;
                v_flex()
                    .id(("stash", index))
                    .flex_shrink_0()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(chosen.is_some_and(|c| c.oid == stash.oid), |row| {
                        row.bg(cx.theme().accent)
                    })
                    .row_hover(chosen.is_some_and(|c| c.oid == stash.oid), cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_commit(oid.clone(), title.clone(), cx);
                    }))
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(stash.message.clone()),
                    )
                    .child(div().text_xs().text_color(muted).child(format!(
                        "{} · {}",
                        stash.selector,
                        age(stash.time)
                    )))
            })
            .collect::<Vec<_>>();
        let rows = match rows.is_empty() {
            true => nothing(Lucide::Archive, t!("no_stashes")).into_any_element(),
            false => v_flex()
                .id("stashes")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(rows)
                .into_any_element(),
        };
        let detail = match chosen {
            Some(stash) => self.stash_detail(stash, cx),
            // The list already says that there are none.
            None if self.stash_list().is_empty() => panel(cx).size_full(),
            None => panel(cx)
                .size_full()
                .child(nothing(Lucide::Archive, t!("select_stash"))),
        };
        let list = panel(cx)
            .size_full()
            .gap_2()
            .child(
                h_flex().child(
                    self.xsmall("new-stash", t!("new_stash").into())
                        .icon(icon(Lucide::Archive))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.ask(Purpose::Stash, window, cx)),
                        ),
                ),
            )
            .child(rows);
        split(
            "stashes",
            Axis::Horizontal,
            320.,
            Some(list.into_any_element()),
            detail,
            cx,
        )
        .into_any_element()
    }

    /// What can be done with a stash, above what it holds.
    pub(super) fn stash_detail(&self, stash: &Stash, cx: &mut Context<Self>) -> Div {
        let button = |id: &'static str, label: String, verb: &'static str| {
            let stash = stash.clone();
            self.small(id, label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.stash(verb, stash.clone(), cx);
                }))
        };
        let apply = button("apply", t!("apply").into(), "apply").icon(icon(Lucide::ArchiveRestore));
        let pop = button("pop", "Pop".into(), "pop").icon(icon(Lucide::PackageOpen));
        let dropped = stash.clone();
        let actions = h_flex()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .font_weight(FontWeight::BOLD)
                    .child(stash.message.clone()),
            )
            .child(apply)
            .child(pop)
            .child(
                self.small("drop", t!("delete").into())
                    .icon(icon(Lucide::Trash))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.confirm = Some(Confirm::DropStash(dropped.clone()));
                        cx.notify();
                    })),
            );
        v_flex()
            .size_full()
            .gap_2()
            .child(panel(cx).child(actions))
            .child(div().flex_1().min_h_0().children(self.opened(cx)))
    }
}
