//! Finds components and what of them can be said in JSON.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use quote::ToTokens;
use syn::{Fields, ImplItem, Item, UseTree, Visibility};

/// Components with a promise of compatibility. All others are experimental.
const STABLE: &[&str] = &["Button", "Checkbox"];

/// Left out by hand, with the reason.
const EXCLUDED: &[(&str, &str)] = &[
    ("Slider", "written by hand as `slider`"),
    ("NumberInput", "written by hand as `number_input`"),
    ("Textarea", "written by hand as `textarea`"),
    ("Editor", "written by hand as `editor`"),
    ("ColorPicker", "written by hand as `color_picker`"),
    ("ColorSelect", "written by hand as `color_select`"),
    ("OtpInput", "written by hand as `otp_input`"),
    ("Combobox", "written by hand as `combobox`"),
    ("List", "written by hand as `list`"),
    ("Tree", "written by hand as `tree`"),
    ("Diff", "written by hand as `diff`"),
    ("Popover", "written by hand as `popover`"),
    ("MessageScroller", "written by hand as `message_scroller`"),
    ("Carousel", "written by hand as `carousel`"),
    ("CarouselContent", "written by hand as `carousel`"),
    ("CarouselItem", "written by hand as `carousel`"),
    ("CarouselNext", "written by hand as `carousel`"),
    ("CarouselPrevious", "written by hand as `carousel`"),
    ("CarouselPaginationItem", "written by hand as `carousel`"),
    ("Questionnaire", "written by hand as `questionnaire`"),
    ("QuestionnaireActions", "written by hand as `questionnaire`"),
    ("QuestionnaireChoice", "written by hand as `questionnaire`"),
    ("QuestionnaireChoices", "written by hand as `questionnaire`"),
    ("QuestionnaireError", "written by hand as `questionnaire`"),
    ("QuestionnaireInput", "written by hand as `questionnaire`"),
    ("QuestionnaireItem", "written by hand as `questionnaire`"),
    (
        "QuestionnaireProgress",
        "written by hand as `questionnaire`",
    ),
    (
        "Command",
        "Keel has the command center; a plugin adds commands to it",
    ),
    ("SpeechButton", "needs the microphone"),
    ("SpeechWaveform", "needs the microphone"),
    ("AlertDialog", "a plugin shows its own dialog"),
    ("Dialog", "a plugin shows its own dialog"),
    ("Sheet", "a plugin shows its own dialog"),
    ("InputToken", "part of the editor's completion"),
    ("Caret", "a drawing primitive"),
    ("CrossLine", "a drawing primitive"),
    ("Dot", "a drawing primitive"),
    ("Calendar", "written by hand as `calendar`"),
    ("DatePicker", "written by hand as `date_picker`"),
    ("TimeField", "written by hand as `time_field`"),
    ("DataTable", "keeps state: adapter `table`"),
    ("Table", "replaced by the adapter `table`"),
    ("Input", "keeps state: adapter `input`"),
    ("Select", "keeps state: adapter `select`"),
    ("Spinner", "written by hand as `spinner`"),
    ("DropdownButton", "written by hand as `dropdown_button`"),
    ("DropdownMenuPopover", "part of `dropdown_button`"),
    ("DescriptionList", "written by hand as `description_list`"),
    ("Kbd", "written by hand as `kbd`"),
    ("TitleBar", "belongs to the window"),
    ("WindowBorder", "belongs to the window"),
    ("DialogAction", "Keel draws the buttons of a dialog"),
    ("DialogClose", "Keel draws the buttons of a dialog"),
    ("SidebarToggleButton", "belongs to Keel's sidebar"),
    ("Sidebar", "Keel has the sidebar; a plugin adds pages to it"),
    ("Settings", "Keel has the settings"),
    ("SpeechIndicator", "needs the microphone"),
    ("Scrollable", "style `overflow_scroll` of a box"),
    ("ListSeparatorItem", "part of the list: see `list`"),
];

