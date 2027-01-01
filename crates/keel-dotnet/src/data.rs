//! What the user set up: the folders, groups and settings that are saved.

use super::*;

/// What is stored. The names are those of Keel's old settings, which it hands over once.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Data {
    #[serde(alias = "server_roots")]
    pub(super) roots: Vec<PathBuf>,
    pub(super) servers: Vec<Entry>,
    pub(super) groups: Vec<Grouping>,
    pub(super) dotnet: Option<String>,
    pub(super) scan_depth: Option<usize>,
    pub(super) scan_skip: Vec<String>,
    pub(super) console_lines: Option<usize>,
    pub(super) stop_grace: Option<u64>,
    /// Sections of the sidebar that are folded.
    pub(super) folded_sections: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Entry {
    /// The `.csproj` file.
    pub(super) path: PathBuf,
    pub(super) root: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) label: Option<String>,
}

impl Entry {
    pub(super) fn name(&self) -> String {
        self.label.clone().unwrap_or_else(|| {
            let stem = self.path.file_stem().unwrap_or_default();
            stem.to_string_lossy().into_owned()
        })
    }

    /// Tells projects of the same name apart.
    pub(super) fn long_name(&self) -> String {
        let folder = self.path.parent().and_then(Path::file_name);
        match folder {
            Some(folder) => format!("{} ({})", self.name(), folder.to_string_lossy()),
            None => self.name(),
        }
    }
}

/// Servers shown and started together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Grouping {
    pub(super) name: String,
    pub(super) servers: Vec<PathBuf>,
}

impl Data {
    pub(super) fn max_lines(&self) -> usize {
        self.console_lines
            .unwrap_or(CONSOLE_LINES)
            .clamp(100, 1_000_000)
    }

    pub(super) fn grace(&self) -> Duration {
        self.stop_grace
            .map_or(keel_dotnet::GRACE, |s| Duration::from_secs(s.min(60)))
    }

    pub(super) fn depth(&self) -> usize {
        self.scan_depth
            .unwrap_or(keel_dotnet::MAX_DEPTH)
            .clamp(1, 32)
    }
}
