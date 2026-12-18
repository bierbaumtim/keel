//! The pages of a repository tab besides the changes: history with its graph,
//! branches, tags and stashes.

use crate::view::style::{Lucide, icon};
use crate::view::viewer::markdown;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use keel_git::{
    Action, Change, Commit, Head, RefKind, Reference, ReleaseText, Remote, Reset, Search, Stash,
    TextSource,
};
use rust_i18n::t;

use super::render::{indent, letter};
use super::tree::{List, Node};
use super::{Confirm, RepoView, Source, background};
use crate::view::style::{Tone, kind_color, panel, tab_label, tone};

const ROW_HEIGHT: f32 = 24.;
const LANE: f32 = 14.;
/// Commits loaded at once.
const PAGE: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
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
}

const PAGES: [Page; 9] = [
    Page::Changes,
    Page::History,
    Page::Files,
    Page::Branches,
    Page::Tags,
    Page::Stashes,
    Page::Remotes,
    Page::Worktrees,
    Page::Submodules,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Field {
    #[default]
    Message,
    Author,
    Path,
    Hash,
}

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
}

#[derive(Clone, Copy)]
enum CommitAction {
    CherryPick,
    Merge,
    Rebase,
    Interactive,
}

/// What a name is being asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Purpose {
    Branch(String),
    Rename(String),
    Upstream(String),
    Tag(String),
    Stash,
    AddRemote,
    RenameRemote(String),
    /// Branch and folder of a new worktree.
    Worktree,
    /// New address of the remote.
    RemoteUrl(String),
}

pub struct Ask {
    pub purpose: Purpose,
    pub name: Entity<InputState>,
    /// Message of a tag, address of a new remote.
    pub note: Entity<InputState>,
    /// Switch to the new branch, or stash untracked files too.
    pub option: bool,
    _enter: Subscription,
}

/// What is loaded for the selected tag.
#[derive(Default)]
pub struct Release {
    notes: Option<ReleaseText>,
    pub(super) commits: Option<Result<Vec<Commit>, String>>,
}

/// shortcut: the newest commits of a release; load more if one is longer.
const RELEASE_COMMITS: usize = 100;

pub struct History {
    pub page: Page,
    search: Entity<InputState>,
    field: Field,
    /// Refs shown in the graph; all if empty.
    shown: BTreeSet<String>,
    limit: usize,
    pub opened: Option<Opened>,
    /// The list above an opened commit is folded away.
    folded: bool,
    /// Release notes of the hosting service by tag, once asked.
    pub hosted: Option<Result<BTreeMap<String, ReleaseText>, String>>,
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
                this.history.limit = PAGE;
                this.refresh(cx);
            }
        });
        Self {
            page: Page::default(),
            search,
            field: Field::default(),
            shown: BTreeSet::new(),
            limit: PAGE,
            opened: None,
            folded: false,
            hosted: None,
            tag: None,
            release_tab: 0,
            ask: None,
            _search_events: events,
        }
    }

    fn search(&self, cx: &App) -> Search {
        let text = self.search.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return Search::None;
        }
        match self.field {
            Field::Message => Search::Message(text),
            Field::Author => Search::Author(text),
            Field::Path => Search::Path(text),
            Field::Hash => Search::Hash(text),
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

    /// The file of a commit or stash that is shown.
    /// The commit of the file on display, and what it did to it.
    pub fn shown_revision(&self) -> Option<(String, Option<keel_git::Kind>)> {
        let opened = self.opened.as_ref()?;
        let (source, change) = opened.files.get(opened.file?)?;
        match source {
            Source::Revision { rev, .. } => Some((rev.clone(), change.staged)),
            Source::Work(_) => None,
        }
    }

    pub fn shown_path(&self) -> Option<PathBuf> {
        let opened = self.opened.as_ref()?;
        Some(opened.files.get(opened.file?)?.1.path.clone())
    }
}