/// Names the plugin's builders have already.
const RESERVED: &[&str] = &[
    "id",
    "child",
    "children",
    "style",
    "hover",
    "active",
    "new",
    "w",
    "h",
    "size",
    "min_w",
    "min_h",
    "max_w",
    "max_h",
    "p",
    "px",
    "py",
    "pt",
    "pr",
    "pb",
    "pl",
    "m",
    "mx",
    "my",
    "mt",
    "mr",
    "mb",
    "ml",
    "gap",
    "gap_x",
    "gap_y",
    "rounded",
    "border",
    "text_size",
    "bg",
    "text_color",
    "border_color",
    "opacity",
    "flex",
    "flex_1",
    "truncate",
];

/// What a trait adds, so that a component's own method does not repeat it.
const TRAITS: &[(&str, &[&str])] = &[
    ("Disableable", &["disabled"]),
    ("ParentElement", &["extend"]),
    ("Selectable", &["selected"]),
    ("Sizable", &["xsmall", "small", "large"]),
    (
        "ButtonVariants",
        &[
            "primary",
            "secondary",
            "danger",
            "warning",
            "success",
            "info",
            "ghost",
            "link",
        ],
    ),
];

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Component {
    pub name: String,
    /// Below `gpui_component`.
    pub path: String,
    pub ctor: &'static str,
    /// Method names by kind: text, bool, flag, float, count.
    pub props: BTreeMap<&'static str, BTreeSet<String>>,
    pub traits: Vec<&'static str>,
    /// Method, component it takes, and `value` or `make` (a closure).
    pub takes: BTreeSet<(String, String, &'static str)>,
    pub events: BTreeMap<String, &'static str>,
}

#[derive(Default)]
pub struct Found {
    pub components: Vec<Component>,
    /// Components left out, by name.
    pub skipped: BTreeMap<String, String>,
    /// Methods of the listed components that were left out.
    pub methods: Vec<String>,
}

#[derive(Default)]
struct Struct {
    public: bool,
    generic: bool,
    drawn: bool,
}

#[derive(Default)]
struct Source {
    structs: BTreeMap<String, Struct>,
    /// By type: the traits implemented and the public methods.
    traits: BTreeMap<String, BTreeSet<String>>,
    methods: BTreeMap<String, Vec<syn::Signature>>,
    /// Name to the shortest public path below the crate.
    paths: BTreeMap<String, Vec<String>>,
}

pub fn scan(src: &Path) -> Result<Found, String> {
    let mut source = Source::default();
    let exports = read(&mut source, &src.join("lib.rs"), src)?;
    for (name, path) in exports {
        let known = source.paths.entry(name).or_insert_with(|| path.clone());
        if path.len() < known.len() {
            *known = path;
        }
    }
    Ok(components(&source))
}

fn public(visibility: &Visibility) -> bool {
    matches!(visibility, Visibility::Public(_))
}

fn conditional(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| attr.path().is_ident("cfg"))
}

/// Reads one module and returns what it exports, each with the modules to go
/// through to reach it.
fn read(
    source: &mut Source,
    file: &Path,
    folder: &Path,
) -> Result<Vec<(String, Vec<String>)>, String> {
    let text = fs::read_to_string(file).map_err(|error| format!("{}: {error}", file.display()))?;
    let parsed = syn::parse_file(&text).map_err(|error| format!("{}: {error}", file.display()))?;
    items(source, &parsed.items, folder)
}

