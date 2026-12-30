//! Which files hold secrets, and their text with the values replaced. The real
//! text stays with whoever has it; only what a view is given is masked, so that
//! nothing hidden can be copied or searched.

// A fallback for an offset that cannot be wrong could show a secret unmasked.
#![allow(
    clippy::indexing_slicing,
    clippy::string_slice,
    reason = "every offset comes from `find`, `len` or a scan of the same string"
)]

use std::path::Path;

/// Always as long as this, so that it does not tell the length of a value.
pub const MASK: &str = "••••••••";

/// Every value is hidden.
pub const VALUES: &[&str] = &[
    ".env",
    ".env.*",
    "*.env",
    ".npmrc",
    ".netrc",
    ".pypirc",
    "*.tfvars",
    "secrets.json",
];
/// Only values that look secret, by their key or by themselves.
pub const KEYED: &[&str] = &[
    "appsettings*.json",
    "launchSettings.json",
    "web.config",
    "nuget.config",
    "*.pubxml.user",
];
/// The whole content is hidden.
pub const WHOLE: &[&str] = &[
    "*.pem",
    "*.key",
    "*.pfx",
    "*.p12",
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    Values,
    Keyed,
    Whole,
}

/// How the file at `path` is masked, going by its name; `extra` are the
/// patterns from the settings.
pub fn rule(path: &Path, extra: &[String]) -> Option<Rule> {
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    let is = |pattern: &str| matches(&pattern.to_lowercase(), &name);
    if WHOLE.iter().any(|p| is(p)) {
        Some(Rule::Whole)
    } else if VALUES.iter().any(|p| is(p)) || extra.iter().any(|p| is(p)) {
        Some(Rule::Values)
    } else {
        KEYED.iter().any(|p| is(p)).then_some(Rule::Keyed)
    }
}

/// The rule for a file a patch names, which also covers the old name of a
/// renamed one.
pub fn patch_rule(patch: &[u8], extra: &[String]) -> Option<Rule> {
    // Only the header: this runs on every draw.
    let header = patch.windows(3).position(|bytes| bytes == b"\n@@");
    String::from_utf8_lossy(&patch[..header.unwrap_or(patch.len())])
        .lines()
        .filter_map(|line| {
            line.strip_prefix("--- a/")
                .or_else(|| line.strip_prefix("+++ b/"))
        })
        .find_map(|path| rule(Path::new(path.trim_end()), extra))
}

/// `*` stands for any number of characters; there are no other wildcards.
fn matches(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == name,
        Some((start, rest)) => name.strip_prefix(start).is_some_and(|name| {
            (0..=name.len())
                .filter(|&at| name.is_char_boundary(at))
                .any(|at| matches(rest, &name[at..]))
        }),
    }
}

/// A whole file, line by line.
pub fn text(rule: Rule, text: &str) -> String {
    text.split_inclusive('\n')
        .map(|whole| {
            let content = whole.strip_suffix('\n').unwrap_or(whole);
            line(rule, content) + &whole[content.len()..]
        })
        .collect()
}

/// A patch with its lines masked. They stay where they are, so that lines picked
/// in the masked patch are the same ones in the real one.
pub fn patch(rule: Rule, patch: &str) -> String {
    let mut body = false;
    patch
        .split_inclusive('\n')
        .map(|whole| {
            let content = whole.strip_suffix('\n').unwrap_or(whole);
            let end = &whole[content.len()..];
            if let Some(range) = content.strip_prefix("@@") {
                body = true;
                // Git repeats a line of the file behind the second `@@`.
                let close = range.find("@@").map_or(content.len(), |at| at + 4);
                format!("{}{end}", &content[..close])
            } else if content.starts_with("diff --git") {
                body = false;
                whole.to_owned()
            } else if body && content.starts_with([' ', '+', '-']) {
                let (sign, rest) = content.split_at(1);
                format!("{sign}{}{end}", line(rule, rest))
            } else {
                whole.to_owned()
            }
        })
        .collect()
}

