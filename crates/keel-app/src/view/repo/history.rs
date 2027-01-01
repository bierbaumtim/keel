//! The pages of a repository tab besides the changes: history with its graph,
//! branches, tags and stashes.

use crate::view::bar::{ActionBar, Btn, Click, click};
use crate::view::style::OffIf as _;
use crate::view::style::RowHover as _;
use crate::view::style::clickable;
use crate::view::style::{Lucide, icon};
use crate::view::viewer::markdown;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::mem::swap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::component::button::{Button, ButtonVariants as _, DropdownButton};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{EditorState, Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::pagination::Pagination;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Size, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use keel_git::{
    Action, Area, Change, Commit, Head, RefKind, Reference, ReleaseText, Remote, Reset, Search,
    Stash, TextSource,
};
use rust_i18n::t;

use super::render::{LIST_WIDTH, indent, letter};
use super::tree::{List, Node};
use super::{Confirm, Content, Graphed, RepoView, Source, TextDiff, Versions, background, viewer};
use crate::redact::Rule;
use crate::view::style::{Tone, kind_color, nothing, panel, split, tab_label, tone, waiting};

mod ask;
mod branches;
mod reflog;
mod stashes;
mod tags;
mod tip;

pub use ask::{Ask, Purpose};
pub(super) use reflog::REFLOG;
pub use tags::Release;
#[cfg(test)]
pub(super) use tip::CommitTip;

const ROW_HEIGHT: f32 = 24.;
const LANE: f32 = 14.;
/// The widest the filter of the history gets, and what it needs with the search
/// button and the gaps.
const FILTER: f32 = 200.;
const TOOLS: f32 = FILTER + 48.;
/// Commits on one page of the history.
pub(super) const PAGE: usize = 500;

/// How many pages `total` commits fill, where the one chosen starts, and how
/// many of its commits are among the `loaded` ones.
fn commit_pages(total: usize, loaded: usize, chosen: usize) -> (usize, usize, usize) {
    let pages = total.div_ceil(PAGE).max(1);
    let start = chosen.min(pages - 1) * PAGE;
    (pages, start, loaded.saturating_sub(start).min(PAGE))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Page {
    #[default]
    Changes,
    History,
    Files,
    Branches,
    Tags,
    Stashes,
    Remotes,
    Worktrees,
    Submodules,
    Reflog,
}

pub(super) const PAGES: [Page; 10] = [
    Page::Changes,
    Page::History,
    Page::Files,
    Page::Branches,
    Page::Tags,
    Page::Stashes,
    Page::Remotes,
    Page::Worktrees,
    Page::Submodules,
    Page::Reflog,
];

/// What to read for the history.
pub struct Query {
    pub refs: Vec<String>,
    pub search: Search,
    pub limit: usize,
}

/// A commit or stash whose files are on display.
pub struct Opened {
    pub oid: String,
    title: String,
    message: String,
    /// Each file with the revisions it is compared between.
    pub files: Vec<(Source, Change)>,
    pub file: Option<usize>,
    /// Until git has listed the files.
    loading: bool,
}

/// What a page showed when it was left, to come back to.
#[derive(Default)]
pub(super) struct Kept {
    scroll: UniformListScrollHandle,
    opened: Option<Opened>,
    selected: Option<(PathBuf, Area)>,
    file: Option<PathBuf>,
    file_view: Option<(Option<Rule>, Entity<EditorState>)>,
    content: Option<Content>,
    versions: Option<(PathBuf, Versions)>,
    text: Option<TextDiff>,
    hex_rows: std::sync::Arc<Vec<(usize, viewer::Side)>>,
    zoom: Option<f32>,
    svg_as_text: bool,
}

/// What the row of the tabs has no room for.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct TabRoom {
    /// The filter of the history shows its icon only.
    compact: bool,
    /// Some tabs are out of view, so a menu offers all.
    hidden: bool,
}

#[derive(Clone, Copy)]
enum CommitAction {
    CherryPick,
    Merge,
    Rebase,
    Interactive,
}

pub struct History {
    pub page: Page,
    /// The pages that are not on display.
    kept: HashMap<Page, Kept>,
    search: Entity<InputState>,
    /// Only read while the history is shown, and kept when it is left.
    pub(super) commits: Option<Result<Graphed, String>>,
    /// The refs and search `commits` were read for.
    pub(super) listed: Option<(Vec<String>, Search)>,
    /// Refs shown in the graph; all if empty.
    pub(super) shown: BTreeSet<String>,
    limit: usize,
    /// The page of the history on display, from 0.
    commit_page: usize,
    /// The page of the reflog on display, from 0.
    reflog_page: usize,
    pub opened: Option<Opened>,
    /// The list above an opened commit is folded away.
    folded: bool,
    /// The opened commit shows its message and not its files.
    pub(in crate::view::repo) show_message: bool,
    /// Release notes of the hosting service by tag, once asked.
    pub hosted: Option<Result<BTreeMap<String, ReleaseText>, String>>,
    /// The row of a page that its bar acts on.
    chosen: HashMap<Page, String>,
    /// The search takes the place of its button.
    searching: bool,
    tabs: ScrollHandle,
    tab_room: TabRoom,
    /// The tag shown beside the list.
    pub(super) tag: Option<(String, Release)>,
    /// Its notes (0) or its commits (1).
    pub release_tab: usize,
    pub ask: Option<Ask>,
    _search_events: Subscription,
}

impl History {
    pub fn new(window: &mut Window, cx: &mut Context<RepoView>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx));
        let events = cx.subscribe(&search, |this: &mut RepoView, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.history.first_page();
                this.refresh(cx);
            }
        });
        Self {
            page: Page::default(),
            kept: HashMap::new(),
            search,
            commits: None,
            listed: None,
            shown: BTreeSet::new(),
            limit: PAGE + 1,
            commit_page: 0,
            reflog_page: 0,
            opened: None,
            folded: false,
            show_message: false,
            hosted: None,
            chosen: HashMap::new(),
            searching: false,
            tabs: ScrollHandle::new(),
            tab_room: TabRoom::default(),
            tag: None,
            release_tab: 0,
            ask: None,
            _search_events: events,
        }
    }

    /// For another search, which starts at the newest commit again.
    fn first_page(&mut self) {
        self.commit_page = 0;
        self.limit = PAGE + 1;
    }

    fn search(&self, cx: &App) -> Search {
        parse_search(&self.search.read(cx).value())
    }

    /// How many commits the list read for `query` had in all; 0 for another one.
    pub(super) fn total_of(&self, query: &Query) -> usize {
        match (&self.commits, &self.listed) {
            (Some(Ok(Graphed { total, .. })), Some((refs, search)))
                if refs == &query.refs && search == &query.search =>
            {
                *total
            }
            _ => 0,
        }
    }

    pub fn query(&self, cx: &App) -> Option<Query> {
        (self.page == Page::History).then(|| Query {
            refs: self.shown.iter().cloned().collect(),
            search: self.search(cx),
            limit: self.limit,
        })
    }

    pub fn retain_shown(&mut self, refs: &[Reference]) {
        self.shown
            .retain(|full| refs.iter().any(|reference| &reference.full == full));
    }

    /// Closes a stash that is gone. A commit stays readable without a ref.
    pub fn retain_opened(&mut self, stashes: &[Stash]) -> bool {
        let gone = self.page == Page::Stashes
            && self
                .opened
                .as_ref()
                .is_some_and(|opened| !stashes.iter().any(|stash| stash.oid == opened.oid));
        if gone {
            self.opened = None;
        }
        gone
    }

    /// The commit of the file on display, and what it did to it.
    pub fn shown_revision(&self) -> Option<(String, Option<keel_git::Kind>)> {
        let opened = self.opened.as_ref()?;
        let (source, change) = opened.files.get(opened.file?)?;
        match source {
            Source::Revision { rev, .. } => Some((rev.clone(), change.staged)),
            Source::Work(_) => None,
        }
    }

    /// The file of a commit or stash that is shown.
    pub fn shown_path(&self) -> Option<PathBuf> {
        let opened = self.opened.as_ref()?;
        Some(opened.files.get(opened.file?)?.1.path.clone())
    }
}

