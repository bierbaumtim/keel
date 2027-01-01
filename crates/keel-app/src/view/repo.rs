//! The tab of one repository: its changed files, the diff of the selected one,
//! and committing and pushing.

mod align;
mod columns;
mod edit;
mod explorer;
mod extra;
mod graph;
mod history;
mod merge;
mod nav;
mod preview;
mod render;
mod reveal;
mod sparse;
#[cfg(test)]
mod tests;
mod three;
mod tree;
mod words;
mod xsd_tree;

pub(super) use align::MAX_EDIT;

use crate::worker;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use gpui_kit::component::diff::{DiffEvent, DiffMode, DiffSide, DiffState};
use gpui_kit::component::input::{EditorState, InputEvent, TextareaState};
use gpui_kit::*;
use keel_git::{
    Action, Apply, Area, Change, Commit, Git, Head, Hunk, Kind, Line, Operation, Outcome, Proceed,
    PullMode, Reference, Remote, Reset, Search, Snapshot, Stash, Submodule, Worktree, hunks,
    joined, lines_between,
};
use rust_i18n::t;

use crate::redact::Rule;

use super::render::{action_name, outcome_detail, outcome_name};
use super::viewer::{self, Content, Rendered, Source, Versions};
use history::Page;

pub use extra::Request;

#[cfg(test)]
impl RepoView {
    pub(super) fn ask_to_reset_hard(&mut self, cx: &mut gpui_kit::Context<Self>) {
        self.dialogs.confirm = Some(Confirm::Reset {
            mode: keel_git::Reset::Hard,
            oid: "HEAD".into(),
            subject: String::new(),
        });
        cx.notify();
    }

    pub(super) fn ask_for_branch(&mut self, window: &mut Window, cx: &mut gpui_kit::Context<Self>) {
        self.ask(history::Purpose::Branch("HEAD".into()), window, cx);
    }

    pub(super) fn is_busy(&self) -> bool {
        self.busy
    }
}

/// Which of the repository's dialogs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RepoModal {
    Confirm,
    Ask,
    Merge,
    Rebase,
    Sparse,
    ThreeWay,
}
pub(super) use history::date;
pub(super) use nav::{Reveal, moved};

/// What the window's status bar says about a repository.
pub struct StatusLine {
    /// `None` until git has answered.
    pub branch: Option<String>,
    pub ahead_behind: Option<(u32, u32)>,
    pub busy: bool,
    pub output: String,
}

/// Tree or list was chosen for the file lists.
pub struct ListMode(pub bool);

impl EventEmitter<ListMode> for RepoView {}

/// An action worth a notification is over.
pub struct Finished {
    pub ok: bool,
    pub text: String,
}

impl EventEmitter<Finished> for RepoView {}

/// Something in the repository changed; others may want to read it again.
pub struct Changed;

/// The commits of the history as they were read.
struct Graphed {
    commits: Vec<Commit>,
    /// Their lines in the graph; none for search results.
    rows: Vec<graph::Row>,
    lanes: usize,
    /// How many there are in all.
    total: usize,
}

#[derive(Debug)]
struct State {
    snapshot: Result<Snapshot, String>,
    changes: Result<Vec<Change>, String>,
    refs: Result<Vec<Reference>, String>,
    stashes: Result<Vec<Stash>, String>,
    remotes: Result<Vec<Remote>, String>,
    worktrees: Result<Vec<Worktree>, String>,
    submodules: Result<Vec<Submodule>, String>,
    /// Names of the two sides, while something conflicts or runs.
    sides: Option<(String, String)>,
    /// What git has ready as the next commit message.
    pending: Option<String>,
    /// A squash merge waits to be committed.
    squash: bool,
    /// Only read while the explorer is shown.
    files: Option<Result<Vec<PathBuf>, String>>,
    /// Only read while the reflog is shown.
    reflog: Option<Result<Vec<keel_git::ReflogEntry>, String>>,
    /// The folders checked out if not all of them are; read with the files.
    sparse: Option<Result<Option<Vec<String>>, String>>,
}

struct TextDiff {
    state: Entity<DiffState>,
    patch: Arc<Vec<u8>>,
    hunks: Rc<[Hunk]>,
    /// The lines last selected, by the two ends of the selection.
    selection: RefCell<Option<(Line, Line, Vec<Line>)>>,
    /// How `state` was last filled; `patch` is always the real one.
    masked: Option<Rule>,
    /// The path the diff component knows the file by.
    file: SharedString,
    _events: Subscription,
    /// Of a file that can be rendered, both versions to show side by side.
    preview: Option<preview::Preview>,
}

