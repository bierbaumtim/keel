use std::fs;
use std::path::{Path, PathBuf};

pub const MAX_DEPTH: usize = 5;

/// Directories that hold dependencies or build output, not projects of the user.
const SKIPPED: [&str; 5] = ["node_modules", "target", "vendor", "Pods", "DerivedData"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub path: PathBuf,
    /// For a linked worktree: the repository it belongs to.
    pub main: Option<PathBuf>,
}

/// The canonical form of a path, without the `\\?\` prefix Windows adds.
pub fn normalize(path: &Path) -> PathBuf {
    let Ok(full) = fs::canonicalize(path) else {
        return path.to_owned();
    };
    match full.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => full,
    }
}

/// All repositories in `root` and below, sorted. Submodules and bare
/// repositories are left out; symlinks are not followed, which also rules out loops.
/// `skip` names directories left out besides the built-in ones.
pub fn scan(root: &Path, max_depth: usize, skip: &[String]) -> Vec<Found> {
    let mut found = Vec::new();
    visit(&normalize(root), max_depth, skip, &mut found);
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

fn visit(dir: &Path, depth: usize, skip: &[String], found: &mut Vec<Found>) {
    found.extend(classify(dir));
    if depth == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let skipped = name.to_str().is_some_and(|name| {
            name.starts_with('.') || SKIPPED.contains(&name) || skip.iter().any(|s| s == name)
        });
        // `file_type` does not follow symlinks.
        if !skipped && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            visit(&entry.path(), depth - 1, skip, found);
        }
    }
}

fn classify(dir: &Path) -> Option<Found> {
    let dot_git = dir.join(".git");
    let repo = |main| {
        Some(Found {
            path: dir.to_owned(),
            main,
        })
    };
    let kind = fs::symlink_metadata(&dot_git).ok()?;
    if kind.is_dir() {
        return dot_git.join("HEAD").is_file().then(|| repo(None))?;
    }
    let link = fs::read_to_string(&dot_git).ok()?;
    let git_dir = dir.join(link.strip_prefix("gitdir:")?.trim());
    match fs::read_to_string(git_dir.join("commondir")) {
        // A linked worktree; its main repository holds the common `.git`.
        Ok(common) => {
            let common = normalize(&git_dir.join(common.trim()));
            let main = (common.file_name() == Some(".git".as_ref()))
                .then(|| common.parent().map(Path::to_owned))
                .flatten();
            repo(main)
        }
        Err(_) if git_dir.components().any(|c| c.as_os_str() == "modules") => None,
        Err(_) => repo(None),
    }
}
