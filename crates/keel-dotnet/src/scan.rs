use std::fs;
use std::path::{Path, PathBuf};

pub const MAX_DEPTH: usize = 5;

/// Directories that hold dependencies or build output.
const SKIPPED: [&str; 7] = [
    "node_modules",
    "target",
    "vendor",
    "Pods",
    "DerivedData",
    "bin",
    "obj",
];

/// Every `.csproj` in `root` and below, sorted. Only names are read; symlinks
/// are not followed, which also rules out loops.
pub fn projects(root: &Path, max_depth: usize) -> Vec<PathBuf> {
    let mut found = Vec::new();
    visit(root, max_depth, &mut found);
    found.sort();
    found
}

fn visit(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let (path, name) = (entry.path(), entry.file_name());
        // `file_type` does not follow symlinks.
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_file() && path.extension().is_some_and(|ext| ext == "csproj") {
            found.push(path);
        } else if kind.is_dir() && depth > 0 {
            let skipped = name
                .to_str()
                .is_some_and(|name| name.starts_with('.') || SKIPPED.contains(&name));
            if !skipped {
                visit(&path, depth - 1, found);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_projects_but_not_build_output() {
        let root = std::env::temp_dir().join(format!("keel projects {}", std::process::id()));
        for file in [
            "a/a.csproj",
            "a/bin/copy.csproj",
            "a/obj/copy.csproj",
            ".git/x.csproj",
            "b/deep/b.csproj",
            "b/other.cs",
        ] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        assert_eq!(
            projects(&root, MAX_DEPTH),
            [root.join("a/a.csproj"), root.join("b/deep/b.csproj")]
        );
        assert_eq!(projects(&root, 1), [root.join("a/a.csproj")]);
        fs::remove_dir_all(root).unwrap();
    }
}
