//! What was written about a release: on GitHub or GitLab through their own
//! CLI, else in the changelog; and the commits it brought.

use std::collections::BTreeMap;
use std::path::Path;

use crate::runner::{Git, GitError};
use crate::{Commit, Search};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextSource {
    GitHub,
    GitLab,
    Changelog,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseText {
    pub source: TextSource,
    pub text: String,
}

const CHANGELOGS: [&str; 4] = ["CHANGELOG.md", "CHANGELOG", "CHANGES.md", "HISTORY.md"];

impl Git {
    /// Server and project of `origin`, or of the first remote; `None` if the
    /// address names no server.
    pub(crate) fn hosted_at(&self, repo: &Path) -> Result<Option<(String, String)>, String> {
        let remotes = self.remotes(repo).map_err(|error| error.to_string())?;
        Ok(remotes
            .iter()
            .find(|remote| remote.name == "origin")
            .or_else(|| remotes.first())
            .and_then(|remote| host_and_path(&remote.url)))
    }

    /// The release notes by tag, as the hosting service of `origin` (or of the
    /// first remote) has them. Empty if the address names no server.
    // shortcut: the newest 100 releases; page through if older ones matter.
    pub fn hosted_releases(&self, repo: &Path) -> Result<BTreeMap<String, ReleaseText>, String> {
        let Some((host, path)) = self.hosted_at(repo)? else {
            return Ok(BTreeMap::new());
        };
        let mut failed = Vec::new();
        for &source in services(&host) {
            let (program, url) = match source {
                TextSource::GitHub => ("gh", format!("repos/{path}/releases?per_page=100")),
                _ => (
                    "glab",
                    format!(
                        "projects/{}/releases?per_page=100",
                        path.replace('/', "%2F")
                    ),
                ),
            };
            match self.host_api(program, &host, &[&url]) {
                Ok(output) if output.success => return parse_releases(&output.stdout, source),
                Ok(output) => failed.push(format!("{program}: {}", output.stderr.trim())),
                Err(GitError::Start(_)) => failed.push(format!("{program} is not installed")),
                Err(error) => failed.push(format!("{program}: {error}")),
            }
        }
        Err(failed.join("\n"))
    }

    /// The section about `tag` in the changelog as it was at that tag.
    pub fn changelog_entry(&self, repo: &Path, tag: &str) -> Option<ReleaseText> {
        CHANGELOGS.iter().find_map(|name| {
            let object = format!("refs/tags/{tag}:{name}");
            let output = self.local(repo, &["cat-file", "blob", &object]).ok()?;
            let text = output
                .success
                .then(|| String::from_utf8_lossy(&output.stdout).into_owned())?;
            Some(ReleaseText {
                source: TextSource::Changelog,
                text: section(&text, tag)?,
            })
        })
    }

    /// The commits `tag` has that the tag before it does not.
    pub fn release_commits(
        &self,
        repo: &Path,
        tag: &str,
        limit: usize,
    ) -> Result<Vec<Commit>, String> {
        let this = format!("refs/tags/{tag}");
        let before = format!("{this}^");
        let previous = self
            .local(repo, &["describe", "--tags", "--abbrev=0", &before])
            .map_err(|error| error.to_string())?;
        // Without an earlier tag, everything up to here is new.
        let range = match previous.success {
            true => format!(
                "refs/tags/{}..{this}",
                String::from_utf8_lossy(&previous.stdout).trim()
            ),
            false => this,
        };
        self.log(repo, &[range], &Search::None, limit)
            .map_err(|error| error.to_string())
    }
}

/// Which services `host` may run.
pub(crate) fn services(host: &str) -> &'static [TextSource] {
    // An own server tells nothing by its name: ask either way.
    if host.contains("github") {
        &[TextSource::GitHub]
    } else if host.contains("gitlab") {
        &[TextSource::GitLab]
    } else {
        &[TextSource::GitLab, TextSource::GitHub]
    }
}

