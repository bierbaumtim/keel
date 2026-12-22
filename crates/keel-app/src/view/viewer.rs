//! Showing one changed file: text as a diff, pictures side by side, anything
//! else as a hex dump.

use super::repo::MAX_EDIT;
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use gpui_kit::component::text::TextView;
use gpui_kit::{ClickEvent, Image, ImageFormat, MouseButton, SharedString};
use keel_git::{Area, Change, Git, Kind};

use super::{schema, xsd};

/// Larger patches are not rendered.
const MAX_PATCH: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Picture {
    pub image: Arc<Image>,
    pub size: usize,
    pub dimensions: Option<(u32, u32)>,
}

/// What a file can be shown as, besides its text.
#[derive(Debug)]
pub enum Rendered {
    /// The old and the new version; an added or deleted file has only one.
    Markdown([Option<SharedString>; 2]),
    /// An XSD as one tree, with what differs between two versions marked.
    Schema(Arc<xsd::Schema>),
}

#[derive(Debug)]
pub enum Content {
    /// A patch, and if the file can be rendered both versions of it.
    Text(Arc<Vec<u8>>, Option<Rendered>),
    /// SVG also carries its patch, to be switched to text.
    Pictures {
        old: Option<Picture>,
        new: Option<Picture>,
        patch: Option<Arc<Vec<u8>>>,
    },
    Binary {
        old: Option<Arc<Vec<u8>>>,
        new: Option<Arc<Vec<u8>>>,
    },
    Message(String),
    /// A file as it is, with nothing to compare it to, and rendered if it can
    /// be.
    Source(SharedString, Option<Rendered>),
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

/// Whether a link out of a document may be handed to the system. The text is
/// someone else's: no local files, and no starting of other programs.
fn may_open(url: &str) -> bool {
    ["https://", "http://", "mailto:"]
        .iter()
        .any(|scheme| url.starts_with(scheme))
}

/// Rendered Markdown that scrolls on its own. Images from the network are not
/// loaded: the app has no web client.
pub fn markdown(id: SharedString, text: SharedString) -> TextView {
    document(TextView::markdown(id, text))
}

/// How every rendered document behaves.
pub fn document(view: TextView) -> TextView {
    view.selectable(true)
        .scrollable(true)
        .on_link_click(|url, event, _, cx| {
            // A right click is not a wish to leave.
            let right =
                matches!(event, ClickEvent::Mouse(click) if click.up.button == MouseButton::Right);
            if !right && may_open(url) {
                cx.open_url(url);
            }
        })
}

/// Git's own rule of thumb: a NUL byte near the start.
pub fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8000).any(|&byte| byte == 0)
}

fn is_xsd(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("xsd"))
}

/// The one version of a file, rendered.
fn render(path: &Path, text: &str) -> Option<Rendered> {
    if is_xsd(path) {
        xsd::parse(text).map(|schema| Rendered::Schema(Arc::new(schema)))
    } else {
        let text = schema::markdown(path, text)?;
        Some(Rendered::Markdown([None, Some(text.into())]))
    }
}

