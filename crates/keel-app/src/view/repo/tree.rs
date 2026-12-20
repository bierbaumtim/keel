//! A list of files as the rows of a folder tree, or one below the other.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Folder {
        /// From the root of the repository.
        path: PathBuf,
        open: bool,
    },
    /// Position in the list given to [`rows`].
    File(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub depth: usize,
    pub label: String,
    pub node: Node,
}

#[derive(Default)]
struct Folder<'a> {
    folders: BTreeMap<&'a OsStr, Folder<'a>>,
    files: BTreeSet<(&'a OsStr, usize)>,
}

fn walk(
    folder: &Folder<'_>,
    path: &Path,
    depth: usize,
    closed: &dyn Fn(&Path) -> bool,
    out: &mut Vec<Row>,
) {
    for (name, child) in &folder.folders {
        let path = path.join(name);
        let open = !closed(&path);
        out.push(Row {
            depth,
            label: name.to_string_lossy().into_owned(),
            node: Node::Folder {
                path: path.clone(),
                open,
            },
        });
        if open {
            walk(child, &path, depth + 1, closed, out);
        }
    }
    for &(name, index) in folder.files.iter() {
        out.push(Row {
            depth,
            label: name.to_string_lossy().into_owned(),
            node: Node::File(index),
        });
    }
}

/// Folders before files, each sorted by name; a flat list keeps its order and
/// shows whole paths.
pub fn rows(paths: &[&Path], as_list: bool, closed: &dyn Fn(&Path) -> bool) -> Vec<Row> {
    if as_list {
        return paths
            .iter()
            .enumerate()
            .map(|(index, path)| Row {
                depth: 0,
                label: path.display().to_string(),
                node: Node::File(index),
            })
            .collect();
    }
    let mut root = Folder::default();
    for (index, path) in paths.iter().enumerate() {
        let mut folder = &mut root;
        for part in path.parent().into_iter().flat_map(Path::iter) {
            folder = folder.folders.entry(part).or_default();
        }
        let name = path.file_name().unwrap_or(path.as_os_str());
        folder.files.insert((name, index));
    }
    let mut out = Vec::new();
    walk(&root, Path::new(""), 0, closed, &mut out);
    out
}

/// Which folders are closed, per list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum List {
    Staged,
    Unstaged,
    Revision,
    Merge,
    /// The explorer, whose folders start closed: the set holds the open ones.
    Files,
    /// The sparse checkout dialog; folders start closed here too.
    Sparse,
}

pub type Closed = HashSet<(List, PathBuf)>;

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|row| format!("{}{}", "  ".repeat(row.depth), row.label))
            .collect()
    }

    #[test]
    fn puts_folders_first_and_hides_what_is_closed() {
        let paths: Vec<&Path> = ["z.txt", "src/view/a.rs", "src/b.rs", "docs/x.md"]
            .iter()
            .map(Path::new)
            .collect();
        let open = rows(&paths, false, &|_| false);
        assert_eq!(
            shown(&open),
            [
                "docs", "  x.md", "src", "  view", "    a.rs", "  b.rs", "z.txt"
            ]
        );
        assert_eq!(open[4].node, Node::File(1));
        let closed = rows(&paths, false, &|path| path == Path::new("src"));
        assert_eq!(shown(&closed), ["docs", "  x.md", "src", "z.txt"]);
        let list = rows(&paths, true, &|_| true);
        assert_eq!(shown(&list)[1], "src/view/a.rs");
    }
}