#[derive(Debug, Clone)]
enum Confirm {
    Discard(Vec<Change>),
    DiscardLines(Arc<Vec<u8>>, Vec<Line>),
    ForcePush,
    DeleteBranch(String, bool),
    DeleteTag(String),
    DropStash(Stash),
    /// Run again with the local changes (the paths) set aside; then push, if
    /// that was the point.
    StashFirst(Action, Vec<PathBuf>, bool),
    /// A push was refused as the branch is behind.
    PullThenPush(PullMode),
    Reset {
        mode: Reset,
        oid: String,
        subject: String,
    },
    RemoveRemote(String),
    /// The file changed on disk while it was edited.
    Overwrite(PathBuf),
    DropEdits(PathBuf),
    Abort(Operation),
    AbortSquash,
    /// The incoming side if true.
    TakeSide(PathBuf, bool),
    /// Open the merge editor although the file was edited by hand.
    MergeEditor(PathBuf),
    Rebase(String, String),
    /// Forced if true.
    RemoveWorktree(PathBuf, bool),
}

/// What the overview and the settings decide for every repository tab.
pub(super) struct Prefs {
    /// As chosen in the overview.
    pub(super) pull_mode: PullMode,
    /// From the settings, like `pull_mode`.
    pub(super) signoff_default: bool,
    /// Selecting a conflicted file opens the merge editor.
    pub(super) merge_editor_default: bool,
    pub(super) prune: bool,
    pub(super) wrap: bool,
    /// More file name patterns whose values are hidden, from the settings.
    pub(super) redact: Vec<String>,
    /// File lists show whole paths instead of a tree.
    pub(super) as_list: bool,
}

/// The selected file and how it is looked at.
struct ShownFile {
    selected: Option<(PathBuf, Area)>,
    content: Option<Content>,
    /// Of the selected file, read along with its content.
    versions: Option<(PathBuf, Versions)>,
    /// Whether the two sides of the conflicted file last read have it.
    sides: Option<(PathBuf, (bool, bool))>,
    text: Option<TextDiff>,
    generation: u64,
    split: bool,
    svg_as_text: bool,
    /// The rows comparing two binary versions.
    hex_rows: std::sync::Arc<Vec<(usize, viewer::Side)>>,
    /// `None` fits pictures into the space there is.
    zoom: Option<f32>,
    /// The file whose hidden values are shown.
    revealed: Option<PathBuf>,
}

/// How files that can be rendered are looked at.
struct Rendering {
    /// Markdown, schemas and APIs are shown as their text, not rendered.
    raw_markdown: bool,
    /// Diffs of those show the rendered file instead.
    rendered_diff: bool,
    /// The outline of rendered Markdown is hidden.
    outline_folded: bool,
    outline_peek: Entity<super::peek::Peek>,
    /// Whether the two rendered sides scroll together.
    sync_scroll: bool,
}

/// What each dialog of the repository holds while it is open.
struct Dialogs {
    confirm: Option<Confirm>,
    merge: Option<merge::MergeDialog>,
    rebase: Option<merge::Rebase>,
    /// The dialog that chooses what is checked out.
    sparse: Option<sparse::Sparse>,
    three_read: Option<three::Read>,
    three: Option<three::Three>,
    conflict: Option<merge::Conflict>,
    inspect: Option<extra::Inspect>,
}

/// The files being edited.
struct Edits {
    /// Files switched to editing.
    files: HashSet<PathBuf>,
    /// Restored unsaved text that no editor holds yet.
    drafts: HashMap<PathBuf, crate::config::Draft>,
    editors: HashMap<PathBuf, edit::Editing>,
}

pub struct RepoView {
    /// The cache of a repository somewhere else: no working tree, only read.
    remote: bool,
    /// The branch or tag (full ref name) whose files the explorer shows;
    /// `None` is the default branch of a copy, else the working tree.
    rev: Option<String>,
    pub(super) prefs: Prefs,
    /// The file the merge editor last opened by itself, so that a refresh
    /// does not bring it back.
    auto_merged: Option<PathBuf>,
    shown: ShownFile,
    /// The stashes there were before a pull that set changes aside; a new one
    /// left behind could not be restored cleanly.
    stashed_before: Option<Vec<String>>,
    git: Git,
    path: PathBuf,
    state: Option<State>,
    /// Outdated answers of slow reads are dropped.
    generation: u64,
    /// When the last [`RepoView::refresh`] began.
    refreshed: Instant,
    message: Entity<TextareaState>,
    amend: bool,
    /// `None` until ticked or unticked here.
    signoff: Option<bool>,
    busy: bool,
    /// Result of the last action.
    output: String,
    dialogs: Dialogs,
    history: history::History,
    edits: Edits,
    closed: tree::Closed,
    /// Nodes of schema trees opened or closed by hand, by file.
    toggled: HashSet<(PathBuf, String)>,
    /// The file chosen in the explorer, and the editor showing it.
    file: Option<PathBuf>,
    /// With how it was masked when it was made.
    file_view: Option<(Option<Rule>, Entity<EditorState>)>,
    /// Rows of the changed files, rebuilt only when they or the view change.
    /// Of the list of the page, so that the keyboard can scroll it.
    scroll: UniformListScrollHandle,
    change_rows: Option<(bool, std::rc::Rc<Vec<render::Entry>>)>,
    /// The explorer's tree, and whether it was built as a list.
    file_rows: Option<(bool, std::rc::Rc<Vec<tree::Row>>)>,
    rendering: Rendering,
    /// The pending message last put into the commit field.
    prefilled: Option<String>,
    _message_events: Subscription,
}

