//! The window: the repositories of the overview, the open tabs and what runs
//! for them. `docs/ARCHITECTURE.md` says where each screen is.

mod across;
mod bar;
mod cleanup;
mod clone;
mod command;
mod link;
mod modal;
mod notifications;
mod outline;
mod overview;
mod peek;
mod plugin_install;
mod plugins;
mod prompt;
mod render;
mod repo;
mod schema;
mod settings;
mod shell;
mod stash;
mod style;
#[cfg(test)]
mod tests;
mod viewer;
mod xsd;

use crate::worker;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::AppMenuBar;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use keel_git::{
    Action, Change, Commit, Git, GitError, MIN_VERSION, Outcome, Search, Snapshot, normalize,
    run_pool, scan,
};
use rust_i18n::t;

use crate::config::{Config, Draft, RepoEntry, load_drafts};
use crate::model::{Column, Job, Line, Row};
use crate::secrets::{Secrets, SystemVault};

/// File beside the settings that holds unsaved editor text.
const DRAFTS: &str = "drafts.toml";

/// Commits listed in the detail panel.
const COMMITS: usize = 15;

/// Result of looking for git at startup.
pub struct Setup {
    pub git: Git,
    pub env_read: bool,
    /// The login shell's environment, for programs other than git.
    pub env: Vec<(OsString, OsString)>,
    /// What plugins keep in the keychain.
    pub secrets: Arc<Secrets>,
    pub version: Result<Option<(u32, u32)>, GitError>,
}

impl Setup {
    pub fn load() -> Self {
        let env = keel_git::login_env();
        let env_read = env.is_some() || cfg!(windows);
        let env = env.unwrap_or_default();
        let git = Git::new(env.clone(), std::env::current_exe().ok());
        let version = git.version();
        Self {
            secrets: Arc::new(Secrets::new(Arc::new(SystemVault))),
            git,
            env_read,
            env,
            version,
        }
    }

    fn usable(&self) -> bool {
        matches!(&self.version, Ok(Some(version)) if *version >= MIN_VERSION)
    }
}

/// What the detail panel reads of the focused repository only.
struct Details {
    path: PathBuf,
    changes: Vec<Change>,
    commits: Vec<Commit>,
}

/// What a scan found and the user has not accepted yet.
struct Candidate {
    found: Found,
    checked: bool,
}

enum Found {
    Repo(RepoEntry),
}

impl Found {
    fn path(&self) -> &Path {
        match self {
            Found::Repo(entry) => &entry.path,
        }
    }
}

struct Running {
    cancel: Arc<AtomicBool>,
    total: usize,
    done: usize,
    skipped: usize,
    failed: usize,
}

enum Progress {
    Started(PathBuf),
    Finished(PathBuf, Outcome),
}

/// The plugins of the window and what is in flight for them.
struct PluginHost {
    /// The running plugins, by id.
    loaded: BTreeMap<String, plugins::Loaded>,
    /// Tabs a plugin asked for, opened with the next frame.
    opens: Vec<shell::Tab>,
    /// The text fields of the settings plugins add, by plugin and setting.
    inputs: std::collections::HashMap<(String, String), (Entity<InputState>, Subscription)>,
    /// Plugin id to the newest tag of its repository, where that is not the one built.
    updates: std::collections::HashMap<String, String>,
    install: Option<plugin_install::PluginInstall>,
    /// The plugins whose secrets are being deleted.
    forgetting: HashSet<String>,
    /// For each plugin the last of its requests to the keychain, each answered
    /// after the one before.
    answering: HashMap<String, gpui_kit::Task<()>>,
    /// The secrets on their way into the keychain: plugin and key.
    writing: Vec<(String, String)>,
}

/// The reads of repository states that are under way, and how long they take.
struct Reads {
    /// Repositories whose state is being read; `true` asks for another round.
    refreshing: HashMap<PathBuf, bool>,
    /// When the last read of each began; none for one still waiting its turn.
    started: HashMap<PathBuf, Instant>,
    /// How long the last read of each took.
    took: HashMap<PathBuf, Duration>,
    /// Reads asked for since `refreshing` was last empty, for the progress bar.
    asked: usize,
}

