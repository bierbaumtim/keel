//! XSD files as a tree of definitions, and what differs between two of them.

use std::collections::{HashMap, HashSet};

use roxmltree::Node as Xml;

const XSD: &str = "http://www.w3.org/2001/XMLSchema";
/// How deep definitions are followed.
const DEPTH: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Section,
    Element,
    Attribute,
    ComplexType,
    SimpleType,
    Group,
    AttributeGroup,
    /// `sequence`, `choice` or `all`.
    Compositor,
    /// One of an enumeration.
    Value,
    /// `any`, `anyAttribute`, an import.
    Other,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mark {
    #[default]
    Same,
    Added,
    Removed,
    Changed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub kind: Kind,
    pub name: String,
    /// The type, or what it is derived from.
    pub detail: String,
    /// How often, or for an attribute whether it is needed.
    pub occurs: String,
    pub doc: String,
    /// Definitions whose members belong to this one too.
    refs: Vec<(Kind, String)>,
    pub children: Vec<Node>,
    pub mark: Mark,
}

impl Node {
    fn new(kind: Kind, name: &str) -> Self {
        Self {
            kind,
            name: name.to_string(),
            detail: String::new(),
            occurs: String::new(),
            doc: String::new(),
            refs: Vec::new(),
            children: Vec::new(),
            mark: Mark::Same,
        }
    }

    /// Whether this or something inside it differs.
    fn dirty(&self) -> bool {
        self.mark != Mark::Same || self.children.iter().any(Node::dirty)
    }
}

/// The sections of a schema.
pub type Schema = Vec<Node>;

fn is(node: &Xml, name: &str) -> bool {
    node.tag_name().namespace() == Some(XSD) && node.tag_name().name() == name
}

fn children<'a, 'i>(node: Xml<'a, 'i>) -> impl Iterator<Item = Xml<'a, 'i>> {
    node.children()
        .filter(|child| child.tag_name().namespace() == Some(XSD))
}

fn child<'a, 'i>(node: Xml<'a, 'i>, name: &str) -> Option<Xml<'a, 'i>> {
    children(node).find(|child| child.tag_name().name() == name)
}

fn documentation(node: Xml) -> String {
    let lines: Vec<&str> = children(node)
        .filter(|child| is(child, "annotation"))
        .flat_map(children)
        .filter(|child| is(child, "documentation"))
        .filter_map(|child| child.text())
        .flat_map(str::lines)
        .map(str::trim)
        .collect();
    lines.join("\n").trim().to_string()
}

fn occurs(node: Xml) -> String {
    let min = node.attribute("minOccurs").unwrap_or("1");
    let max = match node.attribute("maxOccurs").unwrap_or("1") {
        "unbounded" => "*",
        max => max,
    };
    match (min, max) {
        ("1", "1") => String::new(),
        _ if min == max => min.to_string(),
        _ => format!("{min}..{max}"),
    }
}

fn usage(node: Xml) -> String {
    let mut parts = Vec::new();
    if let Some(usage) = node.attribute("use") {
        parts.push(usage.to_string());
    }
    for key in ["default", "fixed"] {
        if let Some(value) = node.attribute(key) {
            parts.push(format!("{key} {value}"));
        }
    }
    parts.join(", ")
}

/// The definition a qualified name points at; a built-in type has none.
// shortcut: found by its local name, and imported schemas are not read; resolve
// namespaces and locations if two definitions get mixed up.
fn refer(node: Xml, name: &str, kind: Kind) -> Option<(Kind, String)> {
    let (prefix, local) = match name.split_once(':') {
        Some((prefix, local)) => (Some(prefix), local),
        None => (None, name),
    };
    (node.lookup_namespace_uri(prefix) != Some(XSD)).then(|| (kind, local.to_string()))
}

/// A restriction, list or union: its facets in words, its values as children.
fn simple(xml: Xml, node: &mut Node) {
    if let Some(restriction) = child(xml, "restriction") {
        let base = restriction.attribute("base").unwrap_or("");
        node.refs
            .extend(refer(restriction, base, Kind::SimpleType).filter(|_| !base.is_empty()));
        let facets: Vec<String> = children(restriction)
            .filter(|facet| !is(facet, "enumeration"))
            .filter_map(|facet| {
                let value = facet.attribute("value")?;
                Some(format!("{} {value}", facet.tag_name().name()))
            })
            .collect();
        node.detail = base.to_string();
        if !facets.is_empty() {
            node.detail.push_str(&format!(" ({})", facets.join(", ")));
        }
        for facet in children(restriction).filter(|facet| is(facet, "enumeration")) {
            let mut value = Node::new(Kind::Value, facet.attribute("value").unwrap_or(""));
            value.doc = documentation(facet);
            node.children.push(value);
        }
    } else if let Some(list) = child(xml, "list") {
        node.detail = format!("list of {}", list.attribute("itemType").unwrap_or("?"));
    } else if let Some(union) = child(xml, "union") {
        let members = union.attribute("memberTypes").unwrap_or("");
        node.detail = format!("union of {members}");
    }
}