impl EventEmitter<Changed> for RepoView {}

/// The commits and their graph. Their total is left at how many were read:
/// counting all of them takes as long as reading a page.
fn graphed(git: &Git, path: &Path, query: &history::Query) -> Result<Graphed, String> {
    let commits = git.log(path, &query.refs, &query.search, query.limit)?;
    // Search results are not connected, so they get no graph.
    let rows = if query.search == Search::None {
        graph::layout(&commits)
    } else {
        Vec::new()
    };
    let lanes = rows
        .iter()
        .flat_map(|row| row.lines.iter().map(|line| line.from.max(line.to)))
        .max()
        .unwrap_or_default()
        + 1;
    let total = commits.len();
    Ok(Graphed {
        commits,
        rows,
        lanes,
        total,
    })
}

/// Runs blocking git work on its own thread and hands the result back.
fn background<T: Send + 'static>(
    cx: &mut Context<RepoView>,
    work: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(&mut RepoView, T, &mut Context<RepoView>) + 'static,
) {
    let (sender, receiver) = async_channel::bounded(1);
    worker::spawn(move || drop(sender.send_blocking(work())));
    cx.spawn(async move |this, cx| {
        if let Ok(result) = receiver.recv().await {
            this.update(cx, |this, cx| done(this, result, cx))?;
        }
        gpui_kit::private::anyhow::Ok(())
    })
    .detach();
}