/// The label of a ref, in the colour of its kind.
pub(super) fn tag_chip(name: String, shade: Tone, cx: &App) -> Div {
    let color = tone(shade, cx);
    div()
        .flex_shrink_0()
        .px_1()
        .rounded_md()
        .border_1()
        .border_color(color)
        .bg(color.opacity(0.18))
        .text_color(cx.theme().foreground)
        .text_xs()
        .child(name)
}

/// `2026-03-09`, in UTC.
// shortcut: no local time zone, take a date library once times matter.
pub(in crate::view) fn date(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year}-{month:02}-{day:02}")
}

fn age(seconds: i64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| now.as_secs() as i64);
    let ago = now.saturating_sub(seconds).max(0);
    match ago {
        0..3600 => t!("minutes_ago", n = ago / 60).into(),
        3600..86_400 => t!("hours_ago", n = ago / 3600).into(),
        _ => date(seconds),
    }
}

#[allow(
    clippy::indexing_slicing,
    reason = "the index is taken modulo the length"
)]
fn color(column: usize) -> Hsla {
    const HUES: [f32; 6] = [0.58, 0.08, 0.33, 0.80, 0.98, 0.48];
    hsla(HUES[column % HUES.len()], 0.65, 0.55, 1.)
}

/// The graph part of one row.
fn lanes(row: super::graph::Row, width: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let x = |column: usize| bounds.left() + px(LANE * column as f32 + LANE / 2.);
            let middle = bounds.top() + bounds.size.height / 2.;
            for line in &row.lines {
                let (from, to) = if line.top {
                    ((x(line.from), bounds.top()), (x(line.to), middle))
                } else {
                    ((x(line.from), middle), (x(line.to), bounds.bottom()))
                };
                let mut path = PathBuilder::stroke(px(1.5));
                path.move_to(point(from.0, from.1));
                path.line_to(point(to.0, to.1));
                if let Ok(path) = path.build() {
                    window.paint_path(path, color(line.color));
                }
            }
            let dot = Bounds::centered_at(point(x(row.column), middle), size(px(8.), px(8.)));
            window.paint_quad(fill(dot, color(row.column)).corner_radii(px(4.)));
        },
    )
    .w(px(width))
    .h_full()
    .flex_shrink_0()
}