fn items(
    source: &mut Source,
    list: &[Item],
    folder: &Path,
) -> Result<Vec<(String, Vec<String>)>, String> {
    let mut exports = Vec::new();
    let mut modules: BTreeMap<String, Vec<(String, Vec<String>)>> = BTreeMap::new();
    let mut uses = Vec::new();
    for item in list {
        match item {
            Item::Mod(module) if !conditional(&module.attrs) => {
                let name = module.ident.to_string();
                let inner = folder.join(&name);
                let found = match &module.content {
                    Some((_, list)) => items(source, list, &inner)?,
                    None => {
                        let flat = folder.join(format!("{name}.rs"));
                        let file = if flat.is_file() {
                            flat
                        } else {
                            inner.join("mod.rs")
                        };
                        // Generated or platform modules may not be there.
                        if file.is_file() {
                            read(source, &file, &inner)?
                        } else {
                            Vec::new()
                        }
                    }
                };
                if public(&module.vis) {
                    for (item, path) in &found {
                        let mut through = vec![name.clone()];
                        through.extend(path.iter().cloned());
                        exports.push((item.clone(), through));
                    }
                }
                modules.insert(name, found);
            }
            Item::Use(used) if public(&used.vis) && !conditional(&used.attrs) => {
                uses.push(&used.tree)
            }
            Item::Struct(item) if !conditional(&item.attrs) => {
                let name = item.ident.to_string();
                let entry = source.structs.entry(name.clone()).or_default();
                entry.public = public(&item.vis);
                entry.generic = !item.generics.params.is_empty();
                entry.drawn |= item.attrs.iter().any(|attr| {
                    attr.path().is_ident("derive")
                        && attr.to_token_stream().to_string().contains("IntoElement")
                });
                if public(&item.vis) && !matches!(item.fields, Fields::Unit) {
                    exports.push((name, Vec::new()));
                }
            }
            Item::Impl(block) if !conditional(&block.attrs) => {
                let syn::Type::Path(of) = &*block.self_ty else {
                    continue;
                };
                let Some(of) = of.path.segments.last().map(|s| s.ident.to_string()) else {
                    continue;
                };
                if let Some((path, _)) = &block.trait_ {
                    if let Some(name) = path.segments.last() {
                        let traits = source.traits.entry(of).or_default();
                        traits.insert(name.ident.to_string());
                    }
                    continue;
                }
                for item in &block.items {
                    if let ImplItem::Fn(method) = item
                        && public(&method.vis)
                        && !conditional(&method.attrs)
                        && !method.attrs.iter().any(|a| a.path().is_ident("deprecated"))
                    {
                        let methods = source.methods.entry(of.clone()).or_default();
                        methods.push(method.sig.clone());
                    }
                }
            }
            _ => {}
        }
    }
    for tree in uses {
        reexport(tree, &modules, &mut exports);
    }
    Ok(exports)
}

/// `pub use child::*` and `pub use child::{A, B}` bring names up a level.
fn reexport(
    tree: &UseTree,
    modules: &BTreeMap<String, Vec<(String, Vec<String>)>>,
    exports: &mut Vec<(String, Vec<String>)>,
) {
    let UseTree::Path(path) = tree else { return };
    if path.ident == "self" {
        return reexport(&path.tree, modules, exports);
    }
    let Some(found) = modules.get(&path.ident.to_string()) else {
        return;
    };
    fn take(
        tree: &UseTree,
        found: &[(String, Vec<String>)],
        exports: &mut Vec<(String, Vec<String>)>,
    ) {
        match tree {
            UseTree::Glob(_) => exports.extend(found.iter().cloned()),
            UseTree::Name(name) => {
                if found.iter().any(|(item, _)| name.ident == item) {
                    exports.push((name.ident.to_string(), Vec::new()));
                }
            }
            UseTree::Group(group) => group
                .items
                .iter()
                .for_each(|tree| take(tree, found, exports)),
            _ => {}
        }
    }
    take(&path.tree, found, exports);
}

fn text(tokens: &impl ToTokens) -> String {
    tokens.to_token_stream().to_string().replace(' ', "")
}

/// The type of a parameter, with a generic's bound in its place.
fn parameter(signature: &syn::Signature, ty: &syn::Type) -> String {
    let name = text(ty);
    for generic in &signature.generics.params {
        if let syn::GenericParam::Type(generic) = generic
            && generic.ident == name.as_str()
        {
            let mut bounds = text(&generic.bounds);
            let clause = signature.generics.where_clause.as_ref();
            for predicate in clause.iter().flat_map(|clause| &clause.predicates) {
                if let Some(rest) = text(predicate).strip_prefix(&format!("{name}:")) {
                    bounds.push_str(rest);
                }
            }
            return bounds;
        }
    }
    name
}

/// Parameter types a string satisfies.
const TEXTS: &[&str] = &[
    "implInto<SharedString>",
    "Into<SharedString>",
    "implInto<Text>",
    "implIntoElement",
    "implInto<FieldBuilder>",
];