/// Which rows the overview lists, and in what order.
struct Listing {
    lines: Vec<Line>,
    sort: (Column, bool),
    grouped: bool,
    /// Only repositories with something to finish or push are listed.
    attention: bool,
    filter: Entity<InputState>,
    scroll: UniformListScrollHandle,
}

/// The field below the bar that switches the branch.
struct BranchSwitch {
    input: Entity<InputState>,
    /// The branch field below the bar is open.
    open: bool,
    /// Of all repositories, for the suggestions below that field.
    names: BTreeSet<String>,
}

pub struct Keel {
    setup: Option<Setup>,
    host: PluginHost,
    config: Config,
    /// `None` if the file must not be written, e.g. because it could not be read.
    config_path: Option<PathBuf>,
    rows: Vec<Row>,
    list: Listing,
    /// The repository shown in the detail panel.
    focused: Option<PathBuf>,
    /// Files and commits of that repository, once read.
    details: Option<Details>,
    pending: Option<Vec<Candidate>>,
    running: Option<Running>,
    reading: Reads,
    /// Notifications that wait for a window to be shown in.
    toasts: Vec<Notification>,
    scanning: bool,
    clone: Option<clone::CloneDialog>,
    /// Search and activity over all repositories.
    across: across::Across,
    notifications: notifications::Notifications,
    /// What the repository tab about to be shown should show.
    reveal: Option<(PathBuf, repo::Reveal)>,
    /// The branches offered for deletion, while asked.
    cleanup: Option<cleanup::Cleanup>,
    /// Counts the lists of branches asked for.
    generation: u64,
    /// Passphrases ssh is waiting for.
    prompts: prompt::Prompts,
    /// Unsaved editor text of the last run, until its tab is shown.
    drafts: Vec<Draft>,
    notice: Option<String>,
    /// The status bar's message is shown in full.
    message_open: bool,
    /// The hidden sidebar is shown over the page: from resting on its button
    /// until the pointer passes its right edge.
    peek: Entity<peek::Peek>,
    /// The command center, while it is open.
    palette: Option<command::Palette>,
    /// Where keys go while no field has them.
    focus: FocusHandle,
    /// Open tabs and the one shown.
    tabs: Vec<shell::Tab>,
    active: usize,
    /// State of the open repository tabs.
    repo_tabs: std::collections::HashMap<PathBuf, (Entity<repo::RepoView>, [Subscription; 5])>,
    /// The dialogs on screen.
    modals: modal::OpenModals,
    /// The menu bar drawn in the title bar, where the system has none.
    menu_bar: Option<Entity<AppMenuBar>>,
    /// A bulk action asked about because servers run.
    confirm: Option<link::Confirm>,
    stash: Option<stash::Stash>,
    /// The theme's own code font and size.
    code_font: Option<(SharedString, Pixels)>,
    /// The text fields of the settings, once they are shown.
    fields: std::collections::HashMap<settings::Field, (Entity<InputState>, Subscription)>,
    /// The settings' lists to pick from.
    choices: std::collections::HashMap<&'static str, (Entity<settings::Choice>, Subscription)>,
    /// Asked whether to stop the servers and quit.
    quit_asked: bool,
    /// Quits once no server is left.
    quitting: bool,
    switcher: BranchSwitch,
    _subscriptions: Vec<Subscription>,
}

/// The tabs of last time and the one that was shown, without the folders that
/// are gone since.
fn restore_tabs(config: &Config, there: impl Fn(&Path) -> bool) -> (Vec<shell::Tab>, usize) {
    let mut tabs: Vec<shell::Tab> = Vec::new();
    for tab in &config.tabs {
        let gone = match tab {
            shell::Tab::Repo(path) => !there(path),
            shell::Tab::Plugin { plugin, .. } => !config
                .plugins
                .iter()
                .any(|entry| entry.enabled && &entry.id == plugin),
            _ => false,
        };
        if !gone && !tabs.contains(tab) {
            tabs.push(tab.clone());
        }
    }
    if tabs.is_empty() {
        tabs.push(shell::Tab::Overview);
    }
    let active = config
        .tabs
        .get(config.active_tab)
        .and_then(|shown| tabs.iter().position(|tab| tab == shown))
        .unwrap_or_default();
    (tabs, active)
}

/// How long a read counts as new enough not to be repeated on focus.
pub(crate) const FRESH: Duration = Duration::from_secs(2);

