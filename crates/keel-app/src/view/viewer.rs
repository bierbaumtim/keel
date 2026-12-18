//! Showing one changed file: text as a diff, pictures side by side, anything
//! else as a hex dump.

use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use gpui_kit::{Image, ImageFormat};
use keel_git::{Area, Change, Git, Kind};

/// Larger patches are not rendered.
const MAX_PATCH: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Picture {
    pub image: Arc<Image>,
    pub size: usize,
    pub dimensions: Option<(u32, u32)>,
}

#[derive(Debug)]
pub enum Content {
    Text(Vec<u8>),
    /// SVG also carries its patch, to be switched to text.
    Pictures {
        old: Option<Picture>,
        new: Option<Picture>,
        patch: Option<Vec<u8>>,
    },
    Binary {
        old: Option<Arc<Vec<u8>>>,
        new: Option<Arc<Vec<u8>>>,
    },
    Message(String),
}

fn image_format(path: &Path) -> Option<ImageFormat> {
    Some(
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "png" => ImageFormat::Png,
            "jpg" | "jpeg" => ImageFormat::Jpeg,
            "gif" => ImageFormat::Gif,
            "webp" => ImageFormat::Webp,
            "bmp" => ImageFormat::Bmp,
            "svg" => ImageFormat::Svg,
            _ => return None,
        },
    )
}

/// Git's own rule of thumb: a NUL byte near the start.
pub fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8000).any(|&byte| byte == 0)
}

fn picture(format: ImageFormat, bytes: Vec<u8>) -> Picture {
    let dimensions = image::ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .ok()
        .and_then(|reader| reader.into_dimensions().ok());
    Picture {
        size: bytes.len(),
        dimensions,
        image: Arc::new(Image::from_bytes(format, bytes)),
    }
}

/// Where the two sides of a changed file come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Work(Area),
    /// From `base` (nothing for the first commit) to `rev`.
    Revision {
        base: Option<String>,
        rev: String,
    },
}

/// The staged version and the file, for editing without reading them again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Versions {
    pub base: Vec<u8>,
    pub disk: Vec<u8>,
}

/// Reads what is needed to show `change`. Runs git, so not on the UI thread.
pub fn load(
    git: &Git,
    repo: &Path,
    change: &Change,
    source: &Source,
) -> (Content, Option<Versions>) {
    read(git, repo, change, source).unwrap_or_else(|error| (Content::Message(error), None))
}

fn read(
    git: &Git,
    repo: &Path,
    change: &Change,
    source: &Source,
) -> Result<(Content, Option<Versions>), String> {
    let path = &change.path;
    let before = change.original.as_deref().unwrap_or(path);
    let (old, new) = if change.submodule {
        (None, None)
    } else {
        match source {
            Source::Revision { base, rev } => (
                match base {
                    Some(base) => git.blob(repo, base, before)?,
                    None => None,
                },
                git.blob(repo, rev, path)?,
            ),
            Source::Work(Area::Staged) => {
                (git.blob(repo, "HEAD", before)?, git.blob(repo, "", path)?)
            }
            Source::Work(Area::Unstaged) => (
                match change.unstaged {
                    Some(Kind::Untracked) => None,
                    // What HEAD has: the current side of the conflict.
                    Some(Kind::Conflicted) => git.blob(repo, "HEAD", path)?,
                    _ => git.blob(repo, "", path)?,
                },
                git.working_file(repo, path)?,
            ),
        }
    };
    let conflicted =
        change.unstaged == Some(Kind::Conflicted) && *source == Source::Work(Area::Unstaged);
    let patch = || -> Result<Vec<u8>, String> {
        // There is nothing to compare a conflicted file with yet; show it whole.
        if conflicted {
            return Ok(Vec::new());
        }
        match source {
            Source::Work(area) => git.diff(repo, change, *area),
            Source::Revision { base, rev } => git.revision_diff(repo, base.as_deref(), rev, change),
        }
    };
    if let Some(format) = image_format(path) {
        let patch = match format {
            ImageFormat::Svg => Some(patch()?),
            _ => None,
        };
        let pictures = Content::Pictures {
            old: old.map(|bytes| picture(format, bytes)),
            new: new.map(|bytes| picture(format, bytes)),
            patch,
        };
        return Ok((pictures, None));
    }
    if old.iter().chain(&new).any(|bytes| is_binary(bytes)) {
        let binary = Content::Binary {
            old: old.map(Arc::new),
            new: new.map(Arc::new),
        };
        return Ok((binary, None));
    }
    let patch = if conflicted {
        whole_file(path, new.as_deref().unwrap_or_default())
    } else {
        patch()?
    };
    if patch.len() > MAX_PATCH {
        return Ok((
            Content::Message(rust_i18n::t!("diff_too_large").into()),
            None,
        ));
    }
    let versions = match (source, new) {
        (Source::Work(Area::Unstaged), Some(disk)) => Some(Versions {
            base: old.unwrap_or_default(),
            disk,
        }),
        _ => None,
    };
    Ok((Content::Text(patch), versions))
}

/// A file as a patch of unchanged lines.
fn whole_file(path: &Path, content: &[u8]) -> Vec<u8> {
    let name = path.to_string_lossy();
    let text = String::from_utf8_lossy(content);
    let count = text.lines().count();
    let mut patch = format!("--- a/{name}\n+++ b/{name}\n@@ -1,{count} +1,{count} @@\n");
    for line in text.lines() {
        patch.push(' ');
        patch.push_str(line);
        patch.push('\n');
    }
    patch.into_bytes()
}

/// One row of a hex dump: offset, bytes, ASCII.
pub fn hex_row(bytes: &[u8], row: usize) -> String {
    let start = row * 16;
    let chunk = &bytes[start.min(bytes.len())..(start + 16).min(bytes.len())];
    let mut hex = String::with_capacity(49);
    for i in 0..16 {
        if i == 8 {
            hex.push(' ');
        }
        match chunk.get(i) {
            Some(byte) => hex.push_str(&format!("{byte:02x} ")),
            None => hex.push_str("   "),
        }
    }
    let ascii: String = chunk
        .iter()
        .map(|&b| {
            if (0x20..0x7f).contains(&b) {
                b as char
            } else {
                '.'
            }
        })
        .collect();
    format!("{start:08x}  {hex} {ascii}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dumps_hex_and_detects_binary() {
        let row = hex_row(b"AB\0", 0);
        assert!(row.starts_with("00000000  41 42 00 "), "{row}");
        assert!(row.ends_with(" AB."), "{row}");
        assert_eq!(
            hex_row(&[0; 40], 2).split_whitespace().next(),
            Some("00000020")
        );
        assert!(is_binary(b"a\0b") && !is_binary("ä\r\n".as_bytes()));
    }
}