/// Puts what `xml` contains into `node`. `top` is directly in a definition,
/// where a plain sequence says nothing the order does not.
fn content(xml: Xml, node: &mut Node, top: bool, depth: usize) {
    if depth > DEPTH {
        return;
    }
    for part in children(xml) {
        match part.tag_name().name() {
            "complexType" | "complexContent" | "simpleContent" => {
                content(part, node, top, depth + 1)
            }
            "extension" | "restriction" => {
                if let Some(base) = part.attribute("base") {
                    let extends = part.tag_name().name() == "extension";
                    let verb = if extends { "extends" } else { "restricts" };
                    node.detail = format!("{verb} {base}");
                    // A restriction states anew what it keeps.
                    if extends {
                        node.refs.extend(refer(part, base, Kind::ComplexType));
                    }
                }
                content(part, node, top, depth + 1);
            }
            "sequence" if top && occurs(part).is_empty() => content(part, node, top, depth + 1),
            _ => node.children.extend(member(part, depth + 1)),
        }
    }
}

/// An element, attribute, compositor or reference; nothing for the rest.
fn member(xml: Xml, depth: usize) -> Option<Node> {
    if depth > DEPTH {
        return None;
    }
    let tag = xml.tag_name().name();
    let name = xml.attribute("name");
    let reference = xml.attribute("ref");
    let mut node = match tag {
        "element" | "attribute" => {
            let (kind, referred) = if tag == "element" {
                (Kind::Element, Kind::Element)
            } else {
                (Kind::Attribute, Kind::Attribute)
            };
            let mut node = Node::new(kind, name.or(reference).unwrap_or("?"));
            node.occurs = if tag == "element" {
                occurs(xml)
            } else {
                usage(xml)
            };
            if let Some(ty) = xml.attribute("type") {
                node.detail = ty.to_string();
                let complex = (Kind::ComplexType, Kind::SimpleType);
                node.refs.extend(refer(xml, ty, complex.0));
            } else if let Some(reference) = reference {
                node.refs.extend(refer(xml, reference, referred));
            } else if let Some(inline) = child(xml, "simpleType") {
                simple(inline, &mut node);
            } else if let Some(inline) = child(xml, "complexType") {
                content(inline, &mut node, true, depth);
            }
            node
        }
        "sequence" | "choice" | "all" => {
            let mut node = Node::new(Kind::Compositor, tag);
            node.occurs = occurs(xml);
            content(xml, &mut node, false, depth);
            node
        }
        "group" | "attributeGroup" => {
            let kind = if tag == "group" {
                Kind::Group
            } else {
                Kind::AttributeGroup
            };
            let mut node = Node::new(kind, name.or(reference).unwrap_or("?"));
            node.occurs = occurs(xml);
            match reference {
                Some(reference) => node.refs.extend(refer(xml, reference, kind)),
                None => content(xml, &mut node, true, depth),
            }
            node
        }
        "any" | "anyAttribute" => {
            let mut node = Node::new(Kind::Other, tag);
            node.occurs = occurs(xml);
            node
        }
        "complexType" => {
            let mut node = Node::new(Kind::ComplexType, name.unwrap_or("?"));
            content(xml, &mut node, true, depth);
            node
        }
        "simpleType" => {
            let mut node = Node::new(Kind::SimpleType, name.unwrap_or("?"));
            simple(xml, &mut node);
            node
        }
        _ => return None,
    };
    node.doc = documentation(xml);
    Some(node)
}

pub fn parse(text: &str) -> Option<Schema> {
    let document = roxmltree::Document::parse(text.trim_start_matches('\u{feff}')).ok()?;
    let root = document.root_element();
    if !is(&root, "schema") {
        return None;
    }
    let mut about = Node::new(Kind::Section, "Schema");
    about.detail = root.attribute("targetNamespace").unwrap_or("").to_string();
    about.doc = documentation(root);
    for part in children(root) {
        let tag = part.tag_name().name();
        if ["import", "include", "redefine"].contains(&tag) {
            let from = part
                .attribute("schemaLocation")
                .or(part.attribute("namespace"));
            let mut node = Node::new(Kind::Other, tag);
            node.detail = from.unwrap_or("?").to_string();
            about.children.push(node);
        }
    }
    let mut sections = vec![about];
    for (tag, title) in [
        ("element", "Elements"),
        ("complexType", "Complex types"),
        ("simpleType", "Simple types"),
        ("group", "Groups"),
        ("attributeGroup", "Attribute groups"),
        ("attribute", "Attributes"),
    ] {
        let mut section = Node::new(Kind::Section, title);
        section.children = children(root)
            .filter(|part| part.tag_name().name() == tag)
            .filter_map(|part| member(part, 0))
            .collect();
        if !section.children.is_empty() {
            sections.push(section);
        }
    }
    Some(sections)
}