/// The components `child` or `item` accepts, if it names them.
fn takes(source: &Source, method: &syn::Signature) -> Vec<(String, &'static str)> {
    let mut typed = method.inputs.iter().filter_map(|argument| match argument {
        syn::FnArg::Typed(argument) => Some(parameter(method, &argument.ty)),
        syn::FnArg::Receiver(_) => None,
    });
    let (Some(ty), None) = (typed.next(), typed.next()) else {
        return Vec::new();
    };
    // `F: FnOnce(Item) -> Item` builds the child itself.
    if let Some(rest) = ty.strip_prefix("FnOnce(") {
        let name = rest.split(')').next().unwrap_or_default();
        return vec![(name.to_owned(), "make")];
    }
    // Every type with the library's marker for the parts of a table.
    if ty.starts_with("implChildElement") {
        let parts = source.traits.iter();
        return parts
            .filter(|(_, traits)| traits.contains("ChildElement"))
            .map(|(name, _)| (name.clone(), "value"))
            .collect();
    }
    let name = ty
        .strip_prefix("implInto<")
        .and_then(|rest| rest.strip_suffix('>'))
        .unwrap_or(&ty);
    if source.structs.contains_key(name) {
        vec![(name.to_owned(), "value")]
    } else {
        Vec::new()
    }
}

/// What a handler receives, if it can be sent.
fn payload(ty: &str) -> Option<&'static str> {
    let start = ty.find("Fn(")? + 3;
    let arguments = &ty[start..start + ty[start..].find(')')?];
    // A handler with a result is asked a question; Keel cannot wait for it.
    if ty[start + arguments.len() + 1..].starts_with("->") {
        return None;
    }
    let rest = "&mutWindow,&mutApp";
    let first = arguments.strip_suffix(rest)?.trim_end_matches(',');
    match first {
        "" => Some("unit"),
        "&ClickEvent" | "&gpui::ClickEvent" => Some("click"),
        "&bool" => Some("bool"),
        "&usize" => Some("count"),
        "&SharedString" => Some("text"),
        "&[usize]" => Some("counts"),
        _ => None,
    }
}

