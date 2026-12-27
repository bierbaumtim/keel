//! What the keyboard and the command center can do in a repository.

use gpui_kit::component::dialog::Dialog;
use gpui_kit::*;
use keel_git::{Action, Area, Kind, RefKind};

use super::history::PAGE;
use super::history::Page;
use super::render::Entry;
use super::tree::Node;
use super::{RepoModal, RepoView};

/// The position `delta` away from `current`; without one, the first or the last.
/// Where to take a repository tab that is opened from outside.
pub enum Reveal {
    File(std::path::PathBuf),
    Commit(String, String),
}

pub(in crate::view) fn moved(current: Option<usize>, delta: isize, count: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    Some(match current {
        Some(at) => at.saturating_add_signed(delta).min(last),
        None if delta < 0 => last,
        None => 0,
    })
}

impl RepoView {
    pub(in crate::view) fn reveal(&mut self, what: Reveal, cx: &mut Context<Self>) {
        match what {
            Reveal::File(path) => {
                self.show_page(Page::Files, cx);
                self.load_chosen(path, cx);
            }
            Reveal::Commit(oid, title) => {
                self.show_page(Page::History, cx);
                self.open_commit(oid, title, cx);
            }
        }
    }

    /// The changed file on display.
    #[cfg(test)]
    pub(in crate::view) fn selection(&self) -> Option<std::path::PathBuf> {
        self.selected.as_ref().map(|(path, _)| path.clone())
    }

    #[cfg(test)]
    pub(in crate::view) fn show_message(&mut self, cx: &mut Context<Self>) {
        self.history.show_message = true;
        cx.notify();
    }

    #[cfg(test)]
    pub(in crate::view) fn has_opened(&self) -> bool {
        self.history.opened.is_some()
    }

    #[cfg(test)]
    pub(in crate::view) fn change_count(&self) -> usize {
        self.changes().len()
    }

    pub(in crate::view) fn page_titles(&self) -> Vec<String> {
        self.page_labels()
    }

    pub(in crate::view) fn go_to_page(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(page) = self.pages().get(index) {
            self.show_page(*page, cx);
        }
    }

    /// Local branches that can be switched to.
    pub(in crate::view) fn other_branches(&self) -> Vec<String> {
        self.refs()
            .iter()
            .filter(|reference| reference.kind == RefKind::Branch && !reference.head)
            .map(|reference| reference.name.clone())
            .collect()
    }

    pub(in crate::view) fn command(&mut self, action: Action, cx: &mut Context<Self>) {
        self.run(action, cx);
    }

    pub(in crate::view) fn command_push(&mut self, cx: &mut Context<Self>) {
        self.push(false, cx);
    }

    pub(in crate::view) fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// The dialog to show; the one `escape` would close.
    pub(in crate::view) fn modal(&self) -> Option<RepoModal> {
        [
            self.confirm.is_some().then_some(RepoModal::Confirm),
            self.history.ask.is_some().then_some(RepoModal::Ask),
            self.merge.is_some().then_some(RepoModal::Merge),
            self.rebase.is_some().then_some(RepoModal::Rebase),
            self.three.is_some().then_some(RepoModal::ThreeWay),
            self.sparse.is_some().then_some(RepoModal::Sparse),
        ]
        .into_iter()
        .flatten()
        .next()
    }

    pub(in crate::view) fn dialog(
        &mut self,
        kind: RepoModal,
        dialog: Dialog,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        match kind {
            RepoModal::Confirm => self.confirm_dialog(dialog, cx),
            RepoModal::Ask => self.ask_dialog(dialog, cx),
            RepoModal::Merge => self.merge_dialog(dialog, window, cx),
            RepoModal::Rebase => self.rebase_dialog(dialog, window, cx),
            RepoModal::Sparse => self.sparse_dialog(dialog, cx),
            RepoModal::ThreeWay => self.three_dialog(dialog, window, cx),
        }
    }

    pub(in crate::view) fn dialog_open(&self) -> bool {
        self.confirm.is_some()
            || self.history.ask.is_some()
            || self.merge.is_some()
            || self.rebase.is_some()
            || self.sparse.is_some()
            || self.three.is_some()
    }

    /// Closes what lies on top: a dialog, else the details on display.
    pub(in crate::view) fn escape(&mut self, cx: &mut Context<Self>) {
        if self.confirm.take().is_some()
            || self.close_three(cx)
            || self.history.ask.take().is_some()
            || self.sparse.take().is_some()
            || self.close_merge(cx).is_some()
            || self.rebase.take().is_some()
        {
        } else if self.inspect.is_some() {
            self.close_inspect(cx);
        } else if self.history.opened.is_some() && self.history.page != Page::Stashes {
            self.close_opened(cx);
        }
        cx.notify();
    }