/// Server and project of a remote address; `None` for a folder on this machine.
fn host_and_path(url: &str) -> Option<(String, String)> {
    let (host, path) = match url.split_once("://") {
        Some(("file", _)) => return None,
        Some((scheme, rest)) => {
            let (authority, path) = rest.split_once('/')?;
            let host = authority.rsplit('@').next()?;
            // The port of SSH is not the one of the web interface.
            let host = match scheme.starts_with("http") {
                true => host,
                false => host.split(':').next()?,
            };
            (host, path)
        }
        None => {
            let (authority, path) = url.split_once(':')?;
            // `C:\repo` and `./a:b` are paths.
            if authority.len() < 2 || authority.contains(['/', '\\']) {
                return None;
            }
            (authority.rsplit('@').next()?, path)
        }
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let plain = |c: char| c.is_ascii_alphanumeric() || "-._/:".contains(c);
    (!host.is_empty()
        && !host.starts_with('-')
        && path.contains('/')
        && host.chars().all(plain)
        && path.chars().all(plain))
    .then(|| (host.to_owned(), path.to_owned()))
}

fn parse_releases(
    json: &[u8],
    source: TextSource,
) -> Result<BTreeMap<String, ReleaseText>, String> {
    let releases: Vec<serde_json::Value> =
        serde_json::from_slice(json).map_err(|error| error.to_string())?;
    let body = match source {
        TextSource::GitLab => "description",
        _ => "body",
    };
    Ok(releases
        .iter()
        .filter_map(|release| {
            let tag = release.get("tag_name")?.as_str()?;
            let text = release.get(body)?.as_str()?.replace('\r', "");
            let text = text.trim().to_owned();
            (!text.is_empty()).then(|| (tag.to_owned(), ReleaseText { source, text }))
        })
        .collect())
}

/// The text below the heading that names the version of `tag`, up to the next
/// heading of the same or a higher level.
fn section(changelog: &str, tag: &str) -> Option<String> {
    let version = tag.strip_prefix('v').unwrap_or(tag);
    let level = |line: &str| line.chars().take_while(|&c| c == '#').count();
    let names = |line: &str| {
        line.split(|c: char| c.is_whitespace() || "[]()".contains(c))
            .any(|word| word.strip_prefix('v').unwrap_or(word) == version)
    };
    let mut lines = changelog.lines();
    let depth = level(lines.find(|line| level(line) > 0 && names(line))?);
    let text = lines
        .take_while(|line| !(1..=depth).contains(&level(line)))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_server_and_project_from_an_address() {
        let of = |url| host_and_path(url).map(|(host, path)| format!("{host} {path}"));
        let expected = Some("github.com o/r".to_owned());
        assert_eq!(of("https://github.com/o/r.git"), expected);
        assert_eq!(of("git@github.com:o/r.git"), expected);
        assert_eq!(of("ssh://git@github.com:22/o/r"), expected);
        assert_eq!(
            of("https://git.example.com:8443/group/sub/r/").as_deref(),
            Some("git.example.com:8443 group/sub/r")
        );
        for local in ["/srv/r.git", "../origin", "file:///srv/a/r", r"C:\repos\r"] {
            assert_eq!(of(local), None, "{local}");
        }
    }

    #[test]
    fn finds_the_part_of_a_changelog_about_a_version() {
        let log = "# Changes\n\n## [1.10.0] - 2026\n- ten\n## v1.1.0\n### Added\n- one\n## 1.0.0\nfirst\n";
        assert_eq!(section(log, "v1.1.0").as_deref(), Some("### Added\n- one"));
        assert_eq!(section(log, "1.10.0").as_deref(), Some("- ten"));
        assert_eq!(section(log, "v2.0.0"), None);
    }

    #[test]
    fn takes_the_notes_of_both_services() {
        let hub = br#"[{"tag_name":"v1","body":"notes\r\n"},{"tag_name":"v2","body":null}]"#;
        let releases = parse_releases(hub, TextSource::GitHub).unwrap();
        assert_eq!(releases.len(), 1);
        assert_eq!(releases["v1"].text, "notes");
        let lab = br#"[{"tag_name":"v1","description":"lab"}]"#;
        assert_eq!(
            parse_releases(lab, TextSource::GitLab).unwrap()["v1"].text,
            "lab"
        );
        assert!(parse_releases(b"{}", TextSource::GitHub).is_err());
    }
}