fn components(source: &Source) -> Found {
    let mut found = Found::default();
    for (name, item) in &source.structs {
        let implements = |wanted: &str| {
            let traits = source.traits.get(name);
            traits.is_some_and(|traits| traits.contains(wanted))
        };
        if !item.public || !(item.drawn || implements("RenderOnce")) {
            continue;
        }
        if let Some((_, why)) = EXCLUDED.iter().find(|(excluded, _)| excluded == name) {
            found.skipped.insert(name.clone(), (*why).into());
            continue;
        }
        let mut skip = |why: &str| {
            found.skipped.insert(name.clone(), why.into());
        };
        if item.generic {
            skip("generic: needs an adapter");
            continue;
        }
        let Some(path) = source.paths.get(name) else {
            skip("not exported");
            continue;
        };
        let methods = source.methods.get(name).map_or(&[][..], Vec::as_slice);
        let Some(new) = methods.iter().find(|method| method.ident == "new") else {
            skip("no `new`");
            continue;
        };
        let arguments: Vec<String> = new
            .inputs
            .iter()
            .filter_map(|argument| match argument {
                syn::FnArg::Typed(argument) => Some(parameter(new, &argument.ty)),
                syn::FnArg::Receiver(_) => None,
            })
            .collect();
        let ctor = match arguments.as_slice() {
            [] => "none",
            [one] if one.contains("Into<ElementId>") => "id",
            [one] if one.contains("Into<SharedString>") => "text",
            [one] if one.contains("Into<Icon>") => "icon_name",
            [id, text] if id.contains("Into<ElementId>") && text.ends_with("Into<Text>") => {
                "id_text"
            }
            _ if arguments
                .iter()
                .any(|argument| argument.contains("Entity<")) =>
            {
                skip("keeps state: needs an adapter");
                continue;
            }
            _ => {
                skip(&format!("`new` takes ({})", arguments.join(", ")));
                continue;
            }
        };
        let mut component = Component {
            name: name.clone(),
            path: path
                .iter()
                .map(String::as_str)
                .chain([name.as_str()])
                .collect::<Vec<_>>()
                .join("::"),
            ctor,
            ..Component::default()
        };
        let mut taken: BTreeSet<&str> = RESERVED.iter().copied().collect();
        if implements("Styled") {
            component.traits.push("Styled");
        }
        for (of, methods) in TRAITS {
            if implements(of) {
                component.traits.push(of);
                taken.extend(methods.iter());
            }
        }
        for method in methods {
            let mut inputs = method.inputs.iter();
            // Only what builds on the value: `fn name(mut self, ..) -> Self`.
            let builder = matches!(
                inputs.next(),
                Some(syn::FnArg::Receiver(receiver)) if text(receiver).ends_with("self")
                    && !text(receiver).starts_with('&')
            ) && text(&method.output) == "->Self";
            if !builder {
                continue;
            }
            let method_name = method.ident.to_string();
            if matches!(method_name.as_str(), "child" | "item") {
                let takes = takes(source, method);
                if !takes.is_empty() {
                    for (kind, how) in takes {
                        component.takes.insert((method_name.clone(), kind, how));
                    }
                    continue;
                }
            }
            let mut left_out = |why: &str| {
                found.methods.push(format!("{name}.{method_name}: {why}"));
            };
            if taken.contains(method_name.as_str()) {
                left_out("the name is taken by a trait or a style");
                continue;
            }
            let arguments: Vec<String> = inputs
                .filter_map(|argument| match argument {
                    syn::FnArg::Typed(argument) => Some(parameter(method, &argument.ty)),
                    syn::FnArg::Receiver(_) => None,
                })
                .collect();
            let kind = match arguments.as_slice() {
                [] => "flag",
                [one] if one == "bool" => "bool",
                [one] if one == "f32" => "float",
                [one] if one == "usize" => "count",
                [one] if TEXTS.contains(&one.as_str()) => "text",
                [one] if one.ends_with("Into<Icon>") => "icon",
                [one] if one == "Option<usize>" => "some_count",
                [one] if method_name.starts_with("on_") => {
                    match payload(one) {
                        Some(payload) => {
                            component.events.insert(method_name.clone(), payload);
                        }
                        None => left_out(&format!("handler {one}")),
                    }
                    continue;
                }
                _ => {
                    left_out(&format!("takes ({})", arguments.join(", ")));
                    continue;
                }
            };
            component.props.entry(kind).or_default().insert(method_name);
        }
        found.components.push(component);
    }
    // Only children that are listed themselves can be given.
    let listed: BTreeSet<String> = found.components.iter().map(|c| c.name.clone()).collect();
    for component in &mut found.components {
        component.takes.retain(|(_, kind, _)| listed.contains(kind));
    }
    found.components.retain(|component| {
        let parent = component.traits.contains(&"ParentElement");
        let methods = source.methods.get(&component.name).into_iter().flatten();
        let typed = methods
            .map(|method| method.ident.to_string())
            .any(|name| matches!(name.as_str(), "child" | "children" | "item" | "items"));
        let kept = parent || !typed || !component.takes.is_empty();
        if !kept {
            found.skipped.insert(
                component.name.clone(),
                "takes children of its own types: needs an adapter".into(),
            );
        }
        kept
    });
    found
}

