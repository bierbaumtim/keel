//! What GitHub and GitLab want the user to look at, through their own CLI and
//! the login it already has. Keel stores no token.

use serde_json::Value;

use crate::TextSource;
use crate::runner::{Git, GitError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostNotification {
    pub source: TextSource,
    pub id: String,
    pub title: String,
    /// `owner/name`.
    pub repo: String,
    /// What it is about, as the service names it: `PullRequest`, `MergeRequest`, ...
    pub kind: String,
    /// Why it is there: `mention`, `review_requested`, ...
    pub reason: String,
    /// ISO time.
    pub time: String,
    pub unread: bool,
    /// A page in the browser; `None` if the service gave none.
    pub url: Option<String>,
    pub repo_url: Option<String>,
}

impl Git {
    /// Unread notifications of GitHub, or pending to-dos of GitLab.
    // shortcut: the newest 50, one host each (github.com, gitlab.com); page and
    // ask `--hostname` for own servers when needed.
    pub fn host_notifications(&self, source: TextSource) -> Result<Vec<HostNotification>, String> {
        let (program, args): (&str, &[&str]) = match source {
            TextSource::GitHub => ("gh", &["api", "notifications?per_page=50"]),
            TextSource::GitLab => ("glab", &["api", "todos?state=pending&per_page=50"]),
            TextSource::Changelog => return Err("not a hosting service".into()),
        };
        match self.host_cli(program, args) {
            Ok(output) if output.success => parse_notifications(&output.stdout, source),
            Ok(output) => Err(format!("{program}: {}", output.stderr.trim())),
            Err(GitError::Start(_)) => Err(format!("{program} is not installed")),
            Err(error) => Err(format!("{program}: {error}")),
        }
    }

    pub fn notification_target_url(
        &self,
        source: TextSource,
        url: &str,
        fallback_url: &Option<String>,
    ) -> String {
        match source {
            TextSource::GitHub => self
                .host_cli("gh", &["api", url])
                .ok()
                .and_then(|res| serde_json::from_slice::<Value>(&res.stdout).ok())
                .map(|json| text(&json, &["html_url"]))
                .or(fallback_url.clone())
                .unwrap_or_default(),
            TextSource::GitLab => url.to_string(),
            TextSource::Changelog => String::new(),
        }
    }
}

fn text(value: &Value, path: &[&str]) -> String {
    let found = path.iter().try_fold(value, |value, key| value.get(key));
    match found {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

pub(crate) fn parse_notifications(
    json: &[u8],
    source: TextSource,
) -> Result<Vec<HostNotification>, String> {
    let list: Value = serde_json::from_slice(json).map_err(|error| error.to_string())?;
    let Some(list) = list.as_array() else {
        return Err("unexpected answer".into());
    };
    Ok(list
        .iter()
        .map(|item| match source {
            TextSource::GitHub => HostNotification {
                source,
                id: text(item, &["id"]),
                title: text(item, &["subject", "title"]),
                repo: text(item, &["repository", "full_name"]),
                kind: text(item, &["subject", "type"]),
                reason: text(item, &["reason"]),
                time: text(item, &["updated_at"]),
                unread: item["unread"].as_bool().unwrap_or(true),
                url: Some(text(item, &["subject", "url"])).filter(|url| !url.is_empty()),
                repo_url: Some(text(item, &["repository", "html_url"]))
                    .filter(|url| !url.is_empty()),
            },
            _ => HostNotification {
                source,
                id: text(item, &["id"]),
                title: text(item, &["body"]),
                repo: text(item, &["project", "path_with_namespace"]),
                kind: text(item, &["target_type"]),
                reason: text(item, &["action_name"]),
                time: text(item, &["updated_at"]),
                unread: text(item, &["state"]) != "done",
                url: Some(text(item, &["target_url"])).filter(|url| !url.is_empty()),
                repo_url: Some(text(item, &["target_url"])).filter(|url| !url.is_empty()),
            },
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_github_notifications() {
        let json = br#"[{"id":"7","unread":true,"reason":"mention","updated_at":"2026-12-20T10:00:00Z",
            "subject":{"title":"Fix it","type":"PullRequest","url":"https://api.github.com/repos/a/b/pulls/3"},
            "repository":{"full_name":"a/b","html_url":"https://github.com/a/b"}}]"#;
        let list = parse_notifications(json, TextSource::GitHub).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(
            (
                list[0].title.as_str(),
                list[0].repo.as_str(),
                list[0].reason.as_str()
            ),
            ("Fix it", "a/b", "mention")
        );
        // The API address of the subject is resolved to a web page on click.
        assert_eq!(
            list[0].url.as_deref(),
            Some("https://api.github.com/repos/a/b/pulls/3")
        );
        assert_eq!(list[0].repo_url.as_deref(), Some("https://github.com/a/b"));
    }

    #[test]
    fn reads_gitlab_todos_and_refuses_other_answers() {
        let json = br#"[{"id":5,"action_name":"review_requested","target_type":"MergeRequest","state":"pending",
            "body":"Add x","target_url":"https://gitlab.com/g/p/-/merge_requests/2","updated_at":"t",
            "project":{"path_with_namespace":"g/p"}}]"#;
        let list = parse_notifications(json, TextSource::GitLab).unwrap();
        assert_eq!((list[0].id.as_str(), list[0].unread), ("5", true));
        assert_eq!(list[0].repo, "g/p");
        assert!(parse_notifications(b"{}", TextSource::GitHub).is_err());
        assert!(parse_notifications(b"nope", TextSource::GitHub).is_err());
    }
}
