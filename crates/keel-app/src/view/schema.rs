//! OpenAPI files written out as Markdown, to be shown by the preview.
//! The files are someone else's: everything taken from them is escaped or
//! quoted, so it cannot break the document apart.

use std::path::Path;

use serde_json::{Map, Value};

/// How deep inline definitions are followed.
const DEPTH: usize = 16;

/// The text to render for this file: itself for Markdown, a description of it
/// for an API, nothing for anything else.
pub fn markdown(path: &Path, text: &str) -> Option<String> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "md" | "markdown" => Some(text.to_string()),
        // Most of these are no API description: look before parsing.
        "json" | "yaml" | "yml" if text.contains("openapi") || text.contains("swagger") => {
            let value: Value = if extension == "json" {
                serde_json::from_str(text).ok()?
            } else {
                serde_saphyr::from_str(text).ok()?
            };
            openapi(&value)
        }
        _ => None,
    }
}

/// Text on one line, with nothing in it read as Markdown.
pub(super) fn escape(text: &str) -> String {
    let mut out = String::new();
    for (i, word) in text.split_whitespace().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        for c in word.chars() {
            if "\\`*_[]<>|#~&".contains(c) {
                out.push('\\');
            }
            out.push(c);
        }
    }
    out
}

fn code(text: &str) -> String {
    let text = text.replace('`', "'").replace('|', "\\|");
    match text.split_whitespace().collect::<Vec<_>>().join(" ") {
        text if text.is_empty() => text,
        text => format!("`{text}`"),
    }
}

fn line(out: &mut String, text: &str) {
    out.push_str(text);
    out.push_str("\n\n");
}

/// A description, as a quote: whatever it opens ends with it.
fn quote(out: &mut String, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    for part in text.trim().lines() {
        out.push_str(&format!("> {part}\n"));
    }
    out.push('\n');
}

fn table(out: &mut String, head: &[&str], rows: &[Vec<String>]) {
    if rows.is_empty() {
        return;
    }
    out.push_str(&format!("| {} |\n", head.join(" | ")));
    out.push_str(&format!("|{}\n", "---|".repeat(head.len())));
    for row in rows {
        out.push_str(&format!("| {} |\n", row.join(" | ")));
    }
    out.push('\n');
}

fn indented(depth: usize, text: String) -> String {
    match depth {
        0 => text,
        _ => format!("{}↳ {text}", "\u{a0}\u{a0}\u{a0}".repeat(depth - 1)),
    }
}

// OpenAPI 3 and Swagger 2

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn entries(value: Option<&Value>) -> impl Iterator<Item = (&String, &Value)> {
    value.and_then(Value::as_object).into_iter().flatten()
}

fn items(value: Option<&Value>) -> &[Value] {
    value.and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// Follows a reference within the document, once.
fn resolve<'a>(root: &'a Value, value: &'a Value) -> &'a Value {
    value
        .get("$ref")
        .and_then(Value::as_str)
        .and_then(|at| at.strip_prefix('#'))
        .and_then(|at| root.pointer(at))
        .unwrap_or(value)
}

/// A schema in a few words; a referenced one by its name.
fn type_of(schema: &Value, depth: usize) -> String {
    if let Some(at) = schema.get("$ref").and_then(Value::as_str) {
        return code(at.rsplit('/').next().unwrap_or(at));
    }
    if depth > DEPTH {
        return "…".into();
    }
    for (key, between) in [("allOf", " & "), ("oneOf", " or "), ("anyOf", " or ")] {
        let parts = items(schema.get(key));
        if !parts.is_empty() {
            let parts: Vec<String> = parts.iter().map(|p| type_of(p, depth + 1)).collect();
            return parts.join(between);
        }
    }
    let mut out = match schema.get("type") {
        Some(Value::String(ty)) => ty.clone(),
        Some(Value::Array(types)) => types
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" or "),
        _ if schema.get("properties").is_some() => "object".into(),
        _ => String::new(),
    };
    if let Some(of) = schema.get("items") {
        return format!("array of {}", type_of(of, depth + 1));
    }
    if let Some(values) = schema.get("additionalProperties").filter(|v| v.is_object()) {
        return format!("map of {}", type_of(values, depth + 1));
    }
    out = escape(&out);
    if let Some(format) = schema.get("format").and_then(Value::as_str) {
        out.push_str(&format!(" ({})", escape(format)));
    }
    let values: Vec<String> = items(schema.get("enum"))
        .iter()
        .map(|value| match value {
            Value::String(value) => code(value),
            value => code(&value.to_string()),
        })
        .collect();
    if !values.is_empty() {
        out.push_str(&format!(": {}", values.join(", ")));
    }
    out
}