impl RepoView {
    pub fn new(git: Git, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let remote = keel_git::is_cache(&path);
        // Its reads may fetch file contents: they may ask for a login and take long.
        let git = if remote { git.cache() } else { git };
        let message = cx.new(|cx| TextareaState::new(window, cx));
        let events = cx.subscribe(&message, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let mut this = Self {
            remote,
            rev: None,
            prefs: Prefs {
                pull_mode: PullMode::FfOnly,
                signoff_default: false,
                merge_editor_default: false,
                prune: true,
                wrap: false,
                redact: Vec::new(),
                as_list: false,
            },
            auto_merged: None,
            shown: ShownFile {
                selected: None,
                content: None,
                versions: None,
                sides: None,
                text: None,
                generation: 0,
                split: false,
                svg_as_text: false,
                hex_rows: Default::default(),
                zoom: None,
                revealed: None,
            },
            stashed_before: None,
            git,
            path,
            state: None,
            generation: 0,
            refreshed: Instant::now(),
            message,
            amend: false,
            signoff: None,
            busy: false,
            output: String::new(),
            dialogs: Dialogs {
                confirm: None,
                merge: None,
                rebase: None,
                sparse: None,
                three_read: None,
                three: None,
                conflict: None,
                inspect: None,
            },
            history: history::History::new(window, cx),
            edits: Edits {
                files: HashSet::new(),
                drafts: HashMap::new(),
                editors: HashMap::new(),
            },
            closed: Default::default(),
            toggled: HashSet::new(),
            file: None,
            file_view: None,
            file_rows: None,
            change_rows: None,
            scroll: UniformListScrollHandle::new(),
            rendering: Rendering {
                raw_markdown: false,
                rendered_diff: false,
                outline_folded: true,
                outline_peek: cx.new(|_| Default::default()),
                sync_scroll: true,
            },
            prefilled: None,
            _message_events: events,
        };
        if remote {
            this.history.page = history::Page::History;
        }
        this.refresh(cx);
        this
    }

    pub fn status_line(&self) -> StatusLine {
        let snapshot = self.state.as_ref().map(|state| &state.snapshot);
        let status = snapshot
            .and_then(|snapshot| snapshot.as_ref().ok())
            .map(|snapshot| &snapshot.status);
        StatusLine {
            branch: snapshot.map(|_| match status.map(|status| &status.head) {
                Some(Head::Branch(name)) => name.clone(),
                Some(Head::Detached(oid)) => format!("({oid})"),
                None => t!("unreadable").into(),
            }),
            ahead_behind: status.and_then(|status| status.ahead_behind),
            busy: self.busy,
            output: self.output.clone(),
        }
    }

    /// Whether the file viewer wraps long lines.
    pub fn set_wrap(&mut self, wrap: bool) {
        if self.prefs.wrap != wrap {
            self.prefs.wrap = wrap;
            // Built again when it is next drawn.
            self.file_view = None;
        }
    }

    /// [`RepoView::refresh`] unless one has only just begun.
    pub fn refresh_if_stale(&mut self, cx: &mut Context<Self>) {
        if self.refreshed.elapsed() >= super::FRESH {
            self.refresh(cx);
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refreshed = Instant::now();
        self.generation += 1;
        let generation = self.generation;
        let (git, path, remote) = (self.git.clone(), self.path.clone(), self.remote);
        let at_rev = self.remote || self.rev.is_some();
        let rev = self.rev().to_owned();
        self.read_history(cx);
        let explore = self.history.page == history::Page::Files;
        let moves = self.history.page == history::Page::Reflog;
        background(
            cx,
            move || {
                thread::scope(|scope| {
                    let stashes = scope.spawn(|| {
                        if remote {
                            Ok(Vec::new())
                        } else {
                            git.stashes(&path)
                        }
                    });
                    let remotes = scope.spawn(|| {
                        if remote {
                            Ok(Vec::new())
                        } else {
                            git.remotes(&path)
                        }
                    });
                    let worktrees = scope.spawn(|| {
                        if remote {
                            Ok(Vec::new())
                        } else {
                            git.worktrees(&path)
                        }
                    });
                    let files = explore.then(|| {
                        scope.spawn(|| {
                            // A copy has nothing checked out: its files are those of a revision.
                            if at_rev {
                                git.tree_files(&path, &rev)
                            } else {
                                git.files(&path)
                            }
                        })
                    });
                    let reflog = moves.then(|| git.reflog(&path, history::REFLOG));
                    let sparse = (explore && !remote).then(|| git.sparse_folders(&path));
                    let now = git.inspect(&path);
                    State {
                        snapshot: now.snapshot,
                        changes: now.changes,
                        sides: now.sides,
                        pending: now.pending,
                        squash: now.squash,
                        refs: now.references,
                        submodules: now.submodules,
                        stashes: joined(stashes),
                        remotes: joined(remotes),
                        worktrees: joined(worktrees),
                        files: files.map(joined),
                        reflog,
                        sparse,
                    }
                })
            },
            move |this, mut state, cx| {
                if this.generation != generation {
                    return;
                }
                if let Ok(refs) = &state.refs {
                    // A branch that is gone on the remote cannot stay chosen.
                    if this
                        .rev
                        .as_ref()
                        .is_some_and(|rev| refs.iter().all(|r| &r.full != rev))
                    {
                        this.rev = None;
                        this.file = None;
                        this.shown.content = None;
                        this.file_rows = None;
                    }
                    // A deleted branch must not stay selected for the graph.
                    this.history.retain_shown(refs);
                }
                if let Ok(stashes) = &state.stashes
                    && this.history.retain_opened(stashes)
                {
                    this.shown.content = None;
                    this.shown.text = None;
                }
                if this.state.as_ref().map(|old| &old.changes) != Some(&state.changes) {
                    this.change_rows = None;
                }
                // Files are only read for their own page: keep them.
                if let Some(old) = this.state.take() {
                    if state.files.is_some() && old.files != state.files {
                        this.file_rows = None;
                    }
                    state.files = state.files.or(old.files);
                    state.reflog = state.reflog.or(old.reflog);
                    state.sparse = state.sparse.or(old.sparse);
                }
                this.state = Some(state);
                if this.shown.selected.is_none()
                    && this.dialogs.merge.is_none()
                    && let Some(file) = this.edits.drafts.keys().next().cloned()
                {
                    this.select(file, Area::Unstaged, cx);
                }
                // The selected file may have moved to the other list or be gone.
                let kept = this.shown.selected.take().and_then(|(path, area)| {
                    let other = match area {
                        Area::Staged => Area::Unstaged,
                        Area::Unstaged => Area::Staged,
                    };
                    [area, other]
                        .into_iter()
                        .find(|&area| this.change(&path, area).is_some())
                        .map(|area| (path, area))
                });
                match kept {
                    Some((path, area)) => this.select(path, area, cx),
                    // A commit or stash on display stays as it is.
                    None if this.history.opened.is_some()
                        || this.dialogs.inspect.is_some()
                        || this.dialogs.merge.is_some() => {}
                    // The explorer follows its file as it changes.
                    None if this.file.is_some() => {
                        if let Some(path) = this.file.clone() {
                            this.load_chosen(path, cx);
                        }
                    }
                    None => {
                        this.shown.content = None;
                        this.shown.text = None;
                    }
                }
                this.sync_editors();
                cx.notify();
            },
        );
    }

    /// Apart from the rest of a refresh, which takes much longer to read.
    fn read_history(&mut self, cx: &mut Context<Self>) {
        let Some(query) = self.history.query(cx) else {
            return;
        };
        let generation = self.generation;
        let (git, path) = (self.git.clone(), self.path.clone());
        background(
            cx,
            move || (graphed(&git, &path, &query), query),
            move |this, (mut commits, query), cx| {
                if this.generation != generation {
                    return;
                }
                // Fewer than asked for are all of them.
                let mut uncounted = false;
                if let Ok(graphed) = &mut commits
                    && graphed.commits.len() >= query.limit
                {
                    // Until counted again, the same list has as many as before,
                    // so that the pager stays.
                    graphed.total = graphed.total.max(this.history.total_of(&query));
                    uncounted = true;
                }
                this.history.listed = Some((query.refs.clone(), query.search.clone()));
                this.history.commits = Some(commits);
                if uncounted {
                    this.count_history(query, cx);
                }
                cx.notify();
            },
        );
    }

    fn count_history(&mut self, query: history::Query, cx: &mut Context<Self>) {
        let generation = self.generation;
        let (git, path) = (self.git.clone(), self.path.clone());
        background(
            cx,
            move || git.count_commits(&path, &query.refs, &query.search),
            move |this, count, cx| {
                // Without a count the list stays as it is.
                if this.generation == generation
                    && let Ok(count) = count
                    && let Some(Ok(graphed)) = &mut this.history.commits
                {
                    graphed.total = count;
                    cx.notify();
                }
            },
        );
    }

    fn changes(&self) -> &[Change] {
        self.state
            .as_ref()
            .and_then(|state| state.changes.as_deref().ok())
            .unwrap_or_default()
    }

    /// The changes listed under `area`.
    fn listed(&self, area: Area) -> Vec<Cow<'_, Change>> {
        let mut listed: Vec<Cow<'_, Change>> = self
            .changes()
            .iter()
            .filter(|change| match area {
                Area::Staged => change.staged.is_some(),
                Area::Unstaged => change.unstaged.is_some(),
            })
            .map(Cow::Borrowed)
            .collect();
        if area == Area::Unstaged {
            // An open editor must stay reachable, whatever git says.
            for path in self.edits.editors.keys() {
                if !listed.iter().any(|change| &change.path == path) {
                    listed.push(Cow::Owned(Change {
                        path: path.clone(),
                        original: None,
                        staged: None,
                        unstaged: Some(Kind::Modified),
                        submodule: false,
                    }));
                }
            }
        }
        listed
    }

    fn change(&self, path: &PathBuf, area: Area) -> Option<Change> {
        self.listed(area)
            .into_iter()
            .find(|change| &change.path == path)
            .map(Cow::into_owned)
    }

    pub(in crate::view) fn select(&mut self, path: PathBuf, area: Area, cx: &mut Context<Self>) {
        let Some(change) = self.change(&path, area) else {
            return;
        };
        let selected = Some((path, area));
        if self.shown.selected != selected {
            self.shown.svg_as_text = false;
            self.shown.zoom = None;
            self.shown.content = None;
            self.shown.versions = None;
            self.shown.text = None;
        }
        self.shown.selected = selected;
        self.load(change, Source::Work(area), cx);
    }

    fn load(&mut self, change: Change, source: Source, cx: &mut Context<Self>) {
        self.shown.generation += 1;
        let generation = self.shown.generation;
        let (git, repo) = (self.git.clone(), self.path.clone());
        background(
            cx,
            move || {
                let sides = (change.unstaged == Some(Kind::Conflicted))
                    .then(|| git.conflict_sides(&repo, &change.path).ok())
                    .flatten()
                    .map(|sides| (change.path.clone(), sides));
                (viewer::load(&git, &repo, &change, &source), sides)
            },
            move |this, ((content, versions), sides), cx| {
                if this.shown.generation == generation {
                    this.follow(versions);
                    this.shown.sides = sides;
                    this.follow_conflict(cx);
                    this.show(content, cx);
                    this.follow_merge_default(cx);
                }
            },
        );
        cx.notify();
    }

    fn show(&mut self, content: Content, cx: &mut Context<Self>) {
        let patch = match &content {
            Content::Text(patch, _) => Some(patch.clone()),
            Content::Pictures { patch, .. } => patch.clone(),
            _ => None,
        };
        if !matches!(
            (&self.shown.content, &content),
            (Some(Content::Source(old, _)), Content::Source(new, _)) if old == new
        ) {
            self.file_view = None;
        }
        // Keep the view, and with it the scroll position, if nothing changed.
        let same =
            matches!((&self.shown.text, &patch), (Some(old), Some(new)) if &old.patch == new);
        if let Content::Binary { old, new } = &content {
            self.shown.hex_rows =
                std::sync::Arc::new(viewer::hex_rows(old.as_deref(), new.as_deref()));
        }
        self.shown.content = Some(content);
        if !same {
            self.shown.text = None;
            if let Some(patch) = patch.filter(|patch| !patch.is_empty()) {
                let masked = self.masked(Some(&patch));
                match reveal::diff_files(&patch, masked) {
                    Ok(files) => {
                        let Some(file) = files.first().map(|file| file.path().clone()) else {
                            return cx.notify();
                        };
                        let mode = self.mode();
                        let state = cx.new(|cx| DiffState::new(files, cx).with_mode(mode));
                        // The line actions follow the selection.
                        let events = cx.subscribe(&state, |_, _, _: &DiffEvent, cx| cx.notify());
                        let preview = self.preview(masked, cx);
                        self.shown.text = Some(TextDiff {
                            preview,
                            state,
                            masked,
                            hunks: hunks(&patch).into(),
                            selection: RefCell::default(),
                            patch,
                            file,
                            _events: events,
                        });
                    }
                    Err(error) => self.shown.content = Some(Content::Message(error)),
                }
            }
        }
        cx.notify();
    }

    fn mode(&self) -> DiffMode {
        if self.shown.split {
            DiffMode::Split
        } else {
            DiffMode::Unified
        }
    }

    fn set_split(&mut self, split: bool, cx: &mut Context<Self>) {
        self.shown.split = split;
        let mode = self.mode();
        if let Some(text) = &self.shown.text {
            text.state.update(cx, |state, cx| state.set_mode(mode, cx));
        }
        cx.notify();
    }

    /// The changed lines the user has selected in the diff.
    fn selected_lines(&self, cx: &App) -> Vec<Line> {
        let Some(text) = &self.shown.text else {
            return Vec::new();
        };
        let Some(range) = text.state.read(cx).selected_lines() else {
            return Vec::new();
        };
        let line = |side, number: usize| match side {
            DiffSide::Original => Line::Removed(number as u32),
            _ => Line::Added(number as u32),
        };
        let from = line(range.side(), range.start());
        let to = line(range.end_side(), range.end());
        let mut cache = text.selection.borrow_mut();
        match &*cache {
            Some((a, b, lines)) if (*a, *b) == (from, to) => lines.clone(),
            _ => {
                let lines = lines_between(&text.patch, from, to);
                *cache = Some((from, to, lines.clone()));
                lines
            }
        }
    }

    /// Runs a git action, then reads the repository again.
    fn act(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Git, &PathBuf) -> Result<String, String> + Send + 'static,
        done: impl FnOnce(&mut Self, bool, &mut Context<Self>) + 'static,
    ) {
        if self.busy {
            return;
        }
        // Enforced here, not only by leaving the buttons out. `run` is fine: git
        // refuses everything but a fetch on a cache.
        if self.remote {
            self.output = t!("remote_read_only").into();
            self.announce(false, cx);
            return cx.notify();
        }
        self.act_anyway(cx, work, done);
    }