/// One line, without its `\n`.
// shortcut: every line is judged on its own, so that a diff hunk works like a
// file. A value spread over lines is only hidden under `Values` and `Whole`, and
// under `Keyed` one below a secret-looking parent or in another line than its
// key stays visible; parse the whole file if that happens in practice.
pub fn line(rule: Rule, line: &str) -> String {
    let (line, end) = match line.strip_suffix('\r') {
        Some(line) => (line, "\r"),
        None => (line, ""),
    };
    let masked = match rule {
        _ if line.trim().is_empty() => line.to_owned(),
        Rule::Whole => whole(line),
        Rule::Values => values(line),
        Rule::Keyed => keyed(line),
    };
    masked + end
}

/// Nothing but the indentation.
fn whole(line: &str) -> String {
    let indent = line.len() - line.trim_start().len();
    format!("{}{MASK}", &line[..indent])
}

fn values(line: &str) -> String {
    let trimmed = line.trim();
    // A section of an ini or TOML file.
    let section = trimmed
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .is_some_and(is_key);
    if section {
        return line.to_owned();
    }
    if trimmed.starts_with(['"', '{', '}', '[', ']']) {
        return json(line, |_, _| true);
    }
    if trimmed.starts_with(['#', ';']) && !commented_out(trimmed) {
        return line.to_owned();
    }
    let opens = |value: &str| matches!(value, "{" | "[");
    if let Some((key, value)) = line.split_once('=')
        && is_key(key)
    {
        let shown = value.trim();
        // The end of a line of base64 looks like a key with nothing, or `=`.
        let constant = !key.chars().any(char::is_lowercase);
        return match shown {
            "" if constant => line.to_owned(),
            "" => whole(line),
            _ if shown.chars().all(|c| c == '=') => whole(line),
            _ if opens(shown) => line.to_owned(),
            _ => {
                let space = value.len() - value.trim_start().len();
                let comment = trailing_comment(&value[space..]);
                format!("{key}={}{MASK}{comment}", &value[..space])
            }
        };
    }
    if let Some((key, value)) = line.split_once(':')
        && is_key(key)
        && (value.is_empty() || value.starts_with(' '))
    {
        return match value.trim() {
            "" => line.to_owned(),
            shown if opens(shown) => line.to_owned(),
            _ => format!("{key}: {MASK}"),
        };
    }
    whole(line)
}

/// Whether a comment is a disabled `KEY=value` or `key: value`, whose value
/// may well still be a secret, and not prose.
fn commented_out(comment: &str) -> bool {
    let assigned = comment
        .split_once('=')
        .is_some_and(|(key, value)| is_key(key) && !value.trim().is_empty());
    let mapped = comment.split_once(": ").is_some_and(|(key, value)| {
        // More than one word is a sentence, as in `# Note: ask the team`.
        is_key(key) && value.split_whitespace().count() == 1
    });
    assigned || mapped
}

/// The ` # …` behind a value, with the space before it. A `#` inside quotes or
/// without a space before it belongs to the value.
fn trailing_comment(value: &str) -> &str {
    let after = match value.chars().next() {
        Some('"') => string_end(value.as_bytes(), 0),
        Some('\'') => value[1..].find('\'').map_or(value.len(), |at| at + 2),
        _ => 0,
    };
    let rest = &value[after..];
    match rest.find(" #").into_iter().chain(rest.find("\t#")).min() {
        Some(at) => &rest[rest[..at].trim_end().len()..],
        None => "",
    }
}

/// Whether what stands before a `=` or `:` is a name, also a commented out one.
fn is_key(key: &str) -> bool {
    let key = key.trim().trim_start_matches(['#', ';']).trim_start();
    let key = key.strip_prefix("export ").unwrap_or(key).trim();
    // Only npm has names with a colon; elsewhere it may belong to a value.
    let npm = key.starts_with("//") || key.starts_with('@');
    !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_alphanumeric() || "_.-".contains(c) || (npm && "/:@".contains(c)))
}

fn keyed(line: &str) -> String {
    let trimmed = line.trim_start();
    if !trimmed.starts_with('"') && (line.contains('<') || line.contains("=\"")) {
        return xml(line);
    }
    json(line, |key, value| {
        key.is_some_and(secret_name) || secret_value(value)
    })
}

fn secret_name(name: &str) -> bool {
    let name = name.to_lowercase();
    [
        "password",
        "passwd",
        "pwd",
        "secret",
        "token",
        "apikey",
        "api_key",
        "api-key",
        "accesskey",
        "accountkey",
        "privatekey",
        "connectionstring",
        "credential",
    ]
    .iter()
    .any(|word| name.contains(word))
}

