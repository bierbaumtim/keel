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
                let on = chosen.is_some_and(|c| c.oid == stash.oid);
                let line = div().text_color(cx.theme().muted_foreground).child(format!(
                    "{} · {}",
                    stash.selector,
                    age(stash.time)
                ));
                self.item_row(("stash", index), on, title.clone(), vec![], line, cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_commit(oid.clone(), title.clone(), cx);
                    }))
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
        let bar = ActionBar::new("stash-actions").button(self.act_btn(
            "new-stash",
            Lucide::Archive,
            t!("new_stash"),
            click(cx, |this, window, cx| this.ask(Purpose::Stash, window, cx)),
        ));
        let list = panel(cx).size_full().gap_2().child(bar).child(rows);
        // Like the changes: the files stand below the list, the diff beside both.
        let (list, detail) = match chosen {
            Some(stash) => {
                let files = self.opened_files(cx).unwrap_or_else(div);
                let list = list.into_any_element();
                let both = split("stash-files", Axis::Vertical, 280., Some(list), files, cx);
                (both.into_any_element(), self.stash_detail(stash, cx))
            }
            // The list already says that there are none.
            None if self.stash_list().is_empty() => {
                (list.into_any_element(), panel(cx).size_full())
            }
            None => {
                let hint = nothing(Lucide::Archive, t!("select_stash"));
                (list.into_any_element(), panel(cx).size_full().child(hint))
            }
        };
        split("stashes", Axis::Horizontal, 320., Some(list), detail, cx).into_any_element()
    }

    /// What can be done with a stash, above the diff of its chosen file.
    fn stash_detail(&self, stash: &Stash, cx: &mut Context<Self>) -> Div {
        let button = |id: &'static str, label: String, verb: &'static str| {
            let stash = stash.clone();
            self.button(id, label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.stash(verb, stash.clone(), cx);
                }))
        };
        let apply = button("apply", t!("apply").into(), "apply")
            .primary()
            .icon(icon(Lucide::ArchiveRestore));
        let pop = button("pop", "Pop".into(), "pop").icon(icon(Lucide::PackageOpen));
        let dropped = stash.clone();
        let drop = self
            .button("drop", t!("delete").into())
            .icon(icon(Lucide::Trash))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.dialogs.confirm = Some(Confirm::DropStash(dropped.clone()));
                cx.notify();
            }));
        let line = format!("{} · {}", stash.selector, age(stash.time));
        panel(cx)
            .size_full()
            .gap_2()
            .child(
                self.heading(stash.message.clone(), line, cx)
                    .child(apply)
                    .child(pop)
                    .child(drop),
            )
            .child(div().h(px(1.)).flex_shrink_0().bg(cx.theme().border))
            .child(self.viewer_bar(cx))
            .child(div().flex_1().min_h_0().child(self.viewer(cx)))
    }
}