/// Marks a node and all of it as only in one version.
fn all(mut node: Node, mark: Mark) -> Node {
    node.mark = mark;
    node.children = node
        .children
        .into_iter()
        .map(|child| all(child, mark))
        .collect();
    node
}

/// What names a node among its siblings; the second of a kind and name is
/// another one than the first.
fn keys(nodes: &[Node]) -> Vec<(Kind, String, usize)> {
    let mut seen = HashMap::new();
    nodes
        .iter()
        .map(|node| {
            let count = seen.entry((node.kind, node.name.clone())).or_insert(0);
            *count += 1;
            (node.kind, node.name.clone(), *count)
        })
        .collect()
}

/// Both versions in one tree: the order of the new one, what is gone where it
/// used to be.
pub fn merge(old: Schema, new: Schema) -> Schema {
    let (old_keys, new_keys) = (keys(&old), keys(&new));
    let kept: HashSet<_> = new_keys.iter().cloned().collect();
    let at: HashMap<_, _> = old_keys.iter().cloned().zip(0..).collect();
    let mut old: Vec<Option<Node>> = old.into_iter().map(Some).collect();
    let mut out = Vec::new();
    let mut next = 0;
    let gone = |old: &mut Vec<Option<Node>>, from: usize, to: usize, out: &mut Schema| {
        for (node, key) in old.iter_mut().zip(&old_keys).take(to).skip(from) {
            if !kept.contains(key) {
                out.extend(node.take().map(|node| all(node, Mark::Removed)));
            }
        }
    };
    for (mut node, key) in new.into_iter().zip(new_keys) {
        let found = at.get(&key).and_then(|&index: &usize| {
            gone(&mut old, next, index, &mut out);
            next = next.max(index + 1);
            old.get_mut(index)?.take()
        });
        match found {
            Some(before) => {
                let differs = (&before.detail, &before.occurs, &before.doc)
                    != (&node.detail, &node.occurs, &node.doc);
                if differs {
                    node.mark = Mark::Changed;
                }
                node.children = merge(before.children, node.children);
                out.push(node);
            }
            None => out.push(all(node, Mark::Added)),
        }
    }
    let end = old.len();
    gone(&mut old, next, end, &mut out);
    out
}

/// One line of the tree as it is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Names the node, to open or close it.
    pub id: String,
    pub depth: usize,
    /// `None` if there is nothing inside.
    pub open: Option<bool>,
    /// Something inside differs.
    pub dirty: bool,
    pub kind: Kind,
    pub name: String,
    pub detail: String,
    pub occurs: String,
    pub doc: String,
    pub mark: Mark,
}

type Definitions<'a> = HashMap<(Kind, &'a str), &'a Node>;

/// The definitions `node` takes members from. A type may be simple or complex.
fn referred<'a>(node: &Node, known: &Definitions<'a>) -> Vec<&'a Node> {
    node.refs
        .iter()
        .filter_map(|(kind, name)| {
            let other = match kind {
                Kind::ComplexType => Kind::SimpleType,
                kind => *kind,
            };
            known
                .get(&(*kind, name.as_str()))
                .or_else(|| known.get(&(other, name.as_str())))
                .copied()
        })
        .collect()
}

/// What is inside `node`, inherited members first.
fn inside<'a>(node: &'a Node, known: &Definitions<'a>, depth: usize) -> Vec<&'a Node> {
    let mut found = Vec::new();
    if depth < DEPTH {
        for definition in referred(node, known) {
            found.extend(inside(definition, known, depth + 1));
        }
    }
    found.extend(&node.children);
    found
}

