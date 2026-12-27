//! The three versions of a conflicted file, merged again from the index.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::conflict::{Part, is_marker, parse_conflicts};
use crate::runner::Git;

type Result<T> = std::result::Result<T, String>;

pub struct ThreeWay {
    /// The merged file, each conflict with its current, base and incoming.
    pub parts: Vec<Part>,
    /// What a merge writes with and without the base.
    written: [Vec<u8>; 2],
}

impl ThreeWay {
    /// Whether the file is still as a merge left it, the labels aside.
    pub fn untouched(&self, disk: &[u8]) -> bool {
        let disk = unlabelled(disk);
        self.written.iter().any(|text| unlabelled(text) == disk)
    }
}

/// Without the names behind the markers and without carriage returns.
fn unlabelled(text: &[u8]) -> Vec<u8> {
    text.split_inclusive(|&byte| byte == b'\n')
        .flat_map(
            |line| match b"<|>".iter().find(|&&sign| is_marker(line, sign)) {
                Some(&sign) => vec![sign, b'\n'],
                None => line.iter().copied().filter(|&byte| byte != b'\r').collect(),
            },
        )
        .collect()
}

impl Git {
    pub fn three_way(&self, repo: &Path, path: &Path) -> Result<ThreeWay> {
        let base = self.blob(repo, ":1", path)?.unwrap_or_default();
        let side = |stage| {
            self.blob(repo, stage, path)?
                .ok_or_else(|| "one side deleted the file".to_owned())
        };
        let (current, incoming) = (side(":2")?, side(":3")?);
        // Inside the git directory: as private as the repository itself.
        let git_dir = self.git_dir(repo)?;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let files: [PathBuf; 3] = ["current", "base", "incoming"]
            .map(|name| git_dir.join(format!("keel-merge-{}-{number}-{name}", std::process::id())));
        let merge = |style: &[&str]| -> Result<Vec<u8>> {
            let mut args: Vec<OsString> = vec!["merge-file".into(), "-p".into()];
            args.extend(style.iter().map(OsString::from));
            args.extend(files.iter().map(OsString::from));
            let output = self
                .local_with(repo, &args, None, &[], self.network_timeout())
                .map_err(|error| error.to_string())?;
            // The exit code counts the conflicts; only a failure says something.
            if output.success || output.stderr.is_empty() {
                Ok(output.stdout)
            } else {
                Err(output.stderr)
            }
        };
        let run = || -> Result<ThreeWay> {
            for (file, content) in files.iter().zip([&current, &base, &incoming]) {
                std::fs::write(file, content).map_err(|error| error.to_string())?;
            }
            let diff3 = merge(&["--diff3"])?;
            let plain = merge(&["--no-diff3"])?;
            let parts = parse_conflicts(&diff3).ok_or("no conflicts that can be told apart")?;
            Ok(ThreeWay {
                parts,
                written: [plain, diff3],
            })
        };
        let result = run();
        for file in &files {
            let _ = std::fs::remove_file(file);
        }
        result
    }
}
