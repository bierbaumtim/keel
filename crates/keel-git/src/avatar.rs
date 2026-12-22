//! The picture of a commit's author, as GitHub or GitLab has it.

use std::collections::HashMap;
use std::io::Read as _;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use reqwest::blocking::Client;
use serde_json::Value;

use crate::forge::services;
use crate::runner::Git;
use crate::{Commit, TextSource};

/// By server and address. `None`: the server has no picture for it.
pub(crate) type Avatars = Arc<Mutex<HashMap<(String, String), Option<Vec<u8>>>>>;

const GITHUB: &str = "query($owner:String!,$name:String!,$oid:GitObjectID!){\
    repository(owner:$owner,name:$name){object(oid:$oid){\
    ... on Commit{author{user{avatarUrl(size:64)}}}}}}";
/// The last commit of a tree is the one it is read at.
const GITLAB: &str = "query($path:ID!,$oid:String!){project(fullPath:$path){\
    repository{tree(ref:$oid){lastCommit{sha author{avatarUrl}}}}}}";

impl Git {
    /// The picture of the author of `commit`, if it is known where the
    /// repository is hosted. Kept for as long as Keel runs, unless it could not
    /// be asked for: the commit may be pushed, or the login made, later.
    pub fn avatar(&self, repo: &Path, commit: &Commit) -> Option<Vec<u8>> {
        let origin = self.hosted_at(repo).ok().flatten();
        let host = origin.as_ref().map_or("", |(host, _)| host);
        let key = (host.to_owned(), commit.email.clone());
        if let Some(known) = self.avatars.lock().ok()?.get(&key) {
            return known.clone();
        }
        let url = match noreply_url(&commit.email) {
            Some(url) => Some(url),
            None => {
                let (host, path) = origin.as_ref()?;
                self.author_picture(host, path, &commit.oid)?
                    .and_then(|found| allowed(host, &found))
            }
        };
        let picture = match url {
            Some(url) => Some(download(&url)?),
            None => None,
        };
        self.avatars.lock().ok()?.insert(key, picture.clone());
        picture
    }

    /// The address the server has for the picture of who wrote `oid`:
    /// `Some(None)` if the author has no account there, `None` without an answer.
    fn author_picture(&self, host: &str, path: &str, oid: &str) -> Option<Option<String>> {
        let oid_field = format!("oid={oid}");
        services(host).iter().find_map(|&source| {
            let (program, query, fields) = match source {
                TextSource::GitHub => {
                    let (owner, name) = path.split_once('/')?;
                    let fields = vec![format!("owner={owner}"), format!("name={name}")];
                    ("gh", GITHUB, fields)
                }
                _ => ("glab", GITLAB, vec![format!("path={path}")]),
            };
            let query = format!("query={query}");
            let mut args = vec!["graphql", "-f", &query];
            for field in fields.iter().chain([&oid_field]) {
                args.extend(["-f", field]);
            }
            let output = self.host_api(program, host, &args).ok()?;
            output.success.then(|| parse(&output.stdout, source, oid))?
        })
    }
}

/// The picture GitHub has for its `noreply` addresses, which name the account.
fn noreply_url(email: &str) -> Option<String> {
    let user = email.strip_suffix("@users.noreply.github.com")?;
    let digits = |id: &str| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
    if let Some((id, _)) = user.split_once('+') {
        return digits(id).then(|| format!("https://avatars.githubusercontent.com/u/{id}?s=64"));
    }
    let name = !user.is_empty() && user.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    name.then(|| format!("https://github.com/{user}.png?size=64"))
}

/// What [`Git::author_picture`] says, from the answer of the server. One that
/// does not know the commit, as before a push, gave no answer.
fn parse(json: &[u8], source: TextSource, oid: &str) -> Option<Option<String>> {
    let json: Value = serde_json::from_slice(json).ok()?;
    let (author, picture) = match source {
        TextSource::GitHub => (
            json.pointer("/data/repository/object/author")?,
            "/user/avatarUrl",
        ),
        _ => {
            let commit = json.pointer("/data/project/repository/tree/lastCommit")?;
            // A merge that changed nothing is passed over.
            if commit.get("sha")?.as_str()? != oid {
                return None;
            }
            (commit.get("author")?, "/avatarUrl")
        }
    };
    let found = author.pointer(picture).and_then(Value::as_str);
    Some(found.map(str::to_owned))
}