/// Both versions of a changed file, rendered; only if every one there is can be.
fn compare(path: &Path, sides: [Option<&[u8]>; 2]) -> Option<Rendered> {
    if sides.iter().all(Option::is_none) {
        return None;
    }
    let [old, new] = sides.map(|side| match side {
        None => Some(None),
        Some(bytes) if bytes.len() <= MAX_PATCH => Some(Some(String::from_utf8_lossy(bytes))),
        Some(_) => None,
    });
    let (old, new) = (old?, new?);
    if is_xsd(path) {
        let parse = |side: Option<std::borrow::Cow<str>>| match side {
            Some(text) => xsd::parse(&text),
            None => Some(Vec::new()),
        };
        let merged = xsd::merge(parse(old)?, parse(new)?);
        return Some(Rendered::Schema(Arc::new(merged)));
    }
    let markdown = |side: Option<std::borrow::Cow<str>>| match side {
        Some(text) => schema::markdown(path, &text).map(|text| Some(text.into())),
        None => Some(None),
    };
    Some(Rendered::Markdown([markdown(old)?, markdown(new)?]))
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

impl Versions {
    /// A file too large to edit is cut to just over that limit, which still
    /// tells so. A conflict is read from the whole file.
    fn kept(mut base: Vec<u8>, mut disk: Vec<u8>, conflicted: bool) -> Self {
        if !conflicted && disk.len() > MAX_EDIT {
            base = Vec::new();
            disk.truncate(MAX_EDIT + 1);
            disk.shrink_to_fit();
        }
        Self { base, disk }
    }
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

/// Reads a file of the working tree to be looked at. Not on the UI thread.
pub fn load_file(git: &Git, repo: &Path, path: &Path) -> Content {
    shown(path, git.working_file(repo, path))
}

/// A file as it is at `rev`, for a repository without a working tree. May fetch
/// it from the remote, so not on the UI thread.
pub fn load_blob(git: &Git, repo: &Path, rev: &str, path: &Path) -> Content {
    shown(path, git.blob(repo, rev, path))
}

fn shown(path: &Path, read: Result<Option<Vec<u8>>, String>) -> Content {
    match read {
        Err(error) => Content::Message(error),
        Ok(None) => Content::Message(rust_i18n::t!("file_missing").into()),
        Ok(Some(bytes)) => match image_format(path) {
            Some(format) => Content::Pictures {
                old: None,
                new: Some(picture(format, bytes)),
                patch: None,
            },
            None if is_binary(&bytes) => Content::Binary {
                old: None,
                new: Some(Arc::new(bytes)),
            },
            None if bytes.len() > MAX_PATCH => {
                Content::Message(rust_i18n::t!("diff_too_large").into())
            }
            None => {
                let text = String::from_utf8_lossy(&bytes);
                let rendered = render(path, &text);
                Content::Source(text.into_owned().into(), rendered)
            }
        },
    }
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
            ImageFormat::Svg => Some(Arc::new(patch()?)),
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
    let rendered = compare(path, [old.as_deref(), new.as_deref()]);
    let versions = match (source, new) {
        (Source::Work(Area::Unstaged), Some(disk)) => {
            Some(Versions::kept(old.unwrap_or_default(), disk, conflicted))
        }
        _ => None,
    };
    Ok((Content::Text(Arc::new(patch), rendered), versions))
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

/// Which file a row of the hex comparison shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Same,
    Old,
    New,
}

fn row_of(bytes: &[u8], row: usize) -> &[u8] {
    let start = (row * 16).min(bytes.len());
    &bytes[start..(start + 16).min(bytes.len())]
}

/// The rows of both files compared, a changed one as old then new.
// shortcut: compares by position, so an insertion shows everything after it as
// changed; align the bytes if that gets in the way.
pub fn hex_diff_rows(old: &[u8], new: &[u8]) -> Vec<(usize, Side)> {
    let mut rows = Vec::new();
    for row in 0..old.len().max(new.len()).div_ceil(16) {
        let (before, after) = (row_of(old, row), row_of(new, row));
        if before == after {
            rows.push((row, Side::Same));
            continue;
        }
        if !before.is_empty() {
            rows.push((row, Side::Old));
        }
        if !after.is_empty() {
            rows.push((row, Side::New));
        }
    }
    rows
}

/// The rows comparing two versions. A single file needs none: its rows are
/// just counted.
pub fn hex_rows(old: Option<&Vec<u8>>, new: Option<&Vec<u8>>) -> Vec<(usize, Side)> {
    match (old, new) {
        (Some(old), Some(new)) => hex_diff_rows(old, new),
        _ => Vec::new(),
    }
}

/// Where in the text of [`hex_row`] the bytes stand that differ from `other`:
/// each in the hex column and in the ASCII column.
pub fn hex_marks(bytes: &[u8], other: &[u8], row: usize) -> Vec<std::ops::Range<usize>> {
    let (mine, theirs) = (row_of(bytes, row), row_of(other, row));
    let differs = |i: &usize| mine.get(*i) != theirs.get(*i);
    let hex = (0..mine.len()).filter(differs).map(|i| {
        let at = 10 + i * 3 + usize::from(i >= 8);
        at..at + 2
    });
    let ascii = (0..mine.len()).filter(differs).map(|i| 60 + i..61 + i);
    hex.chain(ascii).collect()
}

/// One row of a hex dump: offset, bytes, ASCII.
pub fn hex_row(bytes: &[u8], row: usize) -> String {
    let start = row * 16;
    let chunk = row_of(bytes, row);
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
mod process_counts {
    use keel_git::{Area, Git};

    use super::super::tests::{git, isolation};
    use super::{Source, load};

    /// Each process costs tens of milliseconds on Windows.
    #[test]
    fn opening_a_changed_file_starts_few_processes() {
        let repo = std::env::temp_dir().join(format!("keel open {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("file"), "one\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "one"]);
        std::fs::write(repo.join("file"), "two\n").unwrap();
        git(&repo, &["add", "."]);
        std::fs::write(repo.join("file"), "three\n").unwrap();

        let runner = Git::new(isolation(), None);
        let changes = runner.changes(&repo).unwrap();
        let started = |area| {
            let before = runner.processes_started();
            load(&runner, &repo, &changes[0], &Source::Work(area));
            runner.processes_started() - before
        };

        // Per version: size, filter config, content. Then filter config and diff.
        assert_eq!(started(Area::Unstaged), 5);
        assert_eq!(started(Area::Staged), 8);

        std::fs::remove_dir_all(&repo).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_only_what_cannot_be_edited_or_is_not_in_conflict() {
        let large = || vec![b'a'; MAX_EDIT + 10];
        let cut = Versions::kept(large(), large(), false);
        assert_eq!((cut.base.len(), cut.disk.len()), (0, MAX_EDIT + 1));
        let whole = Versions::kept(large(), large(), true);
        assert_eq!(whole.disk.len(), MAX_EDIT + 10);
        assert_eq!(
            Versions::kept(large(), vec![1], false).base.len(),
            MAX_EDIT + 10
        );
    }

    #[test]
    fn opens_only_web_and_mail_links() {
        assert!(may_open("https://example.com/a"));
        assert!(may_open("mailto:a@example.com"));
        for url in [
            "file:///etc/passwd",
            "docs/a.md",
            "x-apple.systempreferences:",
            "javascript:1",
        ] {
            assert!(!may_open(url), "{url}");
        }
    }

    #[test]
    fn compares_two_files_row_by_row() {
        let old: Vec<u8> = (0..40).collect();
        let mut new = old.clone();
        new[17] = b'x';
        new.truncate(33);
        use Side::*;
        assert_eq!(
            hex_diff_rows(&old, &new),
            [(0, Same), (1, Old), (1, New), (2, Old), (2, New)]
        );
        let row = hex_row(&new, 1);
        let marks = hex_marks(&new, &old, 1);
        assert_eq!(&row[marks[0].clone()], "78");
        assert_eq!(&row[marks[1].clone()], "x");
        // Bytes only one file has are marked there.
        assert_eq!(hex_marks(&old, &new, 2).len(), 2 * 7);
        assert_eq!(hex_diff_rows(b"", b"a"), [(0, New)]);
    }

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
