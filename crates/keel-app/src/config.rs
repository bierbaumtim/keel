//! What the app remembers between starts. The state of a repository is never
//! stored; it is always read from git.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use keel_git::PullMode;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoEntry {
    pub path: PathBuf,
    /// For a linked worktree: the repository it belongs to.
    pub main: Option<PathBuf>,
    /// The scanned folder it was found in.
    pub root: Option<PathBuf>,
}

impl RepoEntry {
    /// Repositories with the same family share one git directory and its locks.
    pub fn family(&self) -> &Path {
        self.main.as_deref().unwrap_or(&self.path)
    }

    pub fn name(&self) -> String {
        match self.path.file_name() {
            // The copy of a remote repository is called `repo.git`.
            Some(name) => {
                let name = name.to_string_lossy();
                name.strip_suffix(".git").unwrap_or(&name).to_owned()
            }
            None => self.path.display().to_string(),
        }
    }
}

/// A program that adds to Keel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginEntry {
    /// Names it in tabs and in the file of its data.
    pub id: String,
    pub program: PathBuf,
    pub enabled: bool,
    /// The names of what it keeps in the keychain, never the values.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<String>,
    /// Where it was built from, if Keel did that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<PluginSource>,
}

/// A side of the overview that a plugin adds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewSide {
    pub plugin: String,
    pub id: String,
}

/// A git repository at a tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginSource {
    pub url: String,
    pub tag: String,
    /// The `name` in the `Cargo.toml` of the plugin, for a repository with several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// The plugin whose pages the tabs of Keel's own servers became.
const DOTNET_PLUGIN: &str = "dotnet";

/// A page open in the window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "TabRepr")]
pub enum Tab {
    Overview,
    Settings,
    Repo(PathBuf),
    /// A page of a plugin.
    Plugin {
        plugin: String,
        page: String,
    },
    /// Text in the files of all repositories.
    Search,
    /// Recent commits of all repositories.
    Activity,
    /// What GitHub and GitLab want you to look at.
    Notifications,
}

/// A tab as it may be stored, with those of earlier versions. An unknown one
/// would fail the whole file, and Keel would no longer save.
#[derive(Deserialize)]
enum TabRepr {
    Overview,
    Settings,
    Repo(PathBuf),
    /// Before the plugin: a project file, and a group by name.
    Server(PathBuf),
    Group(String),
    Plugin {
        plugin: String,
        page: String,
    },
    Search,
    Activity,
    Notifications,
}

impl From<TabRepr> for Tab {
    fn from(tab: TabRepr) -> Self {
        let dotnet = |page: String| Tab::Plugin {
            plugin: DOTNET_PLUGIN.into(),
            page,
        };
        match tab {
            TabRepr::Overview => Tab::Overview,
            TabRepr::Settings => Tab::Settings,
            TabRepr::Repo(path) => Tab::Repo(path),
            TabRepr::Server(path) => dotnet(format!("s:{}", path.display())),
            TabRepr::Group(name) => dotnet(format!("g:{name}")),
            TabRepr::Plugin { plugin, page } => Tab::Plugin { plugin, page },
            TabRepr::Search => Tab::Search,
            TabRepr::Activity => Tab::Activity,
            TabRepr::Notifications => Tab::Notifications,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub language: Option<String>,
    /// `system`, `light` or `dark`.
    pub theme: String,
    pub prune: bool,
    /// File lists show whole paths instead of a tree.
    pub file_list: bool,
    /// The repositories in the sidebar are folded away.
    pub repos_collapsed: bool,
    /// The side of the overview shown: Git when none, or when the plugin of it
    /// is not running (the choice is kept for when it is).
    pub overview_side: Option<OverviewSide>,
    /// The labels of the overview's switch name the plugin: "Plugin: title".
    pub overview_plugin_label: Option<bool>,
    pub sidebar_hidden: bool,
    /// `ff-only`, `merge` or `rebase`.
    pub pull: String,
    pub scan_roots: Vec<PathBuf>,
    /// The tabs open when the app was left, and the one shown.
    pub tabs: Vec<Tab>,
    pub active_tab: usize,
    pub repos: Vec<RepoEntry>,
    /// Programs the user added as plugins.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub plugins: Vec<PluginEntry>,
    /// The sizes dragged dividers were left at, the same for every repository.
    pub panes: BTreeMap<String, f32>,
    // `None` below follows the built-in default, also one that changes later.
    /// Folder levels searched by both scans.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scan_depth: Option<usize>,
    /// Folder names both scans leave out besides the built-in ones.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub scan_skip: Vec<String>,
    /// Names of files whose values are hidden besides the built-in ones.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub redact_patterns: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_on_focus: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signoff: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_editor: Option<bool>,
    /// Seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network_timeout: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_jobs: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wrap_files: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code_font: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code_size: Option<f32>,
}

pub const JOBS: usize = 8;

impl Default for Config {
    fn default() -> Self {
        Self {
            language: None,
            theme: "system".into(),
            prune: true,
            file_list: false,
            repos_collapsed: false,
            overview_side: None,
            overview_plugin_label: None,
            sidebar_hidden: false,
            pull: "ff-only".into(),
            scan_roots: Vec::new(),
            tabs: Vec::new(),
            active_tab: 0,
            repos: Vec::new(),
            plugins: Vec::new(),
            panes: BTreeMap::new(),
            scan_depth: None,
            scan_skip: Vec::new(),
            redact_patterns: Vec::new(),
            refresh_on_focus: None,
            signoff: None,
            merge_editor: None,
            network_timeout: None,
            git_jobs: None,
            wrap_files: None,
            code_font: None,
            code_size: None,
        }
    }
}

impl Config {
    pub fn default_path() -> Option<PathBuf> {
        Some(dirs::config_dir()?.join("keel").join("config.toml"))
    }

    /// A missing file is an empty configuration; an unreadable one is an error,
    /// so that the caller does not overwrite it.
    pub fn load(path: &Path) -> Result<Self, String> {
        match fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|error| error.to_string()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.to_string()),
        }
    }