    /// [`RepoView::act`] without the check for a cache.
    fn act_anyway(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Git, &PathBuf) -> Result<String, String> + Send + 'static,
        done: impl FnOnce(&mut Self, bool, &mut Context<Self>) + 'static,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.output.clear();
        cx.notify();
        let (git, path) = (self.git.clone(), self.path.clone());
        background(
            cx,
            move || work(&git, &path),
            move |this, result, cx| {
                this.busy = false;
                let succeeded = result.is_ok();
                this.output = result.unwrap_or_else(|error| error);
                if !succeeded {
                    this.announce(false, cx);
                }
                done(this, succeeded, cx);
                this.refresh(cx);
                cx.emit(Changed);
                cx.notify();
            },
        );
    }

    /// Reports the first line of the last output, or just that it is done.
    fn announce(&self, ok: bool, cx: &mut Context<Self>) {
        let text = match self.output.trim().lines().next() {
            Some(line) => line.to_owned(),
            None => t!("done").into(),
        };
        cx.emit(Finished { ok, text });
    }

    fn stage(&mut self, changes: Vec<Change>, cx: &mut Context<Self>) {
        self.act(
            cx,
            move |git, repo| git.stage(repo, &changes).map(|()| String::new()),
            |_, _, _| {},
        );
    }

    /// Everything but conflicts: adding one would declare it resolved.
    fn stage_all(&mut self, cx: &mut Context<Self>) {
        let changes = self
            .listed(Area::Unstaged)
            .into_iter()
            .filter(|change| change.unstaged != Some(Kind::Conflicted))
            .map(Cow::into_owned)
            .collect();
        self.stage(changes, cx);
    }

    fn unstage(&mut self, changes: Vec<Change>, cx: &mut Context<Self>) {
        self.act(
            cx,
            move |git, repo| git.unstage(repo, &changes).map(|()| String::new()),
            |_, _, _| {},
        );
    }

    fn apply_lines(&mut self, lines: Vec<Line>, action: Apply, cx: &mut Context<Self>) {
        let Some(text) = &self.shown.text else { return };
        let patch = text.patch.clone();
        self.apply_patch(patch, lines, action, cx);
    }

    fn apply_patch(
        &mut self,
        patch: Arc<Vec<u8>>,
        lines: Vec<Line>,
        action: Apply,
        cx: &mut Context<Self>,
    ) {
        self.act(
            cx,
            move |git, repo| {
                git.apply_lines(repo, &patch, action, |line| lines.contains(&line))
                    .map(|()| String::new())
            },
            |_, _, _| {},
        );
    }

    fn confirmed(&mut self, cx: &mut Context<Self>) {
        // `act` would drop the choice; the dialog waits instead.
        if self.busy {
            return;
        }
        match self.dialogs.confirm.take() {
            Some(Confirm::Discard(changes)) => self.act(
                cx,
                move |git, repo| git.discard(repo, &changes).map(|()| String::new()),
                |_, _, _| {},
            ),
            Some(Confirm::DiscardLines(patch, lines)) => {
                self.apply_patch(patch, lines, Apply::Discard, cx)
            }
            Some(Confirm::ForcePush) => self.push(true, cx),
            Some(Confirm::DeleteBranch(name, force)) => self.delete_branch(name, force, cx),
            Some(Confirm::DeleteTag(name)) => self.act(
                cx,
                move |git, repo| git.delete_tag(repo, &name),
                |_, _, _| {},
            ),
            Some(Confirm::DropStash(stash)) => self.stash("drop", stash, cx),
            Some(Confirm::PullThenPush(mode)) => {
                self.run_then(Action::PullHere { mode, stash: false }, true, cx)
            }
            Some(Confirm::StashFirst(action, _, push)) => {
                self.stashed_before = Some(
                    self.stash_list()
                        .iter()
                        .map(|stash| stash.oid.clone())
                        .collect(),
                );
                self.run_then(action, push, cx)
            }
            Some(Confirm::Reset { mode, oid, .. }) => self.act(
                cx,
                move |git, repo| git.reset(repo, &oid, mode),
                |_, _, _| {},
            ),
            Some(Confirm::Abort(operation)) => self.act(
                cx,
                move |git, repo| git.proceed(repo, operation, Proceed::Abort),
                |_, _, _| {},
            ),
            Some(Confirm::AbortSquash) => {
                self.act(cx, |git, repo| git.abort_squash(repo), |_, _, _| {})
            }
            Some(Confirm::TakeSide(path, incoming)) => self.act(
                cx,
                move |git, repo| git.take_side(repo, &path, incoming).map(|()| String::new()),
                |_, _, _| {},
            ),
            Some(Confirm::MergeEditor(_)) => {
                if let Some(read) = &mut self.dialogs.three_read {
                    read.allowed = true;
                }
                cx.notify();
            }
            Some(Confirm::Rebase(onto, _)) => {
                self.may_conflict(cx, move |git, repo| git.rebase(repo, &onto))
            }
            Some(Confirm::RemoveWorktree(path, force)) => self.remove_worktree(path, force, cx),
            Some(Confirm::Overwrite(path)) => self.save_edit(path, true, cx),
            Some(Confirm::DropEdits(path)) => {
                self.edits.editors.remove(&path);
                self.edits.drafts.remove(&path);
                self.edits.files.remove(&path);
                self.refresh(cx);
            }
            Some(Confirm::RemoveRemote(name)) => self.act(
                cx,
                move |git, repo| git.remove_remote(repo, &name),
                |_, _, _| {},
            ),
            None => {}
        }
        cx.notify();
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let message = self.message.read(cx).value().to_string();
        let amend = self.amend;
        let signoff = self.signoff.unwrap_or(self.prefs.signoff_default);
        let handle = window.window_handle();
        self.act(
            cx,
            move |git, repo| git.commit(repo, &message, amend, signoff),
            move |this, succeeded, cx| {
                if !succeeded {
                    return;
                }
                this.announce(true, cx);
                this.amend = false;
                let field = this.message.clone();
                // Clearing a text field needs the window.
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        field.update(cx, |field, cx| field.set_value("", window, cx));
                    });
                });
            },
        );
    }

    fn set_amend(&mut self, amend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.amend = amend;
        if amend && self.message.read(cx).value().is_empty() {
            // One quick local read, so that the message is there right away.
            if let Ok(message) = self.git.last_message(&self.path) {
                self.message
                    .update(cx, |field, cx| field.set_value(message, window, cx));
            }
        }
        cx.notify();
    }

    fn push(&mut self, force: bool, cx: &mut Context<Self>) {
        let behind = Arc::new(AtomicBool::new(false));
        let seen = behind.clone();
        let mode = match self.prefs.pull_mode {
            // Diverged by now: a fast-forward cannot work.
            PullMode::FfOnly => PullMode::Rebase,
            mode => mode,
        };
        self.act(
            cx,
            move |git, repo| {
                git.push(repo, force).inspect_err(|_| {
                    seen.store(!force && git.is_behind(repo), Ordering::Relaxed);
                })
            },
            move |this, succeeded, cx| {
                if succeeded {
                    this.announce(true, cx);
                } else if behind.load(Ordering::Relaxed) {
                    this.dialogs.confirm = Some(Confirm::PullThenPush(mode));
                }
            },
        );
    }

    /// Fetch, pull or switch, as in the overview but for this repository alone.
    fn run(&mut self, action: Action, cx: &mut Context<Self>) {
        self.run_then(action, false, cx);
    }

    /// [`RepoView::run`], and a push once it succeeded if `push` says so.
    fn run_then(&mut self, action: Action, push: bool, cx: &mut Context<Self>) {
        let ended = Arc::new(Mutex::new(None));
        let slot = ended.clone();
        let then = super::stash::stashing(&action);
        self.act_anyway(
            cx,
            move |git, repo| {
                let outcome = git.perform(repo, &action);
                let text = format!(
                    "{}: {}\n{}",
                    action_name(&action),
                    outcome_name(&outcome),
                    outcome_detail(&outcome)
                );
                let text = text.trim().to_owned();
                let result = match outcome {
                    Outcome::Done(_) | Outcome::Skipped(_) | Outcome::NeedsStash(..) => Ok(text),
                    _ => Err(text),
                };
                if let Ok(mut slot) = slot.lock() {
                    *slot = Some(outcome);
                }
                result
            },
            move |this, succeeded, cx| {
                let outcome = ended.lock().ok().and_then(|mut slot| slot.take());
                match (outcome, then) {
                    (Some(Outcome::NeedsStash(_, paths)), Some(then)) => {
                        this.dialogs.confirm = Some(Confirm::StashFirst(then, paths, push));
                    }
                    (Some(Outcome::Unresolved(_)), _) => this.show_page(Page::Changes, cx),
                    // Nothing was restored, so the stash is not a spare copy.
                    (Some(Outcome::Interrupted), _) => this.stashed_before = None,
                    (Some(Outcome::Done(_)), _) if push => this.push(false, cx),
                    _ if succeeded => this.announce(true, cx),
                    _ => {}
                }
            },
        );
    }

    fn confirm_text(confirm: &Confirm) -> String {
        match confirm {
            Confirm::Discard(changes) => match changes.as_slice() {
                [one] => t!("confirm_discard", file = one.path.display().to_string()),
                many => t!("confirm_discard_many", n = many.len()),
            },
            Confirm::DiscardLines(_, lines) => t!("confirm_discard_lines", n = lines.len()),
            Confirm::ForcePush => t!("confirm_force_push"),
            Confirm::DeleteBranch(name, false) => t!("confirm_delete_branch", name = name),
            Confirm::DeleteBranch(name, true) => t!("confirm_force_delete", name = name),
            Confirm::DeleteTag(name) => t!("confirm_delete_tag", name = name),
            Confirm::DropStash(stash) => t!("confirm_drop_stash", name = stash.message),
            Confirm::PullThenPush(PullMode::Merge) => t!("confirm_merge_then_push"),
            Confirm::PullThenPush(_) => t!("confirm_rebase_then_push"),
            Confirm::StashFirst(action, paths, _) => {
                const SHOWN: usize = 8;
                let mut files: Vec<String> = paths
                    .iter()
                    .take(SHOWN)
                    .map(|path| path.display().to_string())
                    .collect();
                if paths.len() > SHOWN {
                    files.push(format!("… +{}", paths.len() - SHOWN));
                }
                t!(
                    match action {
                        Action::StashSwitch(_) => "confirm_stash_switch",
                        _ => "confirm_stash_pull",
                    },
                    files = files.join("\n")
                )
            }
            Confirm::Reset { mode, subject, .. } => match mode {
                Reset::Soft => t!("confirm_reset_soft", subject = subject),
                Reset::Mixed => t!("confirm_reset_mixed", subject = subject),
                Reset::Hard => t!("confirm_reset_hard", subject = subject),
                Reset::Keep => t!("confirm_reset_keep", subject = subject),
            },
            Confirm::RemoveRemote(name) => t!("confirm_remove_remote", name = name),
            Confirm::Abort(Operation::Rebase) => t!("confirm_abort_rebase"),
            Confirm::Abort(_) => t!("confirm_abort"),
            Confirm::AbortSquash => t!("confirm_abort_squash"),
            Confirm::TakeSide(path, _) => {
                t!("confirm_take_side", file = path.display().to_string())
            }
            Confirm::MergeEditor(path) => {
                t!("confirm_merge_editor", file = path.display().to_string())
            }
            Confirm::Rebase(_, name) => t!("confirm_rebase", name = name),
            Confirm::RemoveWorktree(path, force) => {
                let folder = path.display().to_string();
                if *force {
                    t!("confirm_force_worktree", folder = folder)
                } else {
                    t!("confirm_remove_worktree", folder = folder)
                }
            }
            Confirm::Overwrite(path) => {
                t!("confirm_overwrite", file = path.display().to_string())
            }
            Confirm::DropEdits(path) => {
                t!("confirm_drop_edits", file = path.display().to_string())
            }
        }
        .into()
    }
}