    /// Moves the selection of the list on the page.
    pub(in crate::view) fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.dialog_open() || self.inspect.is_some() {
            return;
        }
        match self.history.page {
            Page::Changes => {
                let rows = self.ensure_change_rows();
                let files: Vec<_> = rows
                    .iter()
                    .enumerate()
                    .filter_map(|(row, entry)| match entry {
                        Entry::File(area, change, ..) => Some((row, *area, &change.path)),
                        _ => None,
                    })
                    .collect();
                let current = self.selected.as_ref().and_then(|(path, area)| {
                    files
                        .iter()
                        .position(|(_, of, file)| of == area && *file == path)
                });
                if let Some(next) = moved(current, delta, files.len())
                    && Some(next) != current
                {
                    let (row, area, path) = files[next];
                    self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
                    self.select(path.clone(), area, cx);
                }
            }
            Page::History => {
                let current = self.history.opened.as_ref().and_then(|opened| {
                    self.commits()
                        .iter()
                        .position(|commit| commit.oid == opened.oid)
                });
                if let Some(next) = moved(current, delta, self.commits().len())
                    && Some(next) != current
                {
                    let commit = &self.commits()[next];
                    let (oid, subject) = (commit.oid.clone(), commit.subject.clone());
                    self.show_commits(next / PAGE, cx);
                    self.scroll
                        .scroll_to_item(next % PAGE, ScrollStrategy::Nearest);
                    self.open_commit(oid, subject, cx);
                }
            }
            Page::Files => {
                let Some((_, rows)) = &self.file_rows else {
                    return;
                };
                let files: Vec<_> = rows
                    .iter()
                    .enumerate()
                    .filter_map(|(row, entry)| match entry.node {
                        Node::File(index) => Some((row, index)),
                        Node::Folder { .. } => None,
                    })
                    .collect();
                let current = files
                    .iter()
                    .position(|(_, index)| self.files().get(*index) == self.file.as_ref());
                if let Some(next) = moved(current, delta, files.len())
                    && Some(next) != current
                {
                    let (row, index) = files[next];
                    if let Some(path) = self.files().get(index).cloned() {
                        self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
                        self.choose_file(path, cx);
                    }
                }
            }
            Page::Tags => {
                let tags = self.sorted_tags();
                let current = self
                    .history
                    .tag
                    .as_ref()
                    .and_then(|(name, _)| tags.iter().position(|tag| tag.name == *name));
                if let Some(next) = moved(current, delta, tags.len())
                    && Some(next) != current
                {
                    let name = tags[next].name.clone();
                    self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
                    self.select_tag(name, cx);
                }
            }
            Page::Stashes => {
                let stashes = self.stash_list();
                let current =
                    self.history.opened.as_ref().and_then(|opened| {
                        stashes.iter().position(|stash| stash.oid == opened.oid)
                    });
                if let Some(next) = moved(current, delta, stashes.len())
                    && Some(next) != current
                {
                    let stash = &stashes[next];
                    let (oid, message) = (stash.oid.clone(), stash.message.clone());
                    self.open_commit(oid, message, cx);
                }
            }
            _ => {}
        }
    }

    /// Stages the selected file, or takes it out again.
    pub(in crate::view) fn toggle_stage(&mut self, cx: &mut Context<Self>) {
        if self.dialog_open() || self.history.page != Page::Changes {
            return;
        }
        let Some((path, area)) = self.selected.clone() else {
            return;
        };
        let Some(change) = self.change(&path, area) else {
            return;
        };
        match area {
            Area::Staged => self.unstage(vec![change], cx),
            // Adding a conflicted file would declare it resolved.
            Area::Unstaged if change.unstaged != Some(Kind::Conflicted) => {
                self.stage(vec![change], cx)
            }
            Area::Unstaged => {}
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn stops_at_both_ends() {
        use super::moved;
        assert_eq!(moved(None, 1, 3), Some(0));
        assert_eq!(moved(None, -1, 3), Some(2));
        assert_eq!(moved(Some(2), 1, 3), Some(2));
        assert_eq!(moved(Some(0), -1, 3), Some(0));
        assert_eq!(moved(None, 1, 0), None);
    }
}