    /// The plugin that one built from `source` replaces: an older version of it,
    /// or one of that name whose program is gone, as Keel's packages had one.
    pub fn replaced_by(
        &mut self,
        program: &Path,
        source: &PluginSource,
    ) -> Option<(&mut PluginEntry, bool)> {
        let older = |entry: &PluginEntry| {
            entry
                .source
                .as_ref()
                .is_some_and(|old| old.url == source.url && old.name == source.name)
        };
        let gone = |entry: &PluginEntry| {
            entry.program.file_name() == program.file_name() && !entry.program.exists()
        };
        // Whether it was built from the same place, or only has its name.
        let (at, same_source) = match self.plugins.iter().position(older) {
            Some(at) => (at, true),
            None => (self.plugins.iter().position(gone)?, false),
        };
        Some((self.plugins.get_mut(at)?, same_source))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string_pretty(self).map_err(|error| error.to_string())?;
        write(path, &text)
    }

    // The file may be edited by hand, so every number is kept in bounds.
    pub fn depth(&self) -> usize {
        self.scan_depth.unwrap_or(keel_git::MAX_DEPTH).clamp(1, 32)
    }

    pub fn jobs(&self) -> usize {
        self.git_jobs.unwrap_or(JOBS).clamp(1, 64)
    }

    pub fn network_seconds(&self) -> Option<u64> {
        self.network_timeout.map(|s| s.clamp(10, 3600))
    }

    pub fn pull_mode(&self) -> PullMode {
        match self.pull.as_str() {
            "merge" => PullMode::Merge,
            "rebase" => PullMode::Rebase,
            _ => PullMode::FfOnly,
        }
    }
}

/// Written beside the file and moved over it: never a half written file.
pub(crate) fn write(path: &Path, text: &str) -> Result<(), String> {
    let temporary = path.with_extension("toml.tmp");
    path.parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(&temporary, text))
        .and_then(|()| fs::rename(&temporary, path))
        .map_err(|error| error.to_string())
}

/// Text typed in the editor that was not saved when the app was quit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    pub repo: PathBuf,
    pub file: PathBuf,
    pub text: String,
    /// The file as it was then, so that a later change is noticed on saving.
    pub disk: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Drafts {
    draft: Vec<Draft>,
}