impl RepoView {
    pub(super) fn refs(&self) -> &[Reference] {
        self.state
            .as_ref()
            .and_then(|state| state.refs.as_deref().ok())
            .unwrap_or_default()
    }

    pub(super) fn commits(&self) -> &[Commit] {
        match &self.history.commits {
            Some(Ok(graphed)) => &graphed.commits,
            _ => &[],
        }
    }

    /// Loads up to a page of the history, counted from 0, and shows its top.
    pub(super) fn show_commits(&mut self, page: usize, cx: &mut Context<Self>) {
        if page == self.history.commit_page {
            return;
        }
        self.history.commit_page = page;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        // Up to here, for the graph, and one more for the arrow keys to go on
        // to. Later refreshes read no further than this.
        // shortcut: a far page reads every commit before it for the graph; page
        // with --skip once that is too slow.
        self.history.limit = (page + 1) * PAGE + 1;
        if self.history.limit > self.commits().len() {
            self.refresh(cx);
        }
        cx.notify();
    }

    pub(super) fn show_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.history.page == page {
            return self.close_inspect(cx);
        }
        // A blame or file history is closed; what it covered is kept.
        if let Some(inspect) = self.dialogs.inspect.take() {
            self.shown.content = None;
            self.shown.text = None;
            self.shown.selected = inspect.back.or(self.shown.selected.take());
        }
        let mut left = Kept::default();
        self.swap_kept(&mut left);
        self.history.kept.insert(self.history.page, left);
        self.history.page = page;
        if let Some(mut kept) = self.history.kept.remove(&page) {
            self.swap_kept(&mut kept);
        }
        // Drops an answer still on its way for the page that was left.
        self.shown.generation += 1;
        self.resume_page(cx);
        self.refresh(cx);
        if page == Page::Tags && self.history.hosted.is_none() {
            self.load_releases(cx);
        }
        cx.notify();
    }

    /// Picks up what a page was doing before its state was set aside.
    pub(super) fn resume_page(&mut self, cx: &mut Context<Self>) {
        // The diff may have been switched between split and unified since.
        self.set_split(self.shown.split, cx);
        // Commits and stashes are read once, so ask again for what never came.
        // Changes and files are read again by the refresh.
        if let Some(opened) = &self.history.opened {
            if opened.loading {
                let (oid, title) = (opened.oid.clone(), opened.title.clone());
                self.open_commit(oid, title, cx);
            } else if let Some(index) = opened.file
                && self.shown.content.is_none()
            {
                self.open_file(index, cx);
            }
        }
    }

    pub(super) fn swap_kept(&mut self, kept: &mut Kept) {
        swap(&mut self.scroll, &mut kept.scroll);
        swap(&mut self.history.opened, &mut kept.opened);
        swap(&mut self.shown.selected, &mut kept.selected);
        swap(&mut self.file, &mut kept.file);
        swap(&mut self.file_view, &mut kept.file_view);
        swap(&mut self.shown.content, &mut kept.content);
        swap(&mut self.shown.versions, &mut kept.versions);
        swap(&mut self.shown.text, &mut kept.text);
        swap(&mut self.shown.hex_rows, &mut kept.hex_rows);
        swap(&mut self.shown.zoom, &mut kept.zoom);
        swap(&mut self.shown.svg_as_text, &mut kept.svg_as_text);
    }

    /// Hides the details of the commit or stash on display.
    pub(super) fn close_opened(&mut self, cx: &mut Context<Self>) {
        self.history.opened = None;
        self.history.folded = false;
        self.shown.selected = None;
        self.shown.content = None;
        self.shown.text = None;
        self.shown.generation += 1;
        cx.notify();
    }

    /// A click in a list: opens the details, or hides them if they are shown.
    pub(super) fn toggle_commit(&mut self, oid: String, title: String, cx: &mut Context<Self>) {
        match &self.history.opened {
            Some(opened) if opened.oid == oid => self.close_opened(cx),
            _ => self.open_commit(oid, title, cx),
        }
    }

    /// Folds the list away to give the opened commit the whole height.
    fn fold_button(&self, cx: &mut Context<Self>) -> Button {
        let label = match self.history.folded {
            true => t!("show_list"),
            false => t!("hide_list"),
        };
        Btn::new(
            "fold",
            click(cx, |this, _, cx| {
                this.history.folded = !this.history.folded;
                cx.notify();
            }),
        )
        .text(label.to_string())
        .icon(icon(if self.history.folded {
            Lucide::ChevronsDown
        } else {
            Lucide::ChevronsUp
        }))
        .ghost()
        .build("fold".into(), Size::Small)
    }

    fn folded(&self) -> bool {
        self.history.folded && self.history.opened.is_some()
    }

    /// Shows the files of a commit, or of a stash.
    pub(super) fn open_commit(&mut self, oid: String, title: String, cx: &mut Context<Self>) {
        let stash = self
            .stash_list()
            .iter()
            .find(|stash| stash.oid == oid)
            .cloned();
        let parent = match &stash {
            Some(stash) => stash.parents.first().cloned(),
            None => self
                .commits()
                .iter()
                .find(|commit| commit.oid == oid)
                .and_then(|commit| commit.parents.first().cloned()),
        };
        self.history.opened = Some(Opened {
            oid: oid.clone(),
            title,
            message: String::new(),
            files: Vec::new(),
            file: None,
            loading: true,
        });
        self.shown.content = None;
        self.shown.text = None;
        self.shown.generation += 1;
        let (git, repo) = (self.git.clone(), self.path.clone());
        let wanted = oid.clone();
        background(
            cx,
            move || {
                let list = |base: Option<String>, rev: String| -> Result<_, String> {
                    let changes = git.revision_changes(&repo, base.as_deref(), &rev)?;
                    let source = Source::Revision { base, rev };
                    Ok(changes
                        .into_iter()
                        .map(|change| (source.clone(), change))
                        .collect::<Vec<_>>())
                };
                let parent = match parent {
                    Some(parent) => Some(parent),
                    None => git
                        .log(&repo, &[], &Search::Hash(oid.clone()), 1)?
                        .first()
                        .and_then(|commit| commit.parents.first().cloned()),
                };
                let mut files = list(parent, oid.clone())?;
                // Untracked files of a stash live in a commit of their own.
                if let Some(untracked) = stash.and_then(|stash| stash.parents.get(2).cloned()) {
                    files.extend(list(None, untracked)?);
                }
                Ok::<_, String>((git.message(&repo, &oid)?, files))
            },
            move |this, result, cx| {
                let Some(opened) = &mut this.history.opened else {
                    return;
                };
                if opened.oid != wanted {
                    return;
                }
                opened.loading = false;
                match result {
                    Ok((message, files)) => {
                        opened.message = message;
                        opened.files = files;
                        if !opened.files.is_empty() {
                            this.open_file(0, cx);
                        }
                    }
                    Err(error) => opened.message = error,
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    pub(super) fn open_file(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(opened) = &mut self.history.opened else {
            return;
        };
        let Some((source, change)) = opened.files.get(index).cloned() else {
            return;
        };
        if opened.file != Some(index) {
            opened.file = Some(index);
            self.shown.svg_as_text = false;
            self.shown.zoom = None;
            self.shown.content = None;
            self.shown.text = None;
        }
        self.load(change, source, cx);
    }

    /// Titles of the pages, in the order of [`PAGES`].
    pub(super) fn page_labels(&self) -> Vec<String> {
        let labels = [
            t!("page_changes", n = self.changes().len()),
            t!("page_history"),
            t!("page_files"),
            t!("page_branches"),
            t!("page_tags"),
            t!("page_stashes", n = self.stash_list().len()),
            t!("page_remotes"),
            t!("page_worktrees", n = self.worktrees().len()),
            t!("page_submodules", n = self.submodules().len()),
            t!("page_reflog"),
        ];
        let pages = self.pages();
        PAGES
            .iter()
            .zip(labels)
            .filter(|(page, _)| pages.contains(page))
            .map(|(_, label)| label.to_string())
            .collect()
    }

    /// The pages shown. A cache of a remote repository has no working tree, so
    /// nothing that is about one.
    pub(super) fn pages(&self) -> Vec<Page> {
        match self.remote {
            true => vec![Page::History, Page::Files, Page::Branches, Page::Tags],
            false => PAGES.to_vec(),
        }
    }

    pub(super) fn page_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pages = self.pages();
        let selected = pages
            .iter()
            .position(|page| *page == self.history.page)
            .unwrap_or_default();
        let labels = self.page_labels();
        let room = self.history.tab_room;
        let all = room.hidden.then(|| {
            let (view, labels) = (cx.entity(), labels.clone());
            clickable("all-pages")
                .ghost()
                .icon(icon(Lucide::ChevronDown))
                .tooltip(t!("all_pages").to_string())
                .accessibility_label(t!("all_pages").to_string())
                .dropdown_menu(move |mut menu, _, _| {
                    for (index, label) in labels.iter().enumerate() {
                        let view = view.clone();
                        menu = menu.item(
                            PopupMenuItem::new(label.clone())
                                .checked(index == selected)
                                .on_click(move |_, _, cx| {
                                    view.update(cx, |this, cx| {
                                        if let Some(page) = this.pages().get(index) {
                                            this.history.tabs.scroll_to_item(index);
                                            this.show_page(*page, cx);
                                        }
                                    })
                                }),
                        );
                    }
                    menu
                })
        });
        let last = labels.len().saturating_sub(1);
        let tabs = TabBar::new("pages")
            .segmented()
            .flex_1()
            .min_w_0()
            .track_scroll(&self.history.tabs)
            .selected_index(selected)
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                if let Some(page) = this.pages().get(*index) {
                    this.show_page(*page, cx);
                }
            }))
            .children(labels.into_iter().enumerate().map(|(index, label)| {
                Tab::new()
                    .cursor_pointer()
                    .aria_label(label.clone())
                    .child(tab_label(
                        ("page-label", index),
                        label,
                        index == selected,
                        None,
                        cx,
                    ))
            }));
        let (view, handle) = (cx.entity(), self.history.tabs.clone());
        // Drawn after the tabs, so that it sees where they ended up.
        let probe = gpui_kit::canvas(
            move |bounds, _, cx| {
                let ends = (handle.bounds_for_item(0), handle.bounds_for_item(last));
                let (Some(first), Some(last)) = ends else {
                    return;
                };
                // The tabs are as wide in either state, so this cannot flip.
                let wide = last.right() - first.left();
                let found = TabRoom {
                    compact: wide + px(TOOLS) > bounds.size.width,
                    hidden: handle.max_offset().x > px(0.),
                };
                if found != room {
                    cx.defer(move |cx| {
                        view.update(cx, |this, cx| {
                            this.history.tab_room = found;
                            cx.notify();
                        })
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        h_flex()
            .debug_selector(|| "page-bar".into())
            .relative()
            .w_full()
            .gap_2()
            .child(tabs)
            .children(all)
            .children((self.history.page == Page::History).then(|| self.history_tools(cx)))
            .child(probe)
    }

    /// Labels of the refs pointing at a commit, each with the colour of its kind.
    fn chips(&self, oid: &str) -> Vec<(String, Tone)> {
        // Without a branch checked out, nothing else would show where one is.
        let detached = self
            .state
            .as_ref()
            .and_then(|state| state.snapshot.as_ref().ok())
            .is_some_and(|snapshot| {
                matches!(&snapshot.status.head, Head::Detached(at) if oid.starts_with(at.as_str()))
            });
        let refs = self
            .refs()
            .iter()
            .filter(|reference| reference.oid == oid)
            .map(|reference| match (reference.kind, reference.head) {
                (RefKind::Tag, _) => (format!("🏷 {}", reference.name), Tone::Warn),
                (_, true) => (format!("● {}", reference.name), Tone::Good),
                (RefKind::Remote, _) => (reference.name.clone(), Tone::Bad),
                _ => (reference.name.clone(), Tone::Info),
            });
        detached
            .then(|| ("● HEAD".to_owned(), Tone::Good))
            .into_iter()
            .chain(refs)
            .collect()
    }

    #[cfg(test)]
    pub(super) fn label_names(&self, oid: &str) -> Vec<String> {
        self.chips(oid).into_iter().map(|(name, _)| name).collect()
    }

    fn labels(&self, oid: &str, cx: &App) -> Vec<Div> {
        self.chips(oid)
            .into_iter()
            .map(|(name, shade)| tag_chip(name, shade, cx))
            .collect()
    }

    fn commit_row(&self, index: usize, width: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(Ok(Graphed { commits, rows, .. })) = &self.history.commits else {
            return None;
        };
        let commit = commits.get(index)?.clone();
        let hover = self.commit_tip(&commit);
        let graph = rows.get(index).cloned();
        let selected = self
            .history
            .opened
            .as_ref()
            .is_some_and(|opened| opened.oid == commit.oid);
        let (oid, title) = (commit.oid.clone(), commit.subject.clone());
        let (subject, merge) = (commit.subject.clone(), commit.parents.len() > 1);
        let view = cx.entity().downgrade();
        let menu_oid = commit.oid.clone();
        let remote = self.remote;
        let cell = |width: f32, text: String| {
            div()
                .w(px(width))
                .flex_shrink_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(text)
        };
        Some(
            h_flex()
                .id(("commit", index))
                .debug_selector(move || format!("commit-row-{index}"))
                .cursor_pointer()
                .w_full()
                .hoverable_tooltip(hover)
                .h(px(ROW_HEIGHT))
                .gap_3()
                .px_1()
                .rounded_md()
                .when(selected, |row| row.bg(cx.theme().accent))
                .row_hover(selected, cx)
                .children(graph.map(|row| {
                    // Lanes beyond the width are cut off, not painted over the text.
                    div()
                        .h_full()
                        .flex_shrink_0()
                        .overflow_hidden()
                        .child(lanes(row, width))
                }))
                .children(self.labels(&commit.oid, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(commit.subject.clone()),
                )
                .child(
                    cell(130., commit.author.clone())
                        .text_ellipsis()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(
                    cell(90., age(commit.time))
                        .text_right()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(
                    cell(80., commit.oid.chars().take(8).collect())
                        .text_right()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_xs()
                        .text_color(cx.theme().muted_foreground),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_commit(oid.clone(), title.clone(), cx);
                }))
                .context_menu(move |menu, _, _| {
                    // A cache of a remote repository is only read.
                    if remote {
                        return menu;
                    }
                    let item = |label: String, purpose: Option<fn(String) -> Purpose>| {
                        let (view, oid) = (view.clone(), menu_oid.clone());
                        PopupMenuItem::new(label).on_click(move |_, window, cx| {
                            let oid = oid.clone();
                            let _ = view.update(cx, |this, cx| match purpose {
                                Some(purpose) => this.ask(purpose(oid), window, cx),
                                None => this.act(
                                    cx,
                                    move |git, repo| git.checkout_commit(repo, &oid),
                                    |_, _, _| {},
                                ),
                            });
                        })
                    };
                    let current = |label: String, action: CommitAction| {
                        let (view, oid) = (view.clone(), menu_oid.clone());
                        let subject = subject.clone();
                        PopupMenuItem::new(label).on_click(move |_, _, cx| {
                            let (oid, subject) = (oid.clone(), subject.clone());
                            let _ = view.update(cx, |this, cx| match action {
                                CommitAction::CherryPick => this
                                    .may_conflict(cx, move |git, repo| {
                                        git.cherry_pick(repo, &oid, merge)
                                    }),
                                CommitAction::Merge => this.open_merge(oid, subject, cx),
                                CommitAction::Rebase => {
                                    this.dialogs.confirm = Some(Confirm::Rebase(oid, subject));
                                    cx.notify();
                                }
                                CommitAction::Interactive => this.open_rebase(oid, cx),
                            });
                        })
                    };
                    let revert = {
                        let (view, oid) = (view.clone(), menu_oid.clone());
                        PopupMenuItem::new(t!("revert").to_string()).on_click(move |_, _, cx| {
                            let oid = oid.clone();
                            let _ = view.update(cx, |this, cx| {
                                this.may_conflict(cx, move |git, repo| {
                                    git.revert(repo, &oid, merge)
                                })
                            });
                        })
                    };
                    let reset = |label: String, mode: Reset| {
                        let (view, oid) = (view.clone(), menu_oid.clone());
                        let subject = subject.clone();
                        PopupMenuItem::new(label).on_click(move |_, _, cx| {
                            let confirm = Confirm::Reset {
                                mode,
                                oid: oid.clone(),
                                subject: subject.clone(),
                            };
                            let _ = view.update(cx, |this, cx| {
                                this.dialogs.confirm = Some(confirm);
                                cx.notify();
                            });
                        })
                    };
                    menu.item(item(t!("checkout").into(), None))
                        .item(item(t!("branch_here").into(), Some(Purpose::Branch)))
                        .item(item(t!("tag_here").into(), Some(Purpose::Tag)))
                        .separator()
                        .item(current(t!("cherry_pick").into(), CommitAction::CherryPick))
                        .item(current(t!("merge_commit").into(), CommitAction::Merge))
                        .item(current(
                            t!("rebase_onto_commit").into(),
                            CommitAction::Rebase,
                        ))
                        .item(current(
                            t!("rebase_from_here").into(),
                            CommitAction::Interactive,
                        ))
                        .item(revert)
                        .separator()
                        .item(reset(t!("reset_soft").into(), Reset::Soft))
                        .item(reset(t!("reset_mixed").into(), Reset::Mixed))
                        .item(reset(t!("reset_hard").into(), Reset::Hard))
                })
                .into_any_element(),
        )
    }

    fn revision_row(
        &self,
        position: usize,
        row: &super::tree::Row,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let opened = self.history.opened.as_ref()?;
        let index = match row.node.clone() {
            Node::Folder { path, open } => {
                let shown = (row.depth, row.label.clone(), open);
                let key = (List::Revision, path);
                return Some(
                    self.folder_row(("revision-folder", position), key, shown, cx)
                        .into_any_element(),
                );
            }
            Node::File(index) => index,
        };
        let kind = opened.files.get(index)?.1.staged;
        Some(
            h_flex()
                .id(("revision-file", index))
                .cursor_pointer()
                .w_full()
                .h(px(28.))
                .gap_2()
                .pr_1()
                .pl(indent(row.depth))
                .rounded_md()
                .when(opened.file == Some(index), |row| row.bg(cx.theme().accent))
                .row_hover(opened.file == Some(index), cx)
                .text_color(kind_color(kind, cx))
                .child(div().w(px(14.)).child(letter(kind)))
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(row.label.clone()),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.open_file(index, cx)))
                .into_any_element(),
        )
    }

    /// Message, files and the diff of the opened commit.
    fn opened(&self, cx: &mut Context<Self>) -> Option<Div> {
        let files = self.opened_files(cx)?;
        if self.history.opened.as_ref()?.loading {
            return Some(files);
        }
        let diff = panel(cx)
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(self.viewer_bar(cx)))
                    .child(self.fold_button(cx)),
            )
            .child(div().flex_1().min_h_0().child(self.viewer(cx)));
        Some(div().size_full().child(split(
            "revision",
            Axis::Horizontal,
            LIST_WIDTH,
            Some(files.into_any_element()),
            diff,
            cx,
        )))
    }

    /// Message or files of the opened commit or stash.
    fn opened_files(&self, cx: &mut Context<Self>) -> Option<Div> {
        let opened = self.history.opened.as_ref()?;
        if opened.loading {
            let waiting = waiting(t!("loading_commit"), cx);
            return Some(panel(cx).size_full().child(waiting));
        }
        let message = if opened.message.is_empty() {
            opened.title.clone()
        } else {
            opened.message.clone()
        };
        let paths: Vec<&Path> = opened
            .files
            .iter()
            .map(|(_, change)| change.path.as_path())
            .collect();
        let rows = self.tree_rows(List::Revision, &paths);
        let files = uniform_list(
            "revision-files",
            rows.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .filter_map(|position| Some((position, rows.get(position)?)))
                    .filter_map(|(position, row)| this.revision_row(position, row, cx))
                    .collect()
            }),
        )
        .flex_1()
        .min_h_0();
        let tabs = TabBar::new("commit-tabs")
            .segmented()
            .selected_index(usize::from(!self.history.show_message))
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                this.history.show_message = *index == 0;
                cx.notify();
            }))
            .child(
                Tab::new()
                    .cursor_pointer()
                    .label(t!("commit_message").to_string()),
            )
            .child(
                Tab::new()
                    .cursor_pointer()
                    .label(t!("page_files").to_string()),
            );
        let commit = panel(cx).size_full().gap_2();
        Some(if self.history.show_message {
            // By commit, so that each starts at its top.
            let id = format!("commit-message-{}", opened.oid);
            commit.child(h_flex().child(tabs)).child(
                div()
                    .flex_1()
                    .min_h_0()
                    .text_sm()
                    .child(markdown(id.into(), message.into()).size_full()),
            )
        } else {
            commit
                .child(
                    h_flex()
                        .justify_between()
                        .child(tabs)
                        .child(self.view_btn(cx).build("view-toggle".into(), Size::Medium)),
                )
                .child(files)
        })
    }

    /// Picks the branches and tags whose commits are shown; none picked is all.
    fn branch_picker(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity();
        let shown = self.history.shown.clone();
        let refs: Vec<(String, String, bool)> = self
            .refs()
            .iter()
            .map(|r| (r.full.clone(), r.name.clone(), r.kind == RefKind::Tag))
            .collect();
        let label = match shown.len() {
            0 => t!("all_branches").to_string(),
            1 => refs
                .iter()
                .find(|r| shown.contains(&r.0))
                .map_or_else(|| t!("all_branches").to_string(), |r| r.1.clone()),
            n => t!("n_branches", n = n).to_string(),
        };
        let filtered = !shown.is_empty();
        let fill = move |mut menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
            let all = view.clone();
            menu = menu.item(
                PopupMenuItem::new(t!("all_branches").to_string())
                    .checked(shown.is_empty())
                    .on_click(move |_, _, cx| {
                        all.update(cx, |this, cx| {
                            this.history.shown.clear();
                            this.history.first_page();
                            this.refresh(cx);
                        })
                    }),
            );
            for tags in [false, true] {
                menu = menu.separator();
                for (full, name, _) in refs.iter().filter(|r| r.2 == tags) {
                    let (view, full) = (view.clone(), full.clone());
                    menu = menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(shown.contains(&full))
                            .on_click(move |_, _, cx| {
                                view.update(cx, |this, cx| {
                                    if !this.history.shown.remove(&full) {
                                        this.history.shown.insert(full.clone());
                                    }
                                    this.history.first_page();
                                    this.refresh(cx);
                                })
                            }),
                    );
                }
            }
            menu
        };
        let button = clickable("history-branches-button")
            .icon(icon(Lucide::GitBranch))
            .tooltip(label.clone())
            .accessibility_label(label.clone())
            .selected(filtered);
        if compact {
            return button.dropdown_menu(fill).into_any_element();
        }
        // A long branch name must not push the tabs away.
        let name = div().max_w(px(FILTER - 80.)).truncate().child(label);
        DropdownButton::new("history-branches")
            .button(button.child(name))
            .dropdown_menu(fill)
            .into_any_element()
    }

    /// What the history shows: its branches, and what is searched for.
    fn history_tools(&self, cx: &mut Context<Self>) -> Div {
        let searching = self.history.searching;
        let label = t!("search_history").to_string();
        let tools = h_flex()
            .flex_shrink_0()
            .gap_1()
            .child(self.branch_picker(searching || self.history.tab_room.compact, cx));
        if !searching {
            return tools.child(
                clickable("history-search")
                    .ghost()
                    .icon(icon(Lucide::Search))
                    .tooltip(label.clone())
                    .accessibility_label(label)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.history.searching = true;
                        this.history
                            .search
                            .update(cx, |search, cx| search.focus(window, cx));
                        cx.notify();
                    })),
            );
        }
        tools
            .child(
                div().w(px(220.)).child(
                    Input::new(&self.history.search)
                        .prefix(icon(Lucide::Search))
                        .aria_label(label),
                ),
            )
            .child(
                clickable("close-history-search")
                    .ghost()
                    .icon(icon(Lucide::X))
                    .tooltip(t!("close").to_string())
                    .accessibility_label(t!("close").to_string())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.history.searching = false;
                        // Nothing may be searched for that is not on display.
                        this.history
                            .search
                            .update(cx, |search, cx| search.set_value("", window, cx));
                        this.history.first_page();
                        this.refresh(cx);
                        cx.notify();
                    })),
            )
    }

    pub(super) fn history_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut pager = None;
        let list = match &self.history.commits {
            None => waiting(t!("loading_history"), cx).into_any_element(),
            Some(Err(error)) => self.note(error.clone(), cx),
            Some(Ok(Graphed { commits, .. })) if commits.is_empty() => {
                nothing(Lucide::GitCommitHorizontal, t!("no_commits")).into_any_element()
            }
            Some(Ok(Graphed {
                commits,
                lanes,
                total,
                ..
            })) => {
                // A very wide history must not push the text out of view.
                let width = LANE * (*lanes).min(16) as f32;
                let (pages, start, shown) =
                    commit_pages(*total, commits.len(), self.history.commit_page);
                let view = cx.entity();
                pager = (pages > 1).then(|| {
                    Pagination::new("commit-pages")
                        .total_pages(pages)
                        .current_page(start / PAGE + 1)
                        .on_click(move |page, _, cx| {
                            view.update(cx, |this, cx| this.show_commits(page - 1, cx))
                        })
                });
                if shown == 0 {
                    // Still being read, after a jump ahead.
                    waiting(t!("loading_history"), cx).into_any_element()
                } else {
                    uniform_list(
                        "commits",
                        shown,
                        cx.processor(move |this, range: Range<usize>, _, cx| {
                            range
                                .filter_map(|index| this.commit_row(start + index, width, cx))
                                .collect()
                        }),
                    )
                    .track_scroll(&self.scroll)
                    .size_full()
                    .into_any_element()
                }
            }
        };
        let list = panel(cx)
            .size_full()
            .child(div().flex_1().min_h_0().overflow_hidden().child(list))
            .children(pager.map(|pager| h_flex().justify_center().pt_1().child(pager)));
        self.above_opened("history-height", list.into_any_element(), cx)
    }

    /// `list` above the opened commit, with a divider to drag between them.
    fn above_opened(
        &self,
        id: &'static str,
        list: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.opened(cx) {
            None => list,
            Some(detail) if self.folded() => detail.into_any_element(),
            Some(detail) => {
                split(id, Axis::Vertical, 280., Some(list), detail, cx).into_any_element()
            }
        }
    }

    fn button(&self, id: impl Into<ElementId>, label: String) -> Button {
        clickable(id).label(label).off_if(self.busy)
    }

    /// A button of a page's bar that is off while git runs.
    pub(super) fn act_btn(
        &self,
        id: &'static str,
        glyph: Lucide,
        text: impl Into<String>,
        what: Click,
    ) -> Btn {
        Btn::new(id, what)
            .icon(icon(glyph))
            .text(text)
            .disabled(self.busy)
    }

    /// The name of what is shown beside a list, and a line on it; its buttons
    /// are added.
    fn heading(&self, title: String, line: String, cx: &App) -> Div {
        h_flex().gap_2().child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().truncate().font_weight(FontWeight::BOLD).child(title))
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(line),
                ),
        )
    }

    /// The row of `page` that its bar acts on.
    pub(super) fn chosen(&self, page: Page) -> Option<&str> {
        self.history.chosen.get(&page).map(String::as_str)
    }

    /// A click on a row: chooses it, or lets go of it.
    pub(super) fn pick_row(&mut self, page: Page, key: String, cx: &mut Context<Self>) {
        if self.chosen(page) == Some(key.as_str()) {
            self.history.chosen.remove(&page);
        } else {
            self.history.chosen.insert(page, key);
        }
        cx.notify();
    }

    /// A row that is chosen by a click: a name with its marks, and a line on it.
    pub(super) fn item_row(
        &self,
        id: impl Into<ElementId>,
        chosen: bool,
        title: String,
        after: Vec<Div>,
        line: Div,
        cx: &App,
    ) -> Stateful<Div> {
        let text = title.clone();
        v_flex()
            .id(id)
            .debug_selector(move || format!("row-{title}"))
            .w_full()
            .flex_shrink_0()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .when(chosen, |row| row.bg(cx.theme().accent))
            .row_hover(chosen, cx)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text),
                    )
                    .children(after),
            )
            .child(line.truncate().text_sm())
    }
}

