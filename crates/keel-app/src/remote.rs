//! Repositories that live elsewhere: Keel keeps a read-only cache of each in its
//! own folder (`keel_git::Git::clone_bare_cache`), named after the address.

use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not an address of a repository.
    Address,
    /// A user name and password or a token in the address: Keel stores no
    /// credentials, and the clone would keep them in its configuration.
    Credentials,
}

/// Where the cache of `url` goes: `<root>/<host>/<owner>/<repo>.git`.
pub fn cache_path(root: &Path, url: &str) -> Result<PathBuf, Refused> {
    let url = url.trim();
    if url.is_empty() || url.starts_with('-') || url.chars().any(char::is_control) {
        return Err(Refused::Address);
    }
    let (host, path) = split(url)?;
    let mut folder = root.join(clean(&host)?);
    let mut parts: Vec<&str> = path
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect();
    let Some(last) = parts.pop() else {
        return Err(Refused::Address);
    };
    for part in parts {
        folder.push(clean(part)?);
    }
    let last = last.strip_suffix(".git").unwrap_or(last);
    folder.push(format!("{}.git", clean(last)?));
    Ok(folder)
}

/// Host and path of an address in any form git takes.
fn split(url: &str) -> Result<(String, &str), Refused> {
    if let Some((scheme, rest)) = url.split_once("://") {
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let (user, host) = match authority.rsplit_once('@') {
            Some((user, host)) => (Some(user), host),
            None => (None, authority),
        };
        // Only SSH names a user without it being a secret.
        let secret = user.is_some_and(|user| user.contains(':') || !scheme.starts_with("ssh"));
        if secret {
            return Err(Refused::Credentials);
        }
        let host = host.rsplit_once(':').map_or(host, |(host, _port)| host);
        return Ok((
            if host.is_empty() {
                "local".into()
            } else {
                host.into()
            },
            path,
        ));
    }
    // `git@host:owner/repo`; a path with a colon before any slash is this form.
    match url.split_once(':') {
        Some((host, path)) if !host.contains('/') && !host.is_empty() => {
            let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
            Ok((host.into(), path))
        }
        _ => Ok(("local".into(), url)),
    }
}

/// A folder name that cannot leave the folder it is in.
fn clean(part: &str) -> Result<String, Refused> {
    let clean: String = part
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || "-_.".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    match clean.trim_matches('.') {
        "" => Err(Refused::Address),
        _ => Ok(clean),
    }
}

/// Whether `path` is a cache Keel made, under `root`.
pub fn is_ours(root: &Path, path: &Path) -> bool {
    let (Ok(root), Ok(path)) = (root.canonicalize(), path.canonicalize()) else {
        return false;
    };
    path != root && path.starts_with(root) && keel_git::is_cache(&path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(url: &str) -> Result<PathBuf, Refused> {
        cache_path(Path::new("/c"), url)
    }

    #[test]
    fn names_the_folder_after_host_owner_and_repository() {
        let expected = Ok(PathBuf::from("/c/github.com/team/keel.git"));
        assert_eq!(at("https://github.com/team/keel"), expected);
        assert_eq!(at("https://github.com/team/keel.git/"), expected);
        assert_eq!(at("git@github.com:team/keel.git"), expected);
        assert_eq!(at("ssh://git@github.com:2222/team/keel"), expected);
        assert_eq!(
            at("/srv/git/keel.git"),
            Ok(PathBuf::from("/c/local/srv/git/keel.git"))
        );
    }

    #[test]
    fn refuses_what_could_leave_the_folder_or_hold_a_secret() {
        assert_eq!(at("https://host/../../etc"), Err(Refused::Address));
        assert_eq!(at("https://host/team/.."), Err(Refused::Address));
        assert_eq!(at("--upload-pack=x"), Err(Refused::Address));
        assert_eq!(at(""), Err(Refused::Address));
        assert_eq!(at("https://host/"), Err(Refused::Address));
        assert_eq!(
            at("https://user:secret@host/a/b"),
            Err(Refused::Credentials)
        );
        assert_eq!(at("https://token@host/a/b"), Err(Refused::Credentials));
        // Odd characters are made harmless, not kept.
        assert_eq!(
            at("https://host/a b/c;d"),
            Ok(PathBuf::from("/c/host/a_b/c_d.git"))
        );
    }
}