/// A file that cannot be read is put aside, where the next save does not
/// remove it; the error says where.
pub fn load_drafts(path: &Path) -> Result<Vec<Draft>, String> {
    let error = match fs::read_to_string(path) {
        Ok(text) => match toml::from_str::<Drafts>(&text) {
            Ok(drafts) => return Ok(drafts.draft),
            Err(error) => error.to_string(),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => error.to_string(),
    };
    let aside = path.with_extension("toml.broken");
    let kept = match fs::rename(path, &aside) {
        Ok(()) => aside,
        Err(_) => path.to_owned(),
    };
    Err(format!("{}: {error}", kept.display()))
}

/// No drafts, no file.
pub fn save_drafts(path: &Path, drafts: &[Draft]) -> Result<(), String> {
    if drafts.is_empty() {
        return match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.to_string()),
            _ => Ok(()),
        };
    }
    let drafts = Drafts {
        draft: drafts.to_vec(),
    };
    let text = toml::to_string_pretty(&drafts).map_err(|error| error.to_string())?;
    write(path, &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_drafts_and_removes_the_file_when_none_are_left() {
        let dir = std::env::temp_dir().join(format!("keel drafts {}", std::process::id()));
        let path = dir.join("drafts.toml");
        let drafts = [Draft {
            repo: "/r".into(),
            file: "a.rs".into(),
            text: "typed\n\"quoted\"\n".into(),
            disk: "old\r\n".into(),
        }];
        save_drafts(&path, &drafts).unwrap();
        assert_eq!(load_drafts(&path).unwrap(), drafts);
        save_drafts(&path, &[]).unwrap();
        assert!(!path.exists() && load_drafts(&path).unwrap().is_empty());
        // Half a file is kept, not taken for none and removed.
        fs::write(&path, "[[draft]]\nrepo = ").unwrap();
        assert!(load_drafts(&path).is_err());
        save_drafts(&path, &[]).unwrap();
        assert!(path.with_extension("toml.broken").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn survives_a_round_trip_and_rejects_garbage() {
        let dir = std::env::temp_dir().join(format!("keel config {}", std::process::id()));
        let path = dir.join("sub/config.toml");
        assert_eq!(Config::load(&path).unwrap(), Config::default());
        let config = Config {
            prune: false,
            pull: "rebase".into(),
            tabs: vec![
                Tab::Overview,
                Tab::Notifications,
                Tab::Repo("/a b/ü".into()),
                Tab::Plugin {
                    plugin: "demo".into(),
                    page: "notes".into(),
                },
            ],
            plugins: vec![PluginEntry {
                id: "demo".into(),
                program: "/p/demo".into(),
                enabled: true,
                secrets: Vec::new(),
                source: None,
            }],
            active_tab: 1,
            sidebar_hidden: true,
            scan_depth: Some(3),
            scan_skip: vec!["dist".into()],
            redact_patterns: vec!["*.local.yml".into()],
            signoff: Some(true),
            merge_editor: Some(true),
            code_size: Some(15.),
            panes: [("sidebar".into(), 312.5)].into(),
            repos: vec![RepoEntry {
                path: "/a b/ü".into(),
                main: None,
                root: Some("/a b".into()),
            }],
            ..Config::default()
        };
        // What was never changed is not written.
        Config::default().save(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("scan_depth") && !text.contains("code_"));
        config.save(&path).unwrap();
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), config);
        fs::write(&path, "repos = 3").unwrap();
        assert!(Config::load(&path).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    /// A file of Keel before the plugin can still be read, with its tabs.
    #[test]
    fn reads_an_old_file_with_servers() {
        let config: Config = toml::from_str(
            r#"
server_roots = ["/s"]
stop_grace = 5
scan_depth = 3
tabs = [{ Server = "/s/Api/Api.csproj" }, { Group = "All" }, "Overview"]

[[servers]]
path = "/s/Api/Api.csproj"
"#,
        )
        .unwrap();
        let page = |page: &str| Tab::Plugin {
            plugin: "dotnet".into(),
            page: page.into(),
        };
        assert_eq!(
            config.tabs,
            [page("s:/s/Api/Api.csproj"), page("g:All"), Tab::Overview]
        );
        assert_eq!(config.scan_depth, Some(3));
        assert!(config.plugins.is_empty());
    }

    #[test]
    fn a_built_plugin_replaces_its_older_version_or_a_missing_program() {
        let here = std::env::current_exe().unwrap();
        let file = here.file_name().unwrap();
        let source = |url: &str, name: &str| PluginSource {
            url: url.into(),
            tag: "v1".into(),
            name: Some(name.into()),
        };
        let entry = |id: &str, program: PathBuf, source| PluginEntry {
            id: id.into(),
            program,
            enabled: true,
            secrets: Vec::new(),
            source,
        };
        let mut config = Config {
            plugins: vec![
                entry("gone", Path::new("/gone").join(file), None),
                entry("present", here.clone(), None),
                entry("other", "/x/other".into(), Some(source("u", "other"))),
                entry("old", "/x/old".into(), Some(source("u", "p"))),
            ],
            ..Config::default()
        };
        let new = Path::new("/new").join(file);
        let mut id = |url: &str, name: &str| {
            config
                .replaced_by(&new, &source(url, name))
                .map(|(entry, _)| entry.id.clone())
        };
        assert_eq!(id("u", "p").as_deref(), Some("old"));
        assert_eq!(id("elsewhere", "p").as_deref(), Some("gone"));
        config.plugins.remove(0);
        // A program that is there is the user's own choice.
        assert!(
            config
                .replaced_by(&new, &source("elsewhere", "p"))
                .is_none()
        );
    }
}