/// What the search field asks for: `author:`, `path:` and `hash:` say what is
/// searched; else it is the message.
fn parse_search(text: &str) -> Search {
    let text = text.trim().to_owned();
    if text.is_empty() {
        return Search::None;
    }
    let lower = text.to_lowercase();
    for (prefix, make) in [
        ("author:", Search::Author as fn(String) -> Search),
        ("path:", Search::Path),
        ("hash:", Search::Hash),
    ] {
        if lower.starts_with(prefix) {
            let rest = text
                .get(prefix.len()..)
                .unwrap_or_default()
                .trim()
                .to_owned();
            return if rest.is_empty() {
                Search::None
            } else {
                make(rest)
            };
        }
    }
    Search::Message(text)
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_what_to_search_from_the_prefix() {
        use super::{Search, parse_search};
        assert_eq!(parse_search("  "), Search::None);
        assert_eq!(parse_search("Author: Ünal "), Search::Author("Ünal".into()));
        assert_eq!(
            parse_search("path:src/a.rs"),
            Search::Path("src/a.rs".into())
        );
        assert_eq!(parse_search("HASH:abc"), Search::Hash("abc".into()));
        assert_eq!(parse_search("hash:  "), Search::None);
        assert_eq!(parse_search("fix: ü"), Search::Message("fix: ü".into()));
    }

    #[test]
    fn pages_the_commits_it_has() {
        use super::{PAGE, commit_pages};
        assert_eq!(commit_pages(0, 0, 0), (1, 0, 0));
        assert_eq!(commit_pages(PAGE, PAGE, 0), (1, 0, PAGE));
        assert_eq!(commit_pages(3 * PAGE + 2, PAGE + 1, 0), (4, 0, PAGE));
        // Jumped ahead of what is loaded.
        assert_eq!(commit_pages(3 * PAGE + 2, PAGE + 1, 3), (4, 3 * PAGE, 0));
        // A page that is gone shows the last one.
        assert_eq!(commit_pages(3, 3, 4), (1, 0, 3));
    }

    #[test]
    fn formats_dates() {
        assert_eq!(super::date(0), "1970-01-01");
        assert_eq!(super::date(951_782_400), "2000-02-29");
        assert_eq!(super::date(1_798_675_199), "2026-12-30");
    }
}