/// `2026-03-09`, in UTC.
// shortcut: no local time zone, take a date library once times matter.
pub(super) fn date(seconds: i64) -> String {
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

    pub(super) fn stash_list(&self) -> &[Stash] {
        self.state
            .as_ref()
            .and_then(|state| state.stashes.as_deref().ok())
            .unwrap_or_default()
    }

    pub(super) fn commits(&self) -> &[Commit] {
        match self.state.as_ref().and_then(|state| state.commits.as_ref()) {
            Some(Ok((commits, _))) => commits,
            _ => &[],
        }
    }

    pub(super) fn show_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.history.page == page {
            return self.close_inspect(cx);
        }
        self.inspect = None;
        self.file = None;
        self.file_view = None;
        self.history.page = page;
        self.history.opened = None;
        self.selected = None;
        self.content = None;
        self.text = None;
        // Drops an answer still on its way for the page that was left.
        self.content_generation += 1;
        self.refresh(cx);
        if page == Page::Tags && self.history.hosted.is_none() {
            self.load_releases(cx);
        }
        cx.notify();
    }

    /// Asks the hosting service, again if it was asked before.
    pub(super) fn load_releases(&mut self, cx: &mut Context<Self>) {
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

    /// Hides the details of the commit or stash on display.
    fn close_opened(&mut self, cx: &mut Context<Self>) {
        self.history.opened = None;
        self.history.folded = false;
        self.selected = None;
        self.content = None;
        self.text = None;
        self.content_generation += 1;
        cx.notify();
    }

    /// A click in a list: opens the details, or hides them if they are shown.
    pub(super) fn toggle_commit(&mut self, oid: String, title: String, cx: &mut Context<Self>) {
        match &self.history.opened {
            Some(opened) if opened.oid == oid => self.close_opened(cx),
            _ => self.open_commit(oid, title, cx),
        }
    }

    pub(super) fn select_tag(&mut self, tag: String, cx: &mut Context<Self>) {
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

    /// Folds the list away to give the opened commit the whole height.
    fn fold_button(&self, cx: &mut Context<Self>) -> Option<Button> {
        self.history.opened.as_ref()?;
        let label = match self.history.folded {
            true => t!("show_list"),
            false => t!("hide_list"),
        };
        Some(
            Button::new("fold")
                .xsmall()
                .label(label.to_string())
                .icon(icon(if self.history.folded {
                    Lucide::ChevronsDown
                } else {
                    Lucide::ChevronsUp
                }))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.history.folded = !this.history.folded;
                    cx.notify();
                })),
        )
    }

    fn folded(&self) -> bool {
        self.history.folded && self.history.opened.is_some()
    }

    /// The selected tag: what was written about it, or its commits. Each
    /// scrolls on its own, with nothing around it that could scroll too.
    fn release(&self, tag: &Reference, release: &Release, cx: &mut Context<Self>) -> Div {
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

    fn release_notes(&self, tag: &str, release: &Release, cx: &mut Context<Self>) -> AnyElement {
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

    fn release_list(&self, tag: &str, release: &Release, cx: &mut Context<Self>) -> AnyElement {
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
        });
        self.content = None;
        self.text = None;
        self.content_generation += 1;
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
            self.svg_as_text = false;
            self.zoom = None;
            self.content = None;
            self.text = None;
        }
        self.load(change, source, cx);
    }

    /// Asks for a name (and more) before doing what `purpose` says.
    pub(super) fn ask(&mut self, purpose: Purpose, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| InputState::new(window, cx));
        let note = cx.new(|cx| InputState::new(window, cx));
        // An address is not filled in: it may carry credentials.
        if let Purpose::Rename(old) | Purpose::RenameRemote(old) = &purpose {
            let old = old.clone();
            name.update(cx, |name, cx| name.set_value(old, window, cx));
        }
        // Beside the repository; the branch name is added by hand.
        if purpose == Purpose::Worktree {
            let beside = format!("{}-", self.path.display());
            note.update(cx, |note, cx| note.set_value(beside, window, cx));
        }
        name.update(cx, |name, cx| name.focus(window, cx));
        let enter = cx.subscribe(&name, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.answer(cx);
            }
        });
        // Switching to a new branch is usual; stashing new files is git's opt-in.
        let option = matches!(purpose, Purpose::Branch(_));
        self.history.ask = Some(Ask {
            purpose,
            name,
            note,
            option,
            _enter: enter,
        });
        cx.notify();
    }

    pub(super) fn answer(&mut self, cx: &mut Context<Self>) {
        let Some(ask) = &self.history.ask else { return };
        let name = ask.name.read(cx).value().trim().to_owned();
        let note = ask.note.read(cx).value().trim().to_owned();
        // Only a stash may go without a name.
        if name.is_empty() && ask.purpose != Purpose::Stash
            || note.is_empty() && matches!(ask.purpose, Purpose::AddRemote | Purpose::Worktree)
        {
            return;
        }
        let option = ask.option;
        let purpose = ask.purpose.clone();
        self.history.ask = None;
        self.act(
            cx,
            move |git, repo| match &purpose {
                Purpose::Branch(start) => git.create_branch(repo, &name, start, option),
                Purpose::Rename(old) => git.rename_branch(repo, old, &name),
                Purpose::Upstream(branch) => git.set_upstream(repo, branch, &name),
                Purpose::Tag(rev) => git.create_tag(repo, &name, rev, &note),
                Purpose::Stash => git.stash_save(repo, &name, option),
                Purpose::AddRemote => git.add_remote(repo, &name, &note),
                Purpose::Worktree => git.add_worktree(repo, &note, &name, option),
                Purpose::RenameRemote(old) => git.rename_remote(repo, old, &name),
                Purpose::RemoteUrl(remote) => git.set_remote_url(repo, remote, &name),
            },
            |_, _, _| {},
        );
        cx.notify();
    }

    pub(super) fn delete_branch(&mut self, name: String, force: bool, cx: &mut Context<Self>) {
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

    pub(super) fn stash(&mut self, verb: &'static str, stash: Stash, cx: &mut Context<Self>) {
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

    pub(super) fn page_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected = PAGES
            .iter()
            .position(|page| *page == self.history.page)
            .unwrap_or_default();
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
        ];
        TabBar::new("pages")
            .segmented()
            .w_full()
            .selected_index(selected)
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                if let Some(page) = PAGES.get(*index) {
                    this.show_page(*page, cx);
                }
            }))
            .children(labels.into_iter().enumerate().map(|(index, label)| {
                let label = label.to_string();
                Tab::new().aria_label(label.clone()).child(tab_label(
                    ("page-label", index),
                    label,
                    index == selected,
                    None,
                    cx,
                ))
            }))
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

    pub(super) fn label_names(&self, oid: &str) -> Vec<String> {
        self.chips(oid).into_iter().map(|(name, _)| name).collect()
    }

    fn labels(&self, oid: &str, cx: &App) -> Vec<Div> {
        self.chips(oid)
            .into_iter()
            .map(|(name, shade)| {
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
            })
            .collect()
    }

    fn commit_row(&self, index: usize, width: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(Ok((commits, rows))) = self.state.as_ref()?.commits.as_ref() else {
            return None;
        };
        let commit = commits.get(index)?.clone();
        let mut hover = format!(
            "{}\n{}\n{} <{}>\n{}",
            commit.subject,
            commit.oid,
            commit.author,
            commit.email,
            date(commit.time)
        );
        let names = self.label_names(&commit.oid);
        if !names.is_empty() {
            hover.push('\n');
            hover.push_str(&names.join("  "));
        }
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
                .tooltip(move |window, cx| Tooltip::new(hover.clone()).build(window, cx))
                .h(px(ROW_HEIGHT))
                .gap_3()
                .px_1()
                .rounded_md()
                .when(selected, |row| row.bg(cx.theme().accent))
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
                                    this.confirm = Some(Confirm::Rebase(oid, subject));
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
                                this.confirm = Some(confirm);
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

    /// Message, files and the diff of the opened commit or stash.
    fn opened(&self, cx: &mut Context<Self>) -> Option<Div> {
        let opened = self.history.opened.as_ref()?;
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
        let files = self
            .tree_rows(List::Revision, &paths)
            .into_iter()
            .enumerate()
            .map(|(position, row)| {
                let index = match row.node {
                    Node::Folder { path, open } => {
                        return self
                            .folder_row(
                                ("revision-folder", position),
                                (List::Revision, path),
                                (row.depth, row.label, open),
                                cx,
                            )
                            .into_any_element();
                    }
                    Node::File(index) => index,
                };
                let color = kind_color(opened.files[index].1.staged, cx);
                h_flex()
                    .id(("revision-file", index))
                    .gap_2()
                    .pr_1()
                    .pl(indent(row.depth))
                    .rounded_md()
                    .when(opened.file == Some(index), |row| row.bg(cx.theme().accent))
                    .text_color(color)
                    .child(div().w(px(14.)).child(letter(opened.files[index].1.staged)))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(row.label),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.open_file(index, cx)))
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        Some(
            h_flex()
                .size_full()
                .items_start()
                .gap_2()
                .child(
                    panel(cx)
                        .w(px(340.))
                        .h_full()
                        .flex_shrink_0()
                        .gap_2()
                        .child(
                            div()
                                .id("commit-message")
                                .max_h(px(90.))
                                .overflow_y_scroll()
                                .text_sm()
                                .child(message),
                        )
                        .child(h_flex().justify_end().child(self.view_toggle(cx)))
                        .child(
                            v_flex()
                                .id("revision-files")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .children(files),
                        ),
                )
                .child(
                    panel(cx)
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .gap_2()
                        .child(self.viewer_bar(cx))
                        .child(div().flex_1().min_h_0().child(self.viewer(cx))),
                ),
        )
    }

    pub(super) fn history_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let fold = self.fold_button(cx);
        let field = |id: &'static str, label: String, value: Field| {
            let button = Button::new(id).xsmall().label(label);
            let button = if self.history.field == value {
                button.primary()
            } else {
                button
            };
            button.on_click(cx.listener(move |this, _, _, cx| {
                this.history.field = value;
                this.refresh(cx);
                cx.notify();
            }))
        };
        let bar = h_flex()
            .gap_1()
            .child(div().w(px(260.)).child(Input::new(&self.history.search)))
            .child(field(
                "by-message",
                t!("search_message").into(),
                Field::Message,
            ))
            .child(field(
                "by-author",
                t!("search_author").into(),
                Field::Author,
            ))
            .child(field("by-path", t!("search_path").into(), Field::Path))
            .child(field("by-hash", "Hash".into(), Field::Hash))
            .child(div().flex_1())
            .children((!self.history.shown.is_empty()).then(|| {
                Button::new("all-refs")
                    .icon(icon(Lucide::Eye))
                    .xsmall()
                    .label(t!("show_all_refs", n = self.history.shown.len()).to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.history.shown.clear();
                        this.refresh(cx);
                    }))
            }))
            .children((self.commits().len() >= self.history.limit).then(|| {
                Button::new("more")
                    .icon(icon(Lucide::ChevronsDown))
                    .xsmall()
                    .label(t!("load_more").to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.history.limit += PAGE;
                        this.refresh(cx);
                    }))
            }))
            .children(fold);

        let folded = self.folded();
        let commits = self.state.as_ref().and_then(|state| state.commits.as_ref());
        let list = match commits {
            None => self.note("…".into(), cx),
            Some(Err(error)) => self.note(error.clone(), cx),
            Some(Ok((commits, _))) if commits.is_empty() => self.note(t!("no_commits").into(), cx),
            Some(Ok((commits, rows))) => {
                let columns = rows
                    .iter()
                    .flat_map(|row| row.lines.iter().map(|line| line.from.max(line.to)))
                    .max()
                    .unwrap_or_default()
                    + 1;
                // A very wide history must not push the text out of view.
                let width = LANE * columns.min(16) as f32;
                uniform_list(
                    "commits",
                    commits.len(),
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        range
                            .filter_map(|index| this.commit_row(index, width, cx))
                            .collect()
                    }),
                )
                .size_full()
                .into_any_element()
            }
        };
        v_flex()
            .size_full()
            .gap_2()
            .child(panel(cx).child(bar))
            .children((!folded).then(|| {
                panel(cx)
                    .flex_1()
                    .min_h_0()
                    .child(div().flex_1().min_h_0().overflow_hidden().child(list))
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

    fn small(&self, id: impl Into<ElementId>, label: String) -> Button {
        Button::new(id).xsmall().label(label).disabled(self.busy)
    }

    pub(super) fn branches_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self
            .refs()
            .iter()
            .filter(|reference| reference.kind != RefKind::Tag)
            .enumerate()
            .map(|(index, reference)| {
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
                    .gap_2()
                    .py_1()
                    .child(
                        Checkbox::new(("in-graph", index))
                            .checked(self.history.shown.contains(&reference.full))
                            .on_click(cx.listener(move |this, checked, _, cx| {
                                if *checked {
                                    this.history.shown.insert(full.clone());
                                } else {
                                    this.history.shown.remove(&full);
                                }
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
                    .children((!reference.head).then(|| {
                        let (full, name) = (reference.full.clone(), reference.name.clone());
                        self.small(("merge", index), "Merge…".into())
                            .icon(icon(Lucide::GitMerge))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_merge(full.clone(), name.clone(), cx);
                            }))
                    }))
                    .children((!reference.head).then(|| {
                        let (full, name) = (reference.full.clone(), reference.name.clone());
                        self.small(("rebase", index), "Rebase".into())
                            .icon(icon(Lucide::GitCompareArrows))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm = Some(Confirm::Rebase(full.clone(), name.clone()));
                                cx.notify();
                            }))
                    }))
                    .children((!reference.head).then(|| {
                        self.small(("switch", index), t!("switch").into())
                            .icon(icon(Lucide::GitBranch))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.run(Action::Switch(target.clone()), cx);
                            }))
                    }))
                    .child(
                        self.small(("branch-from", index), t!("new_from_here").into())
                            .icon(icon(Lucide::GitBranchPlus))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.ask(Purpose::Branch(start.clone()), window, cx);
                            })),
                    )
                    .children(local.then(|| {
                        self.small(("rename", index), t!("rename").into())
                            .icon(icon(Lucide::Pencil))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.ask(Purpose::Rename(rename.clone()), window, cx);
                            }))
                    }))
                    .children(local.then(|| {
                        self.small(("upstream", index), "Upstream".into())
                            .icon(icon(Lucide::Link))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.ask(Purpose::Upstream(up.clone()), window, cx);
                            }))
                    }))
                    .children((local && !reference.head).then(|| {
                        self.small(("delete", index), t!("delete").into())
                            .icon(icon(Lucide::Trash))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm = Some(Confirm::DeleteBranch(delete.clone(), false));
                                cx.notify();
                            }))
                    }))
            })
            .collect::<Vec<_>>();
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        self.small("new-branch", t!("new_branch").into())
                            .icon(icon(Lucide::GitBranchPlus))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.ask(Purpose::Branch("HEAD".into()), window, cx);
                            })),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(t!("graph_hint").to_string()),
                    ),
            )
            .child(
                v_flex()
                    .id("branches")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }

    pub(super) fn tags_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut tags: Vec<_> = self
            .refs()
            .iter()
            .filter(|reference| reference.kind == RefKind::Tag)
            .collect();
        tags.sort_by(|a, b| b.time.cmp(&a.time).then_with(|| b.name.cmp(&a.name)));
        let chosen = self.history.tag.as_ref().and_then(|(name, release)| {
            let tag = tags.iter().find(|tag| tag.name == *name)?;
            Some((*tag, release))
        });
        let detail = match chosen {
            Some((tag, release)) => self.release(tag, release, cx),
            None => div().child(self.note(t!("select_tag").into(), cx)),
        };
        let rows = tags
            .iter()
            .enumerate()
            .map(|(index, tag)| {
                let name = tag.name.clone();
                let selected = chosen.is_some_and(|(chosen, _)| chosen.name == tag.name);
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
            })
            .collect::<Vec<_>>();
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
                    .child(
                        panel(cx).w(px(320.)).h_full().flex_shrink_0().child(
                            v_flex()
                                .id("tags")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .children(rows),
                        ),
                    )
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

    pub(super) fn stashes_page(&self, cx: &mut Context<Self>) -> AnyElement {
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
        let detail = match chosen {
            Some(stash) => self.stash_detail(stash, cx),
            None => panel(cx)
                .size_full()
                .child(self.note(t!("select_stash").into(), cx)),
        };
        h_flex()
            .size_full()
            .items_start()
            .gap_2()
            .child(
                panel(cx)
                    .w(px(320.))
                    .h_full()
                    .flex_shrink_0()
                    .gap_2()
                    .child(
                        h_flex().child(
                            self.small("new-stash", t!("new_stash").into())
                                .icon(icon(Lucide::Archive))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.ask(Purpose::Stash, window, cx)
                                })),
                        ),
                    )
                    .child(
                        v_flex()
                            .id("stashes")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .children(rows),
                    ),
            )
            .child(div().flex_1().min_w_0().h_full().child(detail))
            .into_any_element()
    }

    /// What can be done with a stash, above what it holds.
    fn stash_detail(&self, stash: &Stash, cx: &mut Context<Self>) -> Div {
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

    pub(super) fn remotes(&self) -> &[Remote] {
        self.state
            .as_ref()
            .and_then(|state| state.remotes.as_deref().ok())
            .unwrap_or_default()
    }

    pub(super) fn remotes_page(&self, cx: &mut Context<Self>) -> AnyElement {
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
                        self.small(("rename-remote", index), t!("rename").into())
                            .icon(icon(Lucide::Pencil))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.ask(Purpose::RenameRemote(rename.clone()), window, cx);
                            })),
                    )
                    .child(
                        self.small(("remote-url", index), t!("change_url").into())
                            .icon(icon(Lucide::Link))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.ask(Purpose::RemoteUrl(url.clone()), window, cx);
                            })),
                    )
                    .child(
                        self.small(("remove-remote", index), t!("delete").into())
                            .icon(icon(Lucide::Trash))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm = Some(Confirm::RemoveRemote(removed.clone()));
                                cx.notify();
                            })),
                    )
            })
            .collect::<Vec<_>>();
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex().child(
                    self.small("new-remote", t!("new_remote").into())
                        .icon(icon(Lucide::Plus))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.ask(Purpose::AddRemote, window, cx);
                        })),
                ),
            )
            .child(
                v_flex()
                    .id("remotes")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }

    pub(super) fn ask_dialog(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let ask = self.history.ask.as_ref()?;
        let (title, option) = match &ask.purpose {
            Purpose::Branch(_) => (t!("ask_branch"), Some(t!("switch_to_it"))),
            Purpose::Rename(_) => (t!("ask_rename"), None),
            Purpose::Upstream(_) => (t!("ask_upstream"), None),
            Purpose::Tag(_) => (t!("ask_tag"), None),
            Purpose::Stash => (t!("ask_stash"), Some(t!("with_untracked"))),
            Purpose::AddRemote => (t!("ask_remote_name"), None),
            Purpose::Worktree => (t!("ask_branch"), Some(t!("new_branch_option"))),
            Purpose::RenameRemote(_) => (t!("ask_remote_rename"), None),
            Purpose::RemoteUrl(_) => (t!("ask_remote_url"), None),
        };
        let panel = v_flex()
            .w(px(460.))
            .p_4()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .shadow_lg()
            .child(title.to_string())
            .child(Input::new(&ask.name))
            .children(
                match ask.purpose {
                    Purpose::Tag(_) => Some(t!("tag_message")),
                    Purpose::AddRemote => Some(t!("ask_remote_url")),
                    Purpose::Worktree => Some(t!("ask_folder")),
                    _ => None,
                }
                .map(|label| {
                    v_flex()
                        .gap_1()
                        .child(label.to_string())
                        .child(Input::new(&ask.note))
                }),
            )
            .children(option.map(|label| {
                Checkbox::new("ask-option")
                    .label(label.to_string())
                    .checked(ask.option)
                    .on_click(cx.listener(|this, checked, _, cx| {
                        if let Some(ask) = &mut this.history.ask {
                            ask.option = *checked;
                        }
                        cx.notify();
                    }))
            }))
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("ask-no")
                            .label(t!("cancel").to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.history.ask = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("ask-yes")
                            .primary()
                            .label("OK")
                            .on_click(cx.listener(|this, _, _, cx| this.answer(cx))),
                    ),
            );
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().background.opacity(0.8))
                .child(panel),
        )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn formats_dates() {
        assert_eq!(super::date(0), "1970-01-01");
        assert_eq!(super::date(951_782_400), "2000-02-29");
        assert_eq!(super::date(1_798_675_199), "2026-12-30");
    }
}
