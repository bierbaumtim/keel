//! What the app remembers between starts. The state of a repository is never
//! stored; it is always read from git.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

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
            Some(name) => name.to_string_lossy().into_owned(),
            None => self.path.display().to_string(),
        }
    }
}

/// A .NET project that can be run as a server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerEntry {
    /// The `.csproj` file.
    pub path: PathBuf,
    /// The scanned folder it was found in.
    pub root: PathBuf,
    /// A name of the user's own, to tell projects apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

impl ServerEntry {
    pub fn name(&self) -> String {
        self.label.clone().unwrap_or_else(|| self.file_name())
    }

    /// The name of the project file, without `.csproj`.
    pub fn file_name(&self) -> String {
        self.path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
}

/// Servers shown together, as one tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerGroup {
    pub name: String,
    /// Project files.
    pub servers: Vec<PathBuf>,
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

/// A git repository at a tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginSource {
    pub url: String,
    pub tag: String,
}

/// A page open in the window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tab {
    Overview,
    Settings,
    Repo(PathBuf),
    /// A project file.
    Server(PathBuf),
    /// A group of servers, by name.
    Group(String),
    /// A page of a plugin.
    Plugin {
        plugin: String,
        page: String,
    },
    /// Text in the files of all repositories.
    Search,
    /// Recent commits of all repositories.
    Activity,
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
    /// The same for the servers.
    pub servers_collapsed: bool,
    pub sidebar_hidden: bool,
    /// The overview shows the servers, not the repositories.
    pub overview_servers: bool,
    /// `ff-only`, `merge` or `rebase`.
    pub pull: String,
    pub scan_roots: Vec<PathBuf>,
    /// The tabs open when the app was left, and the one shown.
    pub tabs: Vec<Tab>,
    pub active_tab: usize,
    pub repos: Vec<RepoEntry>,
    /// The folders projects were searched in.
    pub server_roots: Vec<PathBuf>,
    pub servers: Vec<ServerEntry>,
    pub groups: Vec<ServerGroup>,
    /// Programs the user added as plugins.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub plugins: Vec<PluginEntry>,
    /// The `dotnet` to use instead of the one on the `PATH`.
    pub dotnet: Option<String>,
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
    pub console_lines: Option<usize>,
    /// Seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_grace: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wrap_files: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code_font: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code_size: Option<f32>,
}

pub const JOBS: usize = 8;
pub const CONSOLE_LINES: usize = 10_000;

impl Default for Config {
    fn default() -> Self {
        Self {
            language: None,
            theme: "system".into(),
            prune: true,
            file_list: false,
            repos_collapsed: false,
            servers_collapsed: false,
            sidebar_hidden: false,
            overview_servers: false,
            pull: "ff-only".into(),
            scan_roots: Vec::new(),
            tabs: Vec::new(),
            active_tab: 0,
            repos: Vec::new(),
            server_roots: Vec::new(),
            servers: Vec::new(),
            groups: Vec::new(),
            plugins: Vec::new(),
            dotnet: None,
            panes: BTreeMap::new(),
            scan_depth: None,
            scan_skip: Vec::new(),
            redact_patterns: Vec::new(),
            refresh_on_focus: None,
            signoff: None,
            network_timeout: None,
            git_jobs: None,
            console_lines: None,
            stop_grace: None,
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

    pub fn max_lines(&self) -> usize {
        self.console_lines
            .unwrap_or(CONSOLE_LINES)
            .clamp(100, 1_000_000)
    }

    pub fn network_seconds(&self) -> Option<u64> {
        self.network_timeout.map(|s| s.clamp(10, 3600))
    }

    pub fn grace(&self) -> Duration {
        self.stop_grace
            .map_or(keel_dotnet::GRACE, |s| Duration::from_secs(s.min(60)))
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
            groups: vec![ServerGroup {
                name: "All".into(),
                servers: vec!["/s/Api/Api.csproj".into()],
            }],
            servers_collapsed: true,
            server_roots: vec!["/s".into()],
            servers: vec![ServerEntry {
                path: "/s/Api/Api.csproj".into(),
                root: "/s".into(),
                label: Some("Shop".into()),
            }],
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
}
