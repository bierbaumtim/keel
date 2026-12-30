//! Reads the source of `gpui-component` and writes the list of components a
//! plugin can use. Run it after updating `gpui-kit`:
//!
//!     cargo run -p keel-ui-codegen
//!
//! It writes three files and fails if a property of a stable component is gone
//! (`--accept-breaking` writes anyway; then raise the protocol's major version
//! or map the old property by hand):
//!
//! - `keel-plugin-protocol/src/components.rs`, the list itself,
//! - `keel-ui-codegen/protocol.txt`, every property, to compare the next run to,
//! - `keel-ui-codegen/report.txt`, what was left out and why.

mod scan;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let accept = std::env::args().any(|arg| arg == "--accept-breaking");
    match run(accept) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run(accept: bool) -> Result<(), String> {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let (source, version) = library(here)?;
    let found = scan::scan(&source)?;

    let properties = here.join("protocol.txt");
    let before = fs::read_to_string(&properties).unwrap_or_default();
    let after = scan::properties(&found.components);
    let gone = scan::broken(&before, &after);
    if !gone.is_empty() && !accept {
        return Err(format!(
            "Stable properties are gone or changed; nothing was written:\n{}",
            gone.join("\n")
        ));
    }

    let list = here.join("../keel-plugin-protocol/src/components.rs");
    write(&list, &scan::list(&found.components, &version))?;
    write(&properties, &after)?;
    write(&here.join("report.txt"), &scan::report(&found, &version))?;
    #[allow(clippy::print_stdout, reason = "the output of a command line tool")]
    {
        println!(
            "{} components, {} left out; see report.txt",
            found.components.len(),
            found.skipped.len()
        );
    }
    Ok(())
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    fs::write(path, text).map_err(|error| format!("{}: {error}", path.display()))
}

/// The source folder and version of the `gpui-component` in use.
fn library(here: &Path) -> Result<(PathBuf, String), String> {
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version", "1"])
        .current_dir(here)
        .output()
        .map_err(|error| error.to_string())?;
    let metadata: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|error| error.to_string())?;
    let package = metadata
        .get("packages")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .find(|package| package["name"] == "gpui-component")
        .ok_or("gpui-component is not a dependency")?;
    let manifest = package["manifest_path"]
        .as_str()
        .ok_or("no manifest path")?;
    let version = package["version"].as_str().unwrap_or_default().to_owned();
    Ok((Path::new(manifest).with_file_name("src"), version))
}
