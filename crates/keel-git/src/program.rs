//! Which `git` to start.

use std::path::Path;

#[cfg(not(windows))]
pub(crate) fn git() -> &'static Path {
    Path::new("git")
}

/// Git for Windows puts a launcher on `PATH` that only starts the real program,
/// and starting a process is slow there. The real one sets up the same
/// environment by itself.
#[cfg(windows)]
pub(crate) fn git() -> &'static Path {
    use std::path::PathBuf;
    use std::sync::LazyLock;

    static GIT: LazyLock<PathBuf> = LazyLock::new(|| {
        std::env::var_os("PATH")
            .and_then(|path| std::env::split_paths(&path).find(|dir| dir.join("git.exe").is_file()))
            .and_then(|dir| behind_launcher(&dir))
            .unwrap_or_else(|| "git".into())
    });
    &GIT
}

/// The program that the launcher in `dir` would start, if it is one.
#[cfg(windows)]
fn behind_launcher(dir: &Path) -> Option<std::path::PathBuf> {
    let launches = dir
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("cmd") || name.eq_ignore_ascii_case("bin"));
    let root = dir.parent().filter(|_| launches)?;
    ["mingw64", "clangarm64", "mingw32"]
        .iter()
        .map(|system| root.join(system).join("bin").join("git.exe"))
        .find(|program| program.is_file())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn skips_the_launcher_of_git_for_windows() {
        let root = std::env::temp_dir().join(format!("keel-launcher-{}", std::process::id()));
        let real = root.join("mingw64").join("bin");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("git.exe"), []).unwrap();

        let program = Some(real.join("git.exe"));
        assert_eq!(behind_launcher(&root.join("cmd")), program);
        assert_eq!(behind_launcher(&root.join("bin")), program);
        assert_eq!(behind_launcher(&real), None);
        assert_eq!(behind_launcher(&root.join("shims")), None);
        std::fs::remove_dir_all(root).unwrap();
    }
}