fn walk<'a>(
    node: &'a Node,
    above: &str,
    depth: usize,
    known: &Definitions<'a>,
    toggled: &dyn Fn(&str) -> bool,
    rows: &mut Vec<Row>,
) {
    let id = format!("{above}/{:?} {}", node.kind, node.name);
    let parts = inside(node, known, 0);
    // What is written right there starts open; what is only referred to starts
    // closed, so that a type containing itself ends.
    let written = !node.children.is_empty();
    let by_default = written && (node.refs.is_empty() || depth < 2);
    let open = (!parts.is_empty() && depth < DEPTH).then(|| by_default != toggled(&id));
    let dirty = node.children.iter().any(Node::dirty)
        || referred(node, known)
            .iter()
            .any(|definition| definition.dirty());
    rows.push(Row {
        id: id.clone(),
        depth,
        open,
        dirty,
        kind: node.kind,
        name: node.name.clone(),
        detail: node.detail.clone(),
        occurs: node.occurs.clone(),
        doc: node.doc.clone(),
        mark: node.mark,
    });
    if open == Some(true) {
        let mut seen = HashMap::new();
        for part in parts {
            // Two alike next to each other open each on its own.
            let count = seen.entry((part.kind, &part.name)).or_insert(0);
            *count += 1;
            walk(
                part,
                &format!("{id}#{count}"),
                depth + 1,
                known,
                toggled,
                rows,
            );
        }
    }
}

/// The rows to show. `toggled` says which nodes were opened or closed by hand.
pub fn rows(schema: &Schema, toggled: &dyn Fn(&str) -> bool) -> Vec<Row> {
    let known: Definitions = schema
        .iter()
        .filter(|section| section.name != "Schema")
        .flat_map(|section| &section.children)
        // A removed definition must not hide the one in force.
        .filter(|node| node.mark != Mark::Removed)
        .map(|node| ((node.kind, node.name.as_str()), node))
        .collect();
    let mut rows = Vec::new();
    for section in schema {
        walk(section, "", 0, &known, toggled, &mut rows);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema(p: &str, line: &str) -> String {
        format!(
            r#"<{p}:schema xmlns:{p}="http://www.w3.org/2001/XMLSchema">
              <{p}:element name="order" type="Order"/>
              <{p}:complexType name="Order">
                <{p}:sequence>
                  {line}
                  <{p}:element name="child" type="Order" minOccurs="0"/>
                  <{p}:choice minOccurs="0"><{p}:element name="note" type="State"/></{p}:choice>
                </{p}:sequence>
                <{p}:attribute name="id" use="required"/>
              </{p}:complexType>
              <{p}:simpleType name="State">
                <{p}:restriction base="{p}:string"><{p}:enumeration value="open"/></{p}:restriction>
              </{p}:simpleType>
            </{p}:schema>"#
        )
    }

    fn shown(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|row| {
                let mark = match row.mark {
                    Mark::Same => "",
                    Mark::Added => " +",
                    Mark::Removed => " -",
                    Mark::Changed => " ~",
                };
                format!("{}{}{mark}", "  ".repeat(row.depth), row.name)
            })
            .collect()
    }

    #[test]
    fn opens_a_recursive_type_one_step_at_a_time() {
        let tree = parse(&schema("xs", "")).unwrap();
        let rows_closed = rows(&tree, &|_| false);
        assert_eq!(
            shown(&rows_closed),
            [
                "Schema",
                "Elements",
                "  order",
                "Complex types",
                "  Order",
                "    child",
                "    choice",
                "      note",
                "    id",
                "Simple types",
                "  State",
                "    open",
            ]
        );
        let order = rows_closed[2].id.clone();
        assert_eq!(rows_closed[2].open, Some(false));
        let opened = rows(&tree, &|id| id == order);
        assert_eq!(
            shown(&opened)[2..7],
            ["  order", "    child", "    choice", "      note", "    id"]
        );
        // The type inside itself stays closed, a built-in type has nothing.
        assert_eq!(opened[3].open, Some(false));
        let other = parse(&schema("xsd", "")).unwrap();
        assert_eq!(shown(&rows(&other, &|_| false)), shown(&rows_closed));
        assert_eq!(parse("<a/>"), None);
        assert_eq!(parse("<a"), None);
    }

    #[test]
    fn marks_what_differs_between_two_versions() {
        let element =
            |name: &str, ty: &str| format!(r#"<xs:element name="{name}" type="xs:{ty}"/>"#);
        let old = element("a", "int") + &element("gone", "int") + &element("b", "int");
        let new = element("a", "string") + &element("b", "int") + &element("new", "int");
        let tree = merge(
            parse(&schema("xs", &old)).unwrap(),
            parse(&schema("xs", &new)).unwrap(),
        );
        let rows = rows(&tree, &|_| false);
        let all = shown(&rows);
        for line in ["    a ~", "    gone -", "    b", "    new +"] {
            assert!(all.iter().any(|row| row == line), "{line} in {all:?}");
        }
        assert!(all.iter().position(|r| r == "    gone -") < all.iter().position(|r| r == "    b"));
        // The closed element says that its type differs.
        assert!(rows[2].dirty && rows[2].mark == Mark::Same);
    }
}