/// The properties of an object, inline ones under their parent.
fn properties(schema: &Value, depth: usize, rows: &mut Vec<Vec<String>>) {
    if depth > DEPTH {
        return;
    }
    for part in items(schema.get("allOf")) {
        properties(part, depth + 1, rows);
    }
    let required = items(schema.get("required"));
    for (name, property) in entries(schema.get("properties")) {
        let needed = required.iter().any(|r| r.as_str() == Some(name));
        rows.push(vec![
            indented(depth, code(name)),
            type_of(property, 0),
            if needed { "yes" } else { "" }.into(),
            escape(text(property, "description")),
        ]);
        let inner = property.get("items").unwrap_or(property);
        properties(inner, depth + 1, rows);
    }
}

fn property_table(out: &mut String, schema: &Value) {
    let mut rows = Vec::new();
    properties(schema.get("items").unwrap_or(schema), 0, &mut rows);
    table(out, &["Property", "Type", "Required", "Description"], &rows);
}

/// The media types a body comes in, with the schema of each.
fn bodies(body: &Value) -> Vec<(&str, &Value)> {
    match body.get("content").and_then(Value::as_object) {
        Some(content) => content
            .iter()
            .map(|(media, body)| (media.as_str(), body.get("schema").unwrap_or(&Value::Null)))
            .collect(),
        // Swagger 2 puts the one schema next to the description.
        None => body.get("schema").map(|s| ("", s)).into_iter().collect(),
    }
}

fn operation(out: &mut String, root: &Value, method: &str, path: &str, shared: &Value, op: &Value) {
    let mark = match method {
        "get" => "🔵",
        "post" => "🟢",
        "put" => "🟠",
        "patch" => "🟣",
        "delete" => "🔴",
        _ => "⚪",
    };
    let deprecated = if op.get("deprecated") == Some(&Value::Bool(true)) {
        " ~~deprecated~~"
    } else {
        ""
    };
    line(
        out,
        &format!(
            "### {mark} {} {}{deprecated}",
            method.to_uppercase(),
            code(path)
        ),
    );
    if !text(op, "summary").is_empty() {
        line(out, &format!("**{}**", escape(text(op, "summary"))));
    }
    quote(out, text(op, "description"));

    let parameters: Vec<&Value> = items(shared.get("parameters"))
        .iter()
        .chain(items(op.get("parameters")))
        .map(|p| resolve(root, p))
        .collect();
    let rows: Vec<Vec<String>> = parameters
        .iter()
        .filter(|p| text(p, "in") != "body")
        .map(|p| {
            vec![
                code(text(p, "name")),
                escape(text(p, "in")),
                type_of(p.get("schema").unwrap_or(p), 0),
                if p.get("required") == Some(&Value::Bool(true)) {
                    "yes"
                } else {
                    ""
                }
                .into(),
                escape(text(p, "description")),
            ]
        })
        .collect();
    table(
        out,
        &["Parameter", "In", "Type", "Required", "Description"],
        &rows,
    );

    let request = op
        .get("requestBody")
        .map(|body| resolve(root, body))
        .or_else(|| parameters.iter().copied().find(|p| text(p, "in") == "body"));
    if let Some(request) = request {
        for (media, schema) in bodies(request) {
            let ty = type_of(schema, 0);
            line(out, &format!("**Request** {} {ty}", code(media)));
            property_table(out, schema);
        }
    }

    let mut rows = Vec::new();
    let mut inline = Vec::new();
    for (status, response) in entries(op.get("responses")) {
        let response = resolve(root, response);
        let described = escape(text(response, "description"));
        let mut found = bodies(response);
        if found.is_empty() {
            found.push(("", &Value::Null));
        }
        for (media, schema) in found {
            rows.push(vec![
                code(status),
                code(media),
                type_of(schema, 0),
                described.clone(),
            ]);
            if schema.get("properties").is_some() {
                inline.push((status, schema));
            }
        }
    }
    table(out, &["Response", "Content", "Type", "Description"], &rows);
    for (status, schema) in inline {
        line(out, &format!("**Response {}**", code(status)));
        property_table(out, schema);
    }
}