/// A connection string or an address that carries a password.
fn secret_value(value: &str) -> bool {
    let value = value.to_lowercase();
    let address = value.split_once("://").is_some_and(|(_, rest)| {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
        authority
            .rsplit_once('@')
            .is_some_and(|(user, _)| user.contains(':'))
    });
    address
        || ["password=", "pwd=", "accountkey=", "sharedaccesskey="]
            .iter()
            .any(|part| value.contains(part))
}

/// Replaces the strings and numbers `hide` picks, given the key before them.
/// Keys stay.
fn json(line: &str, hide: impl Fn(Option<&str>, &str) -> bool) -> String {
    const BETWEEN: &[u8] = b"{}[],: \t";
    let bytes = line.as_bytes();
    let (mut masked, mut copied, mut at) = (String::new(), 0, 0);
    let mut key = None;
    while at < bytes.len() {
        if BETWEEN.contains(&bytes[at]) {
            at += 1;
            continue;
        }
        let quoted = bytes[at] == b'"';
        let end = if quoted {
            string_end(bytes, at)
        } else {
            bytes[at..]
                .iter()
                .position(|byte| *byte == b'"' || BETWEEN.contains(byte))
                .map_or(bytes.len(), |length| at + length)
        };
        let token = line[at..end].trim_matches('"');
        if line[end..].trim_start().starts_with(':') {
            key = Some(token);
        } else if !token.is_empty() && hide(key, token) {
            let quote = if quoted { "\"" } else { "" };
            masked.push_str(&line[copied..at]);
            masked.push_str(&format!("{quote}{MASK}{quote}"));
            copied = end;
        }
        at = end;
    }
    masked + &line[copied..]
}

/// Behind the quote that closes the string opened at `start`.
fn string_end(bytes: &[u8], start: usize) -> usize {
    let mut at = start + 1;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'"' => return at + 1,
            _ => at += 1,
        }
    }
    bytes.len()
}