/// `ButtonGroup` is built by `button_group`.
fn snake(name: &str) -> String {
    let mut out = String::new();
    for (at, c) in name.chars().enumerate() {
        if c.is_uppercase() && at > 0 {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    out
}

pub fn list(components: &[Component], version: &str) -> String {
    let mut out = format!(
        "// The components a plugin can use, of gpui-component {version}.\n\
         // Written by `keel-ui-codegen`; do not edit.\n\n\
         #[macro_export]\n\
         macro_rules! for_each_component {{\n    \
         ($callback:ident) => {{\n        \
         $callback! {{\n"
    );
    for component in components {
        let _ = writeln!(
            out,
            "            {}: {} @ {} ({}) {{",
            snake(&component.name),
            component.name,
            component.path,
            component.ctor
        );
        for kind in [
            "text",
            "bool",
            "flag",
            "float",
            "count",
            "some_count",
            "icon",
        ] {
            let names = component.props.get(kind).into_iter().flatten();
            let names: Vec<&str> = names.map(String::as_str).collect();
            let _ = writeln!(out, "                {kind}: [{}],", names.join(" "));
        }
        let takes: Vec<String> = component
            .takes
            .iter()
            .map(|(method, kind, how)| format!("{method} {} {how}", snake(kind)))
            .collect();
        let _ = writeln!(out, "                takes: [{}],", takes.join(" "));
        let _ = writeln!(
            out,
            "                traits: [{}],",
            component.traits.join(" ")
        );
        let events: Vec<String> = component
            .events
            .iter()
            .map(|(name, payload)| format!("{name}: {payload}"))
            .collect();
        let _ = writeln!(out, "                events: [{}],", events.join(" "));
        out.push_str("            }\n");
    }
    out.push_str("        }\n    };\n}\n");
    out
}

/// One line per property: `component.property kind promise`.
pub fn properties(components: &[Component]) -> String {
    let mut lines = BTreeSet::new();
    for component in components {
        let name = snake(&component.name);
        let promise = if STABLE.contains(&component.name.as_str()) {
            "stable"
        } else {
            "experimental"
        };
        let mut add = |property: &str, kind: &str| {
            lines.insert(format!("{name}.{property} {kind} {promise}"));
        };
        add("new", component.ctor);
        for (kind, names) in &component.props {
            names.iter().for_each(|property| add(property, kind));
        }
        component.traits.iter().for_each(|of| add(of, "trait"));
        for (_, kind, _) in &component.takes {
            add(&snake(kind), "child");
        }
        for (event, payload) in &component.events {
            add(event, payload);
        }
    }
    lines.into_iter().map(|line| line + "\n").collect()
}

/// Stable lines of `before` that `after` does not have.
pub fn broken(before: &str, after: &str) -> Vec<String> {
    let after: BTreeSet<&str> = after.lines().collect();
    before
        .lines()
        .filter(|line| line.ends_with(" stable") && !after.contains(line))
        .map(str::to_owned)
        .collect()
}

pub fn report(found: &Found, version: &str) -> String {
    let mut out = format!("What of gpui-component {version} a plugin cannot use.\n\nComponents\n");
    for (name, why) in &found.skipped {
        let _ = writeln!(out, "  {name}: {why}");
    }
    out.push_str("\nMethods of the listed components\n");
    for method in &found.methods {
        let _ = writeln!(out, "  {method}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Found {
        let dir = std::env::temp_dir().join(format!("keel codegen {}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("lib.rs"), "pub mod button;").unwrap();
        fs::write(
            dir.join("button.rs"),
            r#"
            #[derive(IntoElement)]
            pub struct Button { id: u8 }
            impl Styled for Button {}
            impl Disableable for Button {}
            impl Button {
                pub fn new(id: impl Into<ElementId>) -> Self { todo!() }
                pub fn label(mut self, label: impl Into<SharedString>) -> Self { self }
                pub fn compact(mut self) -> Self { self }
                pub fn disabled(mut self, on: bool) -> Self { self }
                pub fn track_focus(mut self, handle: &FocusHandle) -> Self { self }
                pub fn on_click<F>(self, f: F) -> Self
                where F: Fn(&bool, &mut Window, &mut App) + 'static { self }
                pub fn on_close(self, f: impl Fn(&ClickEvent, &mut Window, &mut App) -> bool) -> Self { self }
                pub fn is_link(&self) -> bool { false }
            }
            #[derive(IntoElement)]
            pub struct Grid<D> { d: D }
            "#,
        )
        .unwrap();
        let found = scan(&dir).unwrap();
        fs::remove_dir_all(dir).unwrap();
        found
    }

    #[test]
    fn takes_what_json_can_say_and_reports_the_rest() {
        let found = sample();
        let [button] = found.components.as_slice() else {
            panic!("{:?}", found.components);
        };
        assert_eq!(
            (button.path.as_str(), button.ctor),
            ("button::Button", "id")
        );
        assert_eq!(button.traits, ["Styled", "Disableable"]);
        assert!(button.props["text"].contains("label"));
        assert!(button.props["flag"].contains("compact"));
        assert_eq!(button.events["on_click"], "bool");
        assert_eq!(found.skipped["Grid"], "generic: needs an adapter");
        let methods = found.methods.join("\n");
        for name in ["disabled", "track_focus", "on_close"] {
            assert!(methods.contains(&format!("Button.{name}:")), "{methods}");
        }
    }

    #[test]
    fn fails_only_for_stable_properties_that_are_gone() {
        let before = "button.label text stable\ntag.x flag experimental\n";
        assert_eq!(broken(before, ""), ["button.label text stable"]);
        assert!(broken(before, before).is_empty());
    }
}