/// `found` as a full address, if it is on the server itself. GitLab may name
/// Gravatar, whose address gives away that of the author.
fn allowed(host: &str, found: &str) -> Option<String> {
    if found.starts_with('/') && !found.starts_with("//") {
        return Some(format!("https://{host}{found}"));
    }
    let rest = found.strip_prefix("https://")?;
    let server = rest.split(['/', '\\', '?', '#']).next()?;
    let own = server == host
        || server
            .strip_suffix(host)
            .is_some_and(|sub| sub.ends_with('.'));
    (own || server == "avatars.githubusercontent.com").then(|| found.to_owned())
}

fn download(url: &str) -> Option<Vec<u8>> {
    const LIMIT: u64 = 1_000_000;
    static CLIENT: LazyLock<Option<Client>> = LazyLock::new(|| {
        Client::builder()
            .https_only(true)
            .timeout(Duration::from_secs(10))
            .user_agent("keel")
            .build()
            .ok()
    });
    let response = CLIENT.as_ref()?.get(url).send().ok()?;
    let mut bytes = Vec::new();
    let mut body = response.error_for_status().ok()?.take(LIMIT + 1);
    body.read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= LIMIT).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_github_only_for_its_own_addresses() {
        let url = |email| noreply_url(email);
        assert_eq!(
            url("42+a-b@users.noreply.github.com").as_deref(),
            Some("https://avatars.githubusercontent.com/u/42?s=64")
        );
        assert_eq!(
            url("a-b@users.noreply.github.com").as_deref(),
            Some("https://github.com/a-b.png?size=64")
        );
        assert_eq!(url("a@example.com"), None);
        assert_eq!(url("x+a@users.noreply.github.com"), None);
        assert_eq!(url("../a?b@users.noreply.github.com"), None);
        assert_eq!(url("@users.noreply.github.com"), None);
    }

    #[test]
    fn tells_no_account_from_no_answer() {
        let hub = |json: &str| parse(json.as_bytes(), TextSource::GitHub, "a1");
        let found = Some(Some("https://x/1".to_owned()));
        assert_eq!(
            hub(
                r#"{"data":{"repository":{"object":{"author":{"user":{"avatarUrl":"https://x/1"}}}}}}"#
            ),
            found
        );
        assert_eq!(
            hub(r#"{"data":{"repository":{"object":{"author":{"user":null}}}}}"#),
            Some(None)
        );
        assert_eq!(hub(r#"{"data":{"repository":{"object":null}}}"#), None);
        assert_eq!(hub("no json"), None);

        let lab = |commit: &str| {
            let json = format!(
                r#"{{"data":{{"project":{{"repository":{{"tree":{{"lastCommit":{commit}}}}}}}}}}}"#
            );
            parse(json.as_bytes(), TextSource::GitLab, "a1")
        };
        assert_eq!(
            lab(r#"{"sha":"a1","author":{"avatarUrl":"https://x/1"}}"#),
            found
        );
        assert_eq!(lab(r#"{"sha":"a1","author":null}"#), Some(None));
        // The author of another commit is not the one asked for.
        assert_eq!(
            lab(r#"{"sha":"b2","author":{"avatarUrl":"https://x/1"}}"#),
            None
        );
        assert_eq!(lab("null"), None);
    }

    #[test]
    fn loads_pictures_from_the_server_only() {
        let of = |found| allowed("git.example.com", found);
        for (found, url) in [
            (
                "/uploads/a.png?v=1",
                "https://git.example.com/uploads/a.png?v=1",
            ),
            ("https://git.example.com/a", "https://git.example.com/a"),
            (
                "https://avatars.git.example.com/a",
                "https://avatars.git.example.com/a",
            ),
            (
                "https://avatars.githubusercontent.com/u/1",
                "https://avatars.githubusercontent.com/u/1",
            ),
        ] {
            assert_eq!(of(found).as_deref(), Some(url));
        }
        for found in [
            "https://secure.gravatar.com/avatar/0a",
            "https://evilgit.example.com/a",
            "https://git.example.com@evil.example/a",
            r"https://evil.example\.git.example.com/a",
            "http://git.example.com/a",
            "//evil.example/a",
            "",
        ] {
            assert_eq!(of(found), None, "{found}");
        }
    }
}