/// Attributes and element text of `web.config`, `nuget.config` and publish
/// profiles.
fn xml(line: &str) -> String {
    // The names of the attributes and where their values are.
    let mut attributes = Vec::new();
    let mut from = 0;
    while let Some(found) = line[from..].find('=') {
        let equals = from + found;
        from = equals + 1;
        let rest = line[from..].trim_start();
        let Some(quote) = rest.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
            continue;
        };
        let start = line.len() - rest.len() + 1;
        let Some(length) = line[start..].find(quote) else {
            continue;
        };
        let before = line[..equals].trim_end();
        let name = before
            .rsplit(|c: char| c.is_whitespace() || c == '<')
            .next()
            .unwrap_or(before);
        attributes.push((name, start..start + length));
        from = start + length + 1;
    }
    // `<add key="ApiKey" value="…"/>`.
    let named = attributes
        .iter()
        .any(|(name, value)| matches!(*name, "key" | "name") && secret_name(&line[value.clone()]));
    let mut hidden: Vec<_> = attributes
        .into_iter()
        .filter(|(name, value)| {
            secret_name(name)
                || secret_value(&line[value.clone()])
                || (named && name.eq_ignore_ascii_case("value"))
        })
        .map(|(_, value)| value)
        .collect();
    // `<Password>…</Password>`.
    if let Some(close) = line.find("</")
        && let Some(open) = line[..close].rfind('>')
    {
        let tag = line[close + 2..].split('>').next().unwrap_or_default();
        let value = &line[open + 1..close];
        if secret_name(tag) || secret_value(value) {
            hidden.push(open + 1..close);
        }
    }
    hidden.sort_by_key(|range| range.start);
    let (mut masked, mut copied) = (String::new(), 0);
    for range in hidden {
        if range.is_empty() || range.start < copied {
            continue;
        }
        masked.push_str(&line[copied..range.start]);
        masked.push_str(MASK);
        copied = range.end;
    }
    masked + &line[copied..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_files_by_name() {
        let of = |name: &str| rule(Path::new(name), &["*.local.yml".into()]);
        for name in [".env", "a/.env.example", "prod.env", "secrets.json"] {
            assert_eq!(of(name), Some(Rule::Values), "{name}");
        }
        assert_eq!(of("App.LOCAL.yml"), Some(Rule::Values));
        assert_eq!(of("appsettings.Development.json"), Some(Rule::Keyed));
        assert_eq!(of("keys/id_rsa"), Some(Rule::Whole));
        for name in ["id_rsa.pub", "environment.rs", ".envrc", "local.yml"] {
            assert_eq!(of(name), None, "{name}");
        }
        let renamed = b"diff --git a/.env b/x\n--- a/.env\n+++ b/x\n@@ -1 +1 @@\n";
        assert_eq!(patch_rule(renamed, &[]), Some(Rule::Values));
    }

    #[test]
    fn hides_values_and_keeps_keys() {
        for (line, shown) in [
            ("API_KEY=abc", "API_KEY=••••••••"),
            ("export TOKEN = 'a b'\r", "export TOKEN = ••••••••\r"),
            ("# OLD=abc", "# OLD=••••••••"),
            ("# the database, see x?a=b", "# the database, see x?a=b"),
            ("; Note: ask the team", "; Note: ask the team"),
            ("# password: abc", "# password: ••••••••"),
            ("A=true  # why", "A=••••••••  # why"),
            ("A=ab#cd", "A=••••••••"),
            (r#"A="a # b" # c"#, "A=•••••••• # c"),
            (r#"A="a\" # b""#, "A=••••••••"),
            ("A='a # b'", "A=••••••••"),
            ("EMPTY=", "EMPTY="),
            ("abcDEF12==", "••••••••"),
            ("abcDEF123=", "••••••••"),
            ("  MIIEvQIBADANBg", "  ••••••••"),
            ("password hunter2", "••••••••"),
            ("password:s3cr=et", "••••••••"),
            (
                "//npm.org/:_authToken=abc",
                "//npm.org/:_authToken=••••••••",
            ),
            ("  user: tim", "  user: ••••••••"),
            ("[default]", "[default]"),
            (r#"  "Key": "a\"b","#, r#"  "Key": "••••••••","#),
            (r#"  "Smtp": {"#, r#"  "Smtp": {"#),
            (
                r#"  "Ids": ["a", 12]"#,
                r#"  "Ids": ["••••••••", ••••••••]"#,
            ),
        ] {
            assert_eq!(super::line(Rule::Values, line), shown, "{line}");
        }
    }

    #[test]
    fn hides_what_looks_secret_in_settings() {
        for (line, shown) in [
            (r#""Port": 5000,"#, r#""Port": 5000,"#),
            (r#""ApiKey": "abc","#, r#""ApiKey": "••••••••","#),
            (
                r#"{ "Url": "http://a", "Password": "x" }"#,
                r#"{ "Url": "http://a", "Password": "••••••••" }"#,
            ),
            (r#""Default": "Server=a;Pwd=b""#, r#""Default": "••••••••""#),
            (r#""Bus": "amqp://u:p@host/v""#, r#""Bus": "••••••••""#),
            (
                r#"<add key="ApiKey" value="abc" />"#,
                r#"<add key="ApiKey" value="••••••••" />"#,
            ),
            (
                r#"<add name="Db" connectionString="x" />"#,
                r#"<add name="Db" connectionString="••••••••" />"#,
            ),
            (
                r#"<add key="Debug" value="on"/>"#,
                r#"<add key="Debug" value="on"/>"#,
            ),
            ("<Password>abc</Password>", "<Password>••••••••</Password>"),
        ] {
            assert_eq!(super::line(Rule::Keyed, line), shown, "{line}");
        }
    }

    #[test]
    fn keeps_the_lines_of_a_patch() {
        let patch = "diff --git a/.env b/.env\n--- a/.env\n+++ b/.env\n\
                     @@ -1,2 +1,2 @@ TOKEN=abc\n A=1\n--- x\n+B=2\n\\ No newline at end of file\n";
        let masked = super::patch(Rule::Values, patch);
        assert_eq!(
            masked,
            "diff --git a/.env b/.env\n--- a/.env\n+++ b/.env\n\
             @@ -1,2 +1,2 @@\n A=••••••••\n-••••••••\n+B=••••••••\n\\ No newline at end of file\n"
        );
        assert_eq!(text(Rule::Whole, "a\r\n\nb"), "••••••••\r\n\n••••••••");
    }
}