/// With several reads at a time, a slow repository started last makes all wait
/// for it alone. One never read may be slow, so it goes first, too.
fn slowest_first(paths: &mut [PathBuf], took: &HashMap<PathBuf, Duration>) {
    paths.sort_by_key(|path| Reverse(took.get(path).copied().unwrap_or(Duration::MAX)));
}

impl Keel {
    pub fn new(
        config_path: Option<PathBuf>,
        load: impl FnOnce() -> Setup + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut notice = None;
        let (config, config_path) = match config_path {
            Some(path) => match Config::load(&path) {
                Ok(config) => (config, Some(path)),
                Err(error) => {
                    let file = path.display().to_string();
                    notice = Some(t!("config_broken", file = file, error = error).into());
                    (Config::default(), None)
                }
            },
            None => (Config::default(), None),
        };
        if let Some(language) = &config.language {
            rust_i18n::set_locale(language);
        }

        let filter = cx.new(|cx| InputState::new(window, cx));
        let branch = cx.new(|cx| InputState::new(window, cx));
        let query = cx.new(|cx| InputState::new(window, cx));
        let changed =
            |this: &mut Self, _: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>| {
                if matches!(event, InputEvent::Change) {
                    this.arrange(cx);
                }
            };
        let drafts = config_path
            .as_ref()
            .map_or_else(
                || Ok(Vec::new()),
                |path| load_drafts(&path.with_file_name(DRAFTS)),
            )
            .unwrap_or_else(|error| {
                notice = Some(t!("drafts_broken", error = error).into());
                Vec::new()
            });
        if !drafts.is_empty() {
            let files: Vec<String> = drafts
                .iter()
                .map(|draft| draft.repo.join(&draft.file).display().to_string())
                .collect();
            notice = Some(t!("drafts_kept", files = files.join(", ")).into());
        }

        let subscriptions = vec![
            cx.subscribe(&filter, changed),
            cx.subscribe(&branch, changed),
            cx.subscribe(&query, |this: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.search_all(cx);
                }
            }),
            cx.observe_window_appearance(window, |this, window, cx| {
                this.apply_theme(window, cx);
            }),
            // Repositories change behind the app's back, in a terminal or editor.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() && this.config.refresh_on_focus.unwrap_or(true) {
                    this.refresh_on_focus(cx);
                }
            }),
            cx.on_app_quit(|this: &mut Self, cx| {
                this.keep_drafts(cx);
                // Also when quit from the Dock, which asks nobody.
                this.stop_plugins_now();
                async {}
            }),
        ];

        let prompts = prompt::Prompts::new(window, cx);

        cx.spawn(async move |this, cx| {
            let setup = cx.background_spawn(async move { load() }).await;
            this.update(cx, |this, cx| {
                setup.git.set_network_timeout(this.config.network_seconds());
                this.setup = Some(setup);
                this.refresh_all(cx);
                this.start_plugins(cx);
                this.check_plugin_updates(cx);
                cx.notify();
            })
        })
        .detach();

        // Dragged dividers are remembered, also by pages drawn later.
        cx.set_global(style::Panes(config.panes.clone()));
        cx.observe_global::<style::Panes>(|this: &mut Self, cx| {
            this.config.panes = cx.global::<style::Panes>().0.clone();
            this.save();
        })
        .detach();

        let (tabs, active) = restore_tabs(&config, |path| path.exists());

        let mut this = Self {
            setup: None,
            host: PluginHost {
                loaded: Default::default(),
                opens: Vec::new(),
                inputs: Default::default(),
                updates: Default::default(),
                install: None,
                forgetting: HashSet::new(),
                answering: HashMap::new(),
                writing: Vec::new(),
            },
            rows: config.repos.iter().cloned().map(Row::new).collect(),
            config,
            config_path,
            list: Listing {
                lines: Vec::new(),
                sort: (Column::Name, false),
                grouped: false,
                attention: false,
                filter,
                scroll: UniformListScrollHandle::new(),
            },
            focused: None,
            details: None,
            pending: None,
            running: None,
            reading: Reads {
                refreshing: Default::default(),
                started: Default::default(),
                took: Default::default(),
                asked: 0,
            },
            toasts: Vec::new(),
            scanning: false,
            clone: None,
            across: across::Across::new(query),
            notifications: Default::default(),
            reveal: None,
            cleanup: None,
            generation: 0,
            prompts,
            drafts,
            notice,
            message_open: false,
            peek: cx.new(|_| Default::default()),
            palette: None,
            focus: cx.focus_handle(),
            tabs,
            active,
            repo_tabs: Default::default(),
            modals: Vec::new(),
            menu_bar: (!cfg!(target_os = "macos")).then(|| AppMenuBar::new(cx)),
            confirm: None,
            stash: None,
            code_font: None,
            fields: Default::default(),
            choices: Default::default(),
            quit_asked: false,
            quitting: false,
            switcher: BranchSwitch {
                input: branch,
                open: false,
                names: Default::default(),
            },
            _subscriptions: subscriptions,
        };
        this.arrange(cx);
        this.apply_theme(window, cx);
        this.focus.focus(window, cx);
        plugins::menus::bind(cx);
        this.set_menus(cx);
        // A closed dialog takes the focus with it; shortcuts must go on working.
        cx.on_focus_lost(window, |this, window, cx| this.focus.focus(window, cx))
            .detach();
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            view.update(cx, |this, cx| {
                let may = this.may_close(cx);
                if may {
                    this.keep_drafts(cx);
                }
                may
            })
            .unwrap_or(true)
        });
        this
    }

    fn git(&self) -> Option<&Git> {
        self.setup.as_ref().filter(|s| s.usable()).map(|s| &s.git)
    }

    /// Recomputes which rows are shown, and in which order.
    fn arrange(&mut self, cx: &mut Context<Self>) {
        let filter = self.list.filter.read(cx).value();
        let (column, descending) = self.list.sort;
        self.list.lines = crate::model::lines(
            &self.rows,
            &filter,
            column,
            descending,
            self.list.grouped,
            self.list.attention,
        );
        cx.notify();
    }

    fn save(&mut self) {
        if let Err(error) = self.try_save() {
            self.notice = Some(t!("config_not_saved", error = error).into());
        }
    }

    fn try_save(&mut self) -> Result<(), String> {
        self.config.repos = self.rows.iter().map(|row| row.entry.clone()).collect();
        self.config.tabs = self.tabs.clone();
        self.config.active_tab = self.active;
        match &self.config_path {
            Some(path) => self.config.save(path),
            None => Ok(()),
        }
    }

    fn row_mut(&mut self, path: &std::path::Path) -> Option<&mut Row> {
        self.rows.iter_mut().find(|row| row.entry.path == path)
    }

    fn refresh_all(&mut self, cx: &mut Context<Self>) {
        let paths = self
            .rows
            .iter()
            .filter(|row| !row.busy())
            .map(|row| row.entry.path.clone())
            .collect();
        self.refresh(paths, cx);
    }

    /// Reads what may have changed while the window was left. What a read is
    /// about to answer, or has just answered, is not read again: switching back
    /// and forth would read every repository twice.
    fn refresh_on_focus(&mut self, cx: &mut Context<Self>) {
        let paths = self
            .rows
            .iter()
            .filter(|row| !row.busy() && self.is_stale(&row.entry.path))
            .map(|row| row.entry.path.clone())
            .collect();
        self.refresh(paths, cx);
        self.refresh_stale_repo_tab(cx);
    }

    fn is_stale(&self, path: &Path) -> bool {
        match self.reading.started.get(path) {
            Some(started) => started.elapsed() >= FRESH,
            None => !self.reading.refreshing.contains_key(path),
        }
    }

    /// Reads the state of the repositories in the background.
    fn refresh(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(git) = self.git().cloned() else {
            return;
        };
        if self.reading.refreshing.is_empty() {
            self.reading.asked = 0;
        }
        let mut paths: Vec<PathBuf> = paths
            .into_iter()
            .filter(|path| match self.reading.refreshing.get_mut(path) {
                // Already being read, possibly from before a change: read again after.
                Some(again) => {
                    *again = true;
                    false
                }
                None => {
                    self.reading.refreshing.insert(path.clone(), false);
                    true
                }
            })
            .collect();
        if paths.is_empty() {
            return;
        }
        self.reading.asked += paths.len();
        for path in &paths {
            self.reading.started.remove(path);
        }
        slowest_first(&mut paths, &self.reading.took);
        // No snapshot yet: the read has begun.
        let (sender, receiver) =
            async_channel::unbounded::<(PathBuf, Option<Result<Snapshot, String>>)>();
        let jobs = self.config.jobs();
        worker::spawn(move || {
            run_pool(paths, jobs, |path| {
                let _ = sender.send_blocking((path.clone(), None));
                let snapshot = git.snapshot(&path);
                let _ = sender.send_blocking((path, Some(snapshot)));
            });
        });
        cx.spawn(async move |this, cx| {
            while let Ok((path, snapshot)) = receiver.recv().await {
                this.update(cx, |this, cx| {
                    let Some(snapshot) = snapshot else {
                        this.reading.started.insert(path, Instant::now());
                        return;
                    };
                    if let Some(started) = this.reading.started.get(&path) {
                        this.reading.took.insert(path.clone(), started.elapsed());
                    }
                    let again = this.reading.refreshing.remove(&path) == Some(true);
                    if let Some(row) = this.row_mut(&path) {
                        row.snapshot = Some(snapshot);
                    }
                    if this.focused.as_ref() == Some(&path) {
                        this.load_details(cx);
                    }
                    if again {
                        this.refresh(vec![path], cx);
                    }
                    this.arrange(cx);
                })?;
            }
            gpui_kit::private::anyhow::Ok(())
        })
        .detach();
    }

    /// Shows the branch field, and reads the names it suggests.
    fn open_switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.switcher.open = true;
        self.switcher
            .input
            .update(cx, |input, cx| input.focus(window, cx));
        self.switcher.names.clear();
        let paths = self.rows.iter().map(|row| row.entry.path.clone()).collect();
        self.gather(
            paths,
            Default::default(),
            |git, repo| git.branch_names(repo).unwrap_or_default(),
            |this, _, names| this.switcher.names.extend(names),
            cx,
        );
        cx.notify();
    }

    /// Shows the repository in the detail panel.
    fn focus_repo(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.focused = Some(path);
        self.load_details(cx);
        cx.notify();
    }

    fn load_details(&mut self, cx: &mut Context<Self>) {
        let (Some(git), Some(path)) = (self.git().cloned(), self.focused.clone()) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let details = cx
                .background_spawn(async move {
                    // An unreadable repository says why through its snapshot.
                    Details {
                        changes: git.changes(&path).unwrap_or_default(),
                        commits: git
                            .log(&path, &["HEAD".into()], &Search::None, COMMITS)
                            .unwrap_or_default(),
                        path,
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                // Another repository may have been focused since.
                if this.focused.as_ref() == Some(&details.path) {
                    this.details = Some(details);
                    cx.notify();
                }
            })
        })
        .detach();
    }

    /// The row chosen for the detail panel.
    fn focused_row(&self) -> Option<usize> {
        let focused = self.focused.as_ref()?;
        self.rows.iter().position(|row| &row.entry.path == focused)
    }

    /// What was picked to act on: the focused row, which outweighs the checked
    /// ones, else those.
    fn picked(&self) -> Vec<usize> {
        match self.focused_row() {
            Some(index) => vec![index],
            None => self
                .rows
                .iter()
                .enumerate()
                .filter(|(_, row)| row.checked)
                .map(|(index, _)| index)
                .collect(),
        }
    }

    /// The picked repositories, or all visible ones if none is.
    fn targets(&self) -> Vec<usize> {
        let picked = self.picked();
        if !picked.is_empty() {
            return picked;
        }
        self.targets_visible()
    }

    /// Runs `action` on the repositories. `batch` keeps the credential manager
    /// from opening a window per repository.
    fn run(&mut self, action: Action, targets: Vec<usize>, batch: bool, cx: &mut Context<Self>) {
        let Some(git) = self.git() else { return };
        if self.running.is_some() || targets.is_empty() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let mut git = git
            .cancellable(cancel.clone())
            .with_asker(self.prompts.asker(cancel.clone()));
        if batch {
            git = git.batch();
        }
        self.running = Some(Running {
            cancel,
            total: targets.len(),
            done: 0,
            skipped: 0,
            failed: 0,
        });
        self.notice = None;

        // One job per family: worktrees share their repository's locks.
        let mut families: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
        for index in targets {
            let Some(row) = self.rows.get_mut(index) else {
                continue;
            };
            row.job = Job::Queued;
            families
                .entry(row.entry.family().to_owned())
                .or_default()
                .push(row.entry.path.clone());
        }
        let jobs: Vec<Vec<PathBuf>> = families.into_values().collect();

        // Asked about once the run ends.
        self.stash = None;
        let mut refused = Vec::new();
        let (sender, receiver) = async_channel::unbounded();
        let work = action.clone();
        let workers = self.config.jobs();
        worker::spawn(move || {
            run_pool(jobs, workers, |family| {
                let send = |progress| drop(sender.send_blocking(progress));
                // One fetch covers all worktrees of a repository.
                let mut fetched = None;
                for path in family {
                    send(Progress::Started(path.clone()));
                    let outcome = match (&work, &fetched) {
                        (Action::Fetch { .. }, Some(outcome)) => Outcome::clone(outcome),
                        _ => git.perform(&path, &work),
                    };
                    fetched = Some(outcome.clone());
                    send(Progress::Finished(path, outcome));
                }
            });
        });
        cx.spawn(async move |this, cx| {
            while let Ok(progress) = receiver.recv().await {
                this.update(cx, |this, cx| {
                    match progress {
                        Progress::Started(path) => {
                            if let Some(row) = this.row_mut(&path) {
                                row.job = Job::Running;
                            }
                        }
                        Progress::Finished(path, outcome) => {
                            if let Some(running) = &mut this.running {
                                running.done += 1;
                                match outcome {
                                    Outcome::Done(_) => {}
                                    // Not a failure: the run asks about these.
                                    Outcome::Skipped(_)
                                    | Outcome::Cancelled
                                    | Outcome::NeedsStash(..) => running.skipped += 1,
                                    _ => running.failed += 1,
                                }
                            }
                            if let Outcome::NeedsStash(_, files) = &outcome {
                                refused.push(stash::Refused {
                                    path: path.clone(),
                                    files: files.clone(),
                                    checked: true,
                                });
                            }
                            if let Some(row) = this.row_mut(&path) {
                                row.job = Job::Finished(action.clone(), outcome);
                            }
                            this.refresh(vec![path], cx);
                        }
                    }
                    cx.notify();
                })?;
            }
            this.update(cx, |this, cx| {
                if let Some(running) = this.running.take() {
                    let cancelled = running.cancel.load(Ordering::Relaxed);
                    this.prompts.end(&running.cancel);
                    if let Some(then) = stash::stashing(&action)
                        && !cancelled
                        && !refused.is_empty()
                    {
                        // In the order of their names, not of who finished first.
                        refused.sort_by(|a, b| a.path.cmp(&b.path));
                        this.stash = Some(stash::Stash {
                            then,
                            repos: std::mem::take(&mut refused),
                        });
                    }
                    let text = t!(
                        "summary",
                        action = render::action_name(&action),
                        done = running.done - running.skipped - running.failed,
                        skipped = running.skipped,
                        failed = running.failed
                    );
                    this.toasts.push(if running.failed > 0 {
                        Notification::error(text)
                    } else {
                        Notification::success(text)
                    });
                }
                this.refresh_repo_tab(cx);
                cx.notify();
            })
        })
        .detach();
        cx.notify();
    }

    fn cancel(&mut self) {
        if let Some(running) = &self.running {
            // Sets the flag before the questions are dropped, so that git does not go on.
            self.prompts.end(&running.cancel);
        }
        // "Cancel all" also answers a clone or a tab that asks.
        self.prompts.clear();
    }

    fn pick_folders(&mut self, cx: &mut Context<Self>) {
        self.pick(Self::add_folders, cx);
    }

    /// Asks for folders and hands them to `then`.
    fn pick(
        &mut self,
        then: fn(&mut Self, Vec<PathBuf>, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return Ok(());
            };
            this.update(cx, |this, cx| then(this, paths, cx))
        })
        .detach();
    }

    /// Scans the folders. A picked folder that is itself the only repository is
    /// added right away; everything else is offered for selection first.
    fn add_folders(&mut self, folders: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.scan_folders(folders, true, cx);
    }

    fn rescan(&mut self, cx: &mut Context<Self>) {
        self.scan_folders(self.config.scan_roots.clone(), false, cx);
    }

    fn scan_folders(&mut self, folders: Vec<PathBuf>, direct: bool, cx: &mut Context<Self>) {
        let (depth, skip) = (self.config.depth(), self.config.scan_skip.clone());
        self.scan_in_background(
            folders,
            move |folder| scan(folder, depth, &skip),
            move |this, found, cx| {
                let mut known: HashSet<PathBuf> =
                    this.rows.iter().map(|row| row.entry.path.clone()).collect();
                let mut added = Vec::new();
                let mut offered = Vec::new();
                for (folder, found) in found {
                    let single = direct && matches!(found.as_slice(), [one] if one.path == folder);
                    for repo in found {
                        if !known.insert(repo.path.clone()) {
                            continue;
                        }
                        let entry = RepoEntry {
                            path: repo.path,
                            main: repo.main,
                            root: (!single).then(|| folder.clone()),
                        };
                        if single {
                            added.push(entry);
                        } else {
                            offered.push(Candidate {
                                found: Found::Repo(entry),
                                checked: true,
                            });
                        }
                    }
                }
                if added.is_empty() && offered.is_empty() {
                    this.notice = Some(t!("nothing_new").into());
                }
                this.add(added, cx);
                if !offered.is_empty() {
                    this.pending = Some(offered);
                }
                cx.notify();
            },
            cx,
        );
    }

    /// Runs `scan` on each of the folders that exists, off the UI thread, one
    /// scan at a time, and hands the results by folder to `done`.
    fn scan_in_background<T: Send + 'static>(
        &mut self,
        folders: Vec<PathBuf>,
        scan: impl Fn(&Path) -> T + Send + 'static,
        done: impl FnOnce(&mut Self, Vec<(PathBuf, T)>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        self.notice = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn(async move {
                    folders
                        .into_iter()
                        .filter(|folder| folder.is_dir())
                        .map(|folder| {
                            let folder = normalize(&folder);
                            let found = scan(&folder);
                            (folder, found)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |this, cx| {
                this.scanning = false;
                done(this, found, cx);
            })
        })
        .detach();
    }

    fn add(&mut self, entries: Vec<RepoEntry>, cx: &mut Context<Self>) {
        if entries.is_empty() {
            return;
        }
        let paths = entries.iter().map(|entry| entry.path.clone()).collect();
        for entry in entries {
            if let Some(root) = &entry.root
                && !self.config.scan_roots.contains(root)
            {
                self.config.scan_roots.push(root.clone());
            }
            self.rows.push(Row::new(entry));
        }
        self.save();
        self.refresh(paths, cx);
        self.arrange(cx);
    }

    fn accept_pending(&mut self, cx: &mut Context<Self>) {
        let mut repos = Vec::new();
        for candidate in self.pending.take().into_iter().flatten() {
            match candidate.found {
                _ if !candidate.checked => {}
                Found::Repo(entry) => repos.push(entry),
            }
        }
        self.add(repos, cx);
        cx.notify();
    }

    /// Takes the picked repositories out of the list; no file is touched.
    fn remove_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let removed: Vec<PathBuf> = self
            .picked()
            .into_iter()
            .filter_map(|index| self.rows.get(index))
            .filter(|row| !row.busy())
            .map(|row| row.entry.path.clone())
            .collect();
        for path in &removed {
            self.close_repo_tab(path, window, cx);
        }
        // The one thing deleted: the copy Keel made of a remote repository.
        if let Some(root) = self.cache_root() {
            for path in removed
                .iter()
                .filter(|path| crate::remote::is_ours(&root, path))
            {
                if let Err(error) = std::fs::remove_dir_all(path) {
                    self.notice = Some(error.to_string());
                }
            }
        }
        self.rows.retain(|row| !removed.contains(&row.entry.path));
        // A scan folder none of whose repositories is left is forgotten.
        let rows = &self.rows;
        self.config
            .scan_roots
            .retain(|root| rows.iter().any(|row| row.entry.root.as_ref() == Some(root)));
        if self
            .focused
            .as_ref()
            .is_some_and(|path| !self.rows.iter().any(|row| &row.entry.path == path))
        {
            self.focused = None;
        }
        self.save();
        self.arrange(cx);
    }
}
