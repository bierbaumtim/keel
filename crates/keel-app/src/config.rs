//! What the app remembers between starts. The state of a repository is never
//! stored; it is always read from git.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use keel_git::PullMode;
use serde::{Deserialize, Serialize};
use serde_json::Value;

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

/// The id of the plugin that has the servers, which Keel had built in before.
pub const DOTNET_PLUGIN: &str = "dotnet";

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
    // What Keel kept for the servers before the .NET plugin. Read once, handed
    // to the plugin by `migrate_servers`, and never written again.
    #[serde(skip_serializing)]
    pub(crate) server_roots: Option<Value>,
    #[serde(skip_serializing)]
    pub(crate) servers: Option<Value>,
    #[serde(skip_serializing)]
    pub(crate) groups: Option<Value>,
    #[serde(skip_serializing)]
    pub(crate) dotnet: Option<Value>,
    #[serde(skip_serializing)]
    pub(crate) console_lines: Option<Value>,
    #[serde(skip_serializing)]
    pub(crate) stop_grace: Option<Value>,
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
            server_roots: None,
            servers: None,
            groups: None,
            dotnet: None,
            console_lines: None,
            stop_grace: None,
            panes: BTreeMap::new(),
            scan_depth: None,
            scan_skip: Vec::new(),
            redact_patterns: Vec::new(),
            refresh_on_focus: None,
            signoff: None,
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
            Ok(text) => {
                let mut config: Self = toml::from_str(&text).map_err(|error| error.to_string())?;
                config.migrate_servers(path)?;
                Ok(config)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Hands the servers Keel kept itself to the .NET plugin, once: its data
    /// file is written first, so that nothing is lost if this stops half way.
    fn migrate_servers(&mut self, path: &Path) -> Result<(), String> {
        let mut data = serde_json::Map::new();
        let old = [
            ("roots", self.server_roots.take()),
            ("servers", self.servers.take()),
            ("groups", self.groups.take()),
            ("dotnet", self.dotnet.take()),
            ("console_lines", self.console_lines.take()),
            ("stop_grace", self.stop_grace.take()),
        ];
        for (name, value) in old {
            match value {
                Some(Value::Null) | None => {}
                Some(Value::Array(list)) if list.is_empty() => {}
                Some(value) => {
                    data.insert(name.into(), value);
                }
            }
        }
        if data.is_empty() {
            return Ok(());
        }
        // The scan settings are shared with the repositories: copied, not moved.
        if let Some(depth) = self.scan_depth {
            data.insert("scan_depth".into(), depth.into());
        }
        if !self.scan_skip.is_empty() {
            data.insert("scan_skip".into(), self.scan_skip.clone().into());
        }
        let file = path
            .with_file_name("plugins")
            .join(format!("{DOTNET_PLUGIN}.json"));
        // Data the plugin has saved since is newer than these.
        if !file.exists() {
            crate::plugin::save_data(path, DOTNET_PLUGIN, &Value::Object(data))?;
        }
        if !self.plugins.iter().any(|plugin| plugin.id == DOTNET_PLUGIN) {
            let name = if cfg!(windows) {
                "keel-dotnet.exe"
            } else {
                "keel-dotnet"
            };
            // Next to the program, where the packages put it.
            let program = std::env::current_exe()
                .map_or_else(|_| PathBuf::from(name), |exe| exe.with_file_name(name));
            self.plugins.push(PluginEntry {
                id: DOTNET_PLUGIN.into(),
                program,
                enabled: true,
                source: None,
            });
        }
        Ok(())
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
                source: None,
            }],
            active_tab: 1,
            sidebar_hidden: true,
            scan_depth: Some(3),
            scan_skip: vec!["dist".into()],
            redact_patterns: vec!["*.local.yml".into()],
            signoff: Some(true),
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

    /// A file of Keel before the plugin: its servers go to the plugin's data,
    /// its tabs to the plugin's pages, and nothing of it is written again.
    #[test]
    fn hands_the_servers_of_an_old_file_to_the_plugin() {
        let dir = std::env::temp_dir().join(format!("keel config old {}", std::process::id()));
        let path = dir.join("config.toml");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            &path,
            r#"
server_roots = ["/s"]
dotnet = "/usr/bin/dotnet"
stop_grace = 5
servers_collapsed = true
scan_depth = 3
tabs = [{ Server = "/s/Api/Api.csproj" }, { Group = "All" }, "Overview"]

[[servers]]
path = "/s/Api/Api.csproj"
root = "/s"
label = "Shop"

[[groups]]
name = "All"
servers = ["/s/Api/Api.csproj"]
"#,
        )
        .unwrap();
        let config = Config::load(&path).unwrap();
        let page = |page: &str| Tab::Plugin {
            plugin: "dotnet".into(),
            page: page.into(),
        };
        assert_eq!(
            config.tabs,
            [page("s:/s/Api/Api.csproj"), page("g:All"), Tab::Overview]
        );
        assert_eq!(config.plugins.len(), 1);
        assert_eq!(config.plugins[0].id, "dotnet");
        let data = crate::plugin::load_data(&path, "dotnet").unwrap();
        assert_eq!(data["roots"][0], "/s");
        assert_eq!(data["servers"][0]["label"], "Shop");
        assert_eq!(data["groups"][0]["name"], "All");
        assert_eq!(data["stop_grace"], 5);
        assert_eq!(data["scan_depth"], 3);
        // Saved and read again: nothing is handed over twice.
        config.save(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("servers") && !text.contains("stop_grace"));
        crate::plugin::save_data(&path, "dotnet", &serde_json::json!({"roots": ["/new"]})).unwrap();
        let again = Config::load(&path).unwrap();
        assert_eq!(again.plugins.len(), 1);
        assert_eq!(
            crate::plugin::load_data(&path, "dotnet").unwrap()["roots"][0],
            "/new"
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
