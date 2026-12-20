//! Where `HEAD` has been: the way back from a reset, rebase or deleted branch.

use super::*;
use keel_git::ReflogEntry;

/// Moves read for the list.
// shortcut: all of them on every refresh of the page; read a page at a time
// with --skip if that gets slow.
pub(in crate::view::repo) const REFLOG: usize = 100_000;
/// Moves on one page.
const PAGE: usize = 100;

impl RepoView {
    pub(in crate::view::repo) fn reflog(&self) -> &[ReflogEntry] {
        self.state
            .as_ref()
            .and_then(|state| state.reflog.as_ref())
            .and_then(|reflog| reflog.as_deref().ok())
            .unwrap_or_default()
    }

    fn reflog_row(&self, index: usize, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let entry = self.reflog().get(index)?.clone();
        let chosen = self
            .history
            .opened
            .as_ref()
            .is_some_and(|opened| opened.oid == entry.oid);
        let short = entry.oid.get(..8).unwrap_or(&entry.oid).to_owned();
        let (opened, branched, reset) = (entry.clone(), entry.oid.clone(), entry.clone());
        let muted = cx.theme().muted_foreground;
        Some(
            h_flex()
                .id(("reflog", index))
                .w_full()
                .h(px(32.))
                .px_2()
                .gap_2()
                .rounded_md()
                .cursor_pointer()
                .whitespace_nowrap()
                .when(chosen, |row| row.bg(cx.theme().accent))
                .row_hover(chosen, cx)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_commit(opened.oid.clone(), opened.subject.clone(), cx);
                }))
                .child(div().w(px(90.)).text_color(muted).child(age(entry.time)))
                .child(div().w(px(80.)).text_color(muted).child(short))
                .child(div().flex_1().min_w_0().truncate().child(entry.action))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(muted)
                        .child(entry.subject),
                )
                .child(
                    self.xsmall(("reflog-branch", index), t!("new_from_here").into())
                        .icon(icon(Lucide::GitBranchPlus))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.ask(Purpose::Branch(branched.clone()), window, cx);
                        })),
                )
                .child(
                    self.xsmall(("reflog-reset", index), t!("reset_here").into())
                        .icon(icon(Lucide::Undo2))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.confirm = Some(Confirm::Reset {
                                mode: Reset::Keep,
                                oid: reset.oid.clone(),
                                subject: reset.subject.clone(),
                            });
                            cx.notify();
                        })),
                ),
        )
    }

    pub(in crate::view::repo) fn reflog_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let total = self.reflog().len();
        let pages = total.div_ceil(PAGE).max(1);
        // The list may have shrunk since the page was chosen.
        let page = self.history.reflog_page.min(pages - 1);
        let start = page * PAGE;
        let count = (total - start).min(PAGE);
        let view = cx.entity();
        let pager = (pages > 1).then(|| {
            Pagination::new("reflog-pages")
                .total_pages(pages)
                .current_page(page + 1)
                .on_click(move |page, _, cx| {
                    view.update(cx, |this, cx| {
                        this.history.reflog_page = page - 1;
                        this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                        cx.notify();
                    })
                })
        });
        let list = match self.state.as_ref().and_then(|state| state.reflog.as_ref()) {
            Some(Err(error)) => self.note(error.clone(), cx),
            _ if count == 0 => nothing(Lucide::RotateCcwClock, t!("no_reflog")).into_any_element(),
            _ => uniform_list(
                "reflog",
                count,
                cx.processor(move |this, range: Range<usize>, _, cx| {
                    range
                        .filter_map(|index| this.reflog_row(start + index, cx))
                        .collect()
                }),
            )
            .track_scroll(&self.scroll)
            .size_full()
            .into_any_element(),
        };
        let list = panel(cx)
            .size_full()
            .child(div().flex_1().min_h_0().overflow_hidden().child(list))
            .children(pager.map(|pager| h_flex().justify_center().pt_1().child(pager)))
            .into_any_element();
        self.above_opened("reflog-height", list, cx)
    }
}