fn openapi(root: &Value) -> Option<String> {
    let version = ["openapi", "swagger"]
        .iter()
        .find_map(|key| Some((key, root.get(key)?)))?;
    let paths = root.get("paths").and_then(Value::as_object);
    let info = root.get("info").unwrap_or(&Value::Null);
    let mut out = String::new();
    line(
        &mut out,
        &format!(
            "# {} {}",
            escape(text(info, "title")),
            code(text(info, "version"))
        ),
    );
    let number = version
        .1
        .as_str()
        .map_or_else(|| version.1.to_string(), Into::into);
    line(&mut out, &code(&format!("{} {number}", version.0)));
    quote(&mut out, text(info, "description"));

    let mut servers: Vec<String> = items(root.get("servers"))
        .iter()
        .map(|server| {
            let described = escape(text(server, "description"));
            format!("- {} {described}", code(text(server, "url")))
        })
        .collect();
    if !text(root, "host").is_empty() {
        let at = format!("{}{}", text(root, "host"), text(root, "basePath"));
        servers.push(format!("- {}", code(&at)));
    }
    if !servers.is_empty() {
        line(&mut out, "## Servers");
        line(&mut out, &servers.join("\n"));
    }

    // Operations under their first tag, the tags in the order declared.
    let mut tags: Map<String, Value> = items(root.get("tags"))
        .iter()
        .map(|tag| (text(tag, "name").to_string(), Value::Null))
        .collect();
    let mut operations = Vec::new();
    for (path, item) in paths.into_iter().flatten() {
        let item = resolve(root, item);
        for (method, op) in entries(Some(item)) {
            const METHODS: [&str; 8] = [
                "get", "put", "post", "delete", "options", "head", "patch", "trace",
            ];
            if METHODS.contains(&method.as_str()) {
                let tag = items(op.get("tags")).first().and_then(Value::as_str);
                let tag = tag.unwrap_or("Operations").to_string();
                tags.entry(tag.clone()).or_insert(Value::Null);
                operations.push((tag, method, path, item, op));
            }
        }
    }
    for tag in tags.keys() {
        let mut found = operations.iter().filter(|o| &o.0 == tag).peekable();
        if found.peek().is_none() {
            continue;
        }
        line(&mut out, &format!("## {}", escape(tag)));
        let declared = items(root.get("tags"))
            .iter()
            .find(|t| text(t, "name") == tag);
        quote(&mut out, declared.map_or("", |t| text(t, "description")));
        for (_, method, path, item, op) in found {
            operation(&mut out, root, method, path, item, op);
        }
    }

    let schemas = root
        .pointer("/components/schemas")
        .or_else(|| root.get("definitions"));
    if entries(schemas).next().is_some() {
        line(&mut out, "## Schemas");
        for (name, schema) in entries(schemas) {
            line(&mut out, &format!("### {}", code(name)));
            quote(&mut out, text(schema, "description"));
            if schema.get("properties").is_none() {
                line(&mut out, &type_of(schema, 0));
            }
            property_table(&mut out, schema);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_an_api_from_yaml_or_json() {
        let yaml = "\
openapi: 3.0.0
info: { title: Pets, version: '1' }
paths:
  /pets/{id}:
    parameters:
      - $ref: '#/components/parameters/Id'
    get:
      tags: [pets]
      responses:
        '200':
          description: ok
          content:
            application/json:
              schema: { type: array, items: { $ref: '#/components/schemas/Pet' } }
components:
  parameters:
    Id: { name: id, in: path, required: true, schema: { type: integer } }
  schemas:
    Pet:
      required: [name]
      properties:
        name: { type: string }
";
        let out = markdown(Path::new("api.yaml"), yaml).unwrap();
        for part in [
            "## pets",
            "### 🔵 GET `/pets/{id}`",
            "| `id` | path | integer | yes |  |",
            "| `200` | `application/json` | array of `Pet` | ok |",
            "| `name` | string | yes |  |",
        ] {
            assert!(out.contains(part), "{part} in {out}");
        }
        let json = r##"{"swagger":"2.0","info":{"title":"Old","version":"1"},
            "paths":{"/a":{"post":{"parameters":[{"in":"body","name":"b",
            "schema":{"$ref":"#/definitions/A"}}]}}},
            "definitions":{"A":{"type":"string"}}}"##;
        let out = markdown(Path::new("api.json"), json).unwrap();
        assert!(out.contains("**Request**  `A`"), "{out}");
        assert!(out.contains("### `A`"), "{out}");
        // Other files that merely mention it are left alone.
        assert_eq!(markdown(Path::new("ci.yml"), "name: openapi\n"), None);
        assert_eq!(markdown(Path::new("a.txt"), yaml), None);
    }
}
