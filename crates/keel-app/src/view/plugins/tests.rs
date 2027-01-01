//! A real plugin process, run by the app: this test binary started again, as
//! the example plugin of the SDK.

#![cfg_attr(
    not(unix),
    allow(
        dead_code,
        unused_imports,
        reason = "the tests that use them need a unix shell"
    )
)]

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext, WindowOptions};
use keel_git::Git;
use keel_plugin_protocol::Task as PluginTask;
use keel_plugin_protocol::{
    Command, Content, DIALOG, Entry, Field, FieldKind, FromPlugin, Level, Node, Page, Patch,
    Section, SectionContent, ToPlugin, VERSION,
};
use keel_plugin_protocol::{Secret, SecretOp};
use serde_json::{Value, json};

use super::contents::MAX_LISTED;
use super::demo;
use super::menus::Choose;
use super::surface::SurfaceEvent;
use crate::config::{Config, PluginEntry, PluginSource, Tab};
use crate::plugin::Output;
use crate::secrets::{MemoryVault, Secrets};
use crate::view::tests::{isolation, remove_when_idle, wait};
use crate::view::{Keel, Setup};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

const AS_PLUGIN: &str = "view::plugins::tests::as_plugin";

/// Does nothing unless the tests below start it.
#[test]
fn as_plugin() {
    if let Some(role) = std::env::var_os("KEEL_TEST_PLUGIN") {
        // The harness's own line is not finished yet.
        println!();
        if role == "hostile" {
            hostile(&mut std::io::stdout().lock());
        } else {
            demo::main().unwrap();
        }
        std::process::exit(0);
    }
}

/// Does what a broken or ill-meaning plugin might, and at last enough of it
/// that Keel gives up on it. It never reads what it is told.
fn hostile(out: &mut impl std::io::Write) {
    let mut say = |line: &[u8]| {
        // Keel may have stopped listening.
        if out
            .write_all(line)
            .and_then(|()| out.write_all(b"\n"))
            .is_err()
        {
            std::process::exit(0);
        }
    };
    let message = |message: &FromPlugin| serde_json::to_vec(message).unwrap();
    let pages = (0..50).map(|at| Page::new(format!("p{at}"), "P"));
    let register = registering(pages.collect(), Vec::new(), Vec::new(), Vec::new());
    let notify = message(&FromPlugin::Notify {
        level: Level::Info,
        text: "flood".into(),
    });
    say(&notify);
    say(b"not json");
    say(br#"{"type":"register","protocol":0}"#);
    say(&[0xff, 0xfe, 0x00]);
    say(&message(&register));
    for at in 0..100 {
        say(&notify);
        let task = PluginTask::new(format!("t{at}"), "T");
        say(&message(&FromPlugin::Task(task)));
    }
    let deep = "[".repeat(100_000);
    say(deep.as_bytes());
    say(&vec![b'a'; keel_plugin_protocol::MAX_LINE + 1]);
    say(&notify);
    for _ in 0..1000 {
        say(b"garbage");
    }
}

/// A program of the platform's own kind: a batch file or a shell script.
fn program(root: &std::path::Path, name: &str, unix: &str, windows: &str) -> std::path::PathBuf {
    if cfg!(windows) {
        let path = root.join(format!("{name}.cmd"));
        std::fs::write(&path, windows.replace('\n', "\r\n")).unwrap();
        path
    } else {
        let path = root.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{unix}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }
}

/// A plugin that says these lines and ends when its input does. They must be
/// free of what `cmd` reads as its own, such as `&`, `|` and `%`.
fn saying(root: &std::path::Path, name: &str, lines: &[&str]) -> std::path::PathBuf {
    let unix: String = lines
        .iter()
        .map(|line| format!("echo '{line}'\n"))
        .collect();
    let windows: String = lines.iter().map(|line| format!("@echo {line}\n")).collect();
    program(
        root,
        name,
        &format!("{unix}cat > /dev/null"),
        &format!("{windows}@more > nul\n"),
    )
}

/// A program that runs this test binary as the plugin.
fn launcher(root: &std::path::Path) -> std::path::PathBuf {
    let binary = std::env::current_exe().unwrap();
    let run = format!("\"{}\" {AS_PLUGIN} --exact --nocapture", binary.display());
    program(root, "plugin", &format!("exec {run}"), &format!("@{run}\n"))
}

#[gpui_kit::test]
async fn survives_a_hostile_plugin_and_gives_up_on_it(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("keel plugin hostile {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let program = launcher(&root);
    let (_, view) = open(cx, root.join("config.toml")).await;
    wait(cx, &view, |keel| keel.setup.is_some());
    view.update(cx, |keel, cx| {
        keel.setup.as_mut().unwrap().env = vec![("KEEL_TEST_PLUGIN".into(), "hostile".into())];
        keel.config.plugins.push(PluginEntry {
            id: "h".into(),
            program,
            enabled: true,
            secrets: Vec::new(),
            source: None,
        });
        keel.start_plugin("h", cx);
    });
    // A flood is read in slices, with a pause between them that is a timer.
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while view.read_with(cx, |keel, _| keel.host.loaded["h"].process.is_some()) {
        assert!(
            std::time::Instant::now() < deadline,
            "Keel is still listening"
        );
        cx.executor().advance_clock(Duration::from_millis(1));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(1));
    }
    view.read_with(cx, |keel, _| {
        let loaded = &keel.host.loaded["h"];
        let broken: String = rust_i18n::t!("plugin_broken").into();
        assert_eq!(loaded.error.as_deref(), Some(&*broken));
        assert_eq!(loaded.pages.len(), 50);
        assert!(keel.plugin_tasks().is_empty());
    });
    remove_when_idle(cx, &root);
}

async fn open(
    cx: &mut TestAppContext,
    config: std::path::PathBuf,
) -> (AnyWindowHandle, Entity<Keel>) {
    cx.update(gpui_kit::init);
    cx.update(|cx| {
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            let load = || {
                let git = Git::new(isolation(), None);
                let version = git.version();
                Setup {
                    git,
                    env_read: true,
                    secrets: Arc::new(Secrets::new(Arc::new(MemoryVault::default()))),
                    env: vec![("KEEL_TEST_PLUGIN".into(), "1".into())],
                    version,
                }
            };
            cx.new(|cx| Keel::new(Some(config), load, window, cx))
        })
    })
    .await
    .unwrap()
}

fn find<'a>(node: &'a Node, id: &str) -> Option<&'a Node> {
    if node.id == id {
        return Some(node);
    }
    node.children.iter().find_map(|child| find(child, id))
}

/// A property of an element on a page, or in the dialog.
fn property(keel: &Keel, cx: &gpui_kit::App, surface: &str, id: &str, name: &str) -> Option<Value> {
    let loaded = keel.host.loaded.get("demo")?;
    let shown = if surface == DIALOG {
        &loaded.dialog.as_ref()?.surface
    } else {
        loaded.surfaces.get(surface)?
    };
    find(shown.0.read(cx).tree()?, id)?.props.get(name).cloned()
}

#[gpui_kit::test]
async fn runs_a_plugin_with_a_page_a_dialog_and_stored_data(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("keel plugin ui {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let program = launcher(&root);
    let config = root.join("config.toml");
    let tab = Tab::Plugin {
        plugin: "demo".into(),
        page: "notes".into(),
    };
    let saved = Config {
        plugins: vec![PluginEntry {
            id: "demo".into(),
            program,
            enabled: true,
            secrets: Vec::new(),
            source: None,
        }],
        tabs: vec![tab.clone()],
        ..Default::default()
    };
    saved.save(&config).unwrap();
    let (window, view) = open(cx, config).await;
    let frame = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
    };

    wait(cx, &view, |keel| {
        keel.plugin_title("demo", "notes") == "Notes"
    });
    assert_eq!(view.read_with(cx, |keel, _| keel.tabs.clone()), [tab]);
    frame(cx);
    let shows = |cx: &mut TestAppContext, surface: &str, id: &str, name: &str, wanted: Value| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(1));
            cx.run_until_parked();
            let found = cx.update(|cx| property(view.read(cx), cx, surface, id, name));
            if found.as_ref() == Some(&wanted) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{id}.{name}: {found:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        frame(cx);
    };
    shows(cx, "notes", "notes", "rows", json!([]));

    // What an element reports, as if it had been used.
    let used =
        |cx: &mut TestAppContext, surface: &str, node: &str, name: &'static str, value: Value| {
            view.update(cx, |keel, cx| {
                let loaded = &keel.host.loaded["demo"];
                let shown = if surface == DIALOG {
                    &loaded.dialog.as_ref().unwrap().surface
                } else {
                    &loaded.surfaces[surface]
                };
                let node = node.to_owned();
                shown
                    .0
                    .update(cx, |_, cx| cx.emit(SurfaceEvent { node, name, value }));
            });
            cx.run_until_parked();
        };
    let open_dialog = |keel: &Keel| keel.host.loaded["demo"].dialog.is_some();

    used(cx, "notes", "add", "on_click", Value::Null);
    wait(cx, &view, open_dialog);
    frame(cx);
    // Confirmed without a name: it stays and says why.
    view.update(cx, |keel, cx| keel.confirm_plugin_dialog("demo", cx));
    wait(cx, &view, |keel| {
        keel.host.loaded["demo"]
            .dialog
            .as_ref()
            .is_some_and(|d| !d.waiting)
    });
    frame(cx);
    used(cx, DIALOG, "name", "on_change", "milk".into());
    used(cx, DIALOG, "color", "on_change", "red".into());
    view.update(cx, |keel, cx| keel.confirm_plugin_dialog("demo", cx));
    wait(cx, &view, |keel| !open_dialog(keel));
    shows(
        cx,
        "notes",
        "notes",
        "rows",
        json!([{"key": "milk", "cells": ["milk", "red"]}]),
    );
    let data = root.join("plugins/demo.json");
    // Written a moment after it asks, so that a plugin cannot keep the disk busy.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !data.exists() {
        assert!(std::time::Instant::now() < deadline, "not saved");
        // The test clock only moves when told to.
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(
        serde_json::from_slice::<Value>(&std::fs::read(&data).unwrap()).unwrap(),
        json!([["milk", "red"]])
    );

    // Closed here without asking the plugin, and it does not come back.
    used(cx, "notes", "add", "on_click", Value::Null);
    wait(cx, &view, open_dialog);
    frame(cx);
    view.update(cx, |keel, cx| keel.cancel_plugin_dialog("demo", cx));
    used(cx, "notes", "notes", "on_select", json!(["milk"]));
    shows(cx, "notes", "remove", "disabled", json!(false));
    assert!(!view.read_with(cx, |keel, _| open_dialog(keel)));

    // Progress from a thread of the plugin arrives on its own.
    used(cx, "notes", "work", "on_click", Value::Null);
    shows(
        cx,
        "notes",
        "log",
        "lines",
        json!(
            (1..=5)
                .map(|n| format!("step {n} of 5 done"))
                .collect::<Vec<_>>()
        ),
    );

    let commands = view.read_with(cx, |keel, _| keel.plugin_commands());
    assert_eq!(commands.len(), 1);
    // Its keys, pressed in Keel's window.
    frame(cx);
    cx.update_window(window, |_, window, cx| {
        window.press("secondary-shift-u", cx)
    })
    .unwrap();
    let mut log: Vec<String> = (1..=5).map(|n| format!("step {n} of 5 done")).collect();
    log.push("1 notes".into());
    shows(cx, "notes", "log", "lines", json!(log));

    // From the menu bar: the command, and the page after its tab was closed.
    let choose = |cx: &mut TestAppContext, id: &str, page: bool| {
        let choice = Choose {
            plugin: "demo".into(),
            id: id.into(),
            page,
        };
        cx.update(|cx| cx.dispatch_action(&choice));
        frame(cx);
    };
    // The menu bar lists the plugin with what it adds.
    cx.update(|cx| {
        let menus = gpui_kit::component::GlobalState::global(cx).app_menus();
        let named: Vec<_> = menus.iter().map(|menu| menu.name.to_string()).collect();
        // Only macOS has a menu named after the app.
        let app = if cfg!(target_os = "macos") {
            "Keel"
        } else {
            "File"
        };
        assert_eq!(named, [app, "Plugins"]);
    });
    choose(cx, "count", false);
    log.push("1 notes".into());
    shows(cx, "notes", "log", "lines", json!(log));
    view.update(cx, |keel, _| keel.tabs.clear());
    choose(cx, "notes", true);
    wait(cx, &view, |keel| keel.tabs.len() == 1);

    // Every builder of the SDK names what Keel knows.
    choose(cx, "gallery", true);
    wait(cx, &view, |keel| {
        let surface = keel.host.loaded["demo"].surfaces.get("gallery");
        surface.is_some()
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let gallery = loop {
        cx.run_until_parked();
        let tree = view.read_with(cx, |keel, cx| {
            keel.host.loaded["demo"].surfaces["gallery"]
                .0
                .read(cx)
                .tree()
                .cloned()
        });
        if let Some(tree) = tree {
            break tree;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    check(&gallery);
    frame(cx);
    frame(cx);
    // What is chosen comes back from the plugin.
    used(cx, "gallery", "radios", "on_click", json!(0));
    shows(cx, "gallery", "radios", "selected_index", json!(0));
    used(cx, "gallery", "tabs", "on_click", json!(1));
    shows(cx, "gallery", "tabs", "selected_index", json!(1));
    used(cx, "gallery", "accordion", "on_toggle_click", json!([0]));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        cx.run_until_parked();
        let open = view.read_with(cx, |keel, cx| {
            let tree = keel.host.loaded["demo"].surfaces["gallery"]
                .0
                .read(cx)
                .tree();
            let item = find(tree?, "accordion")?.children.first()?;
            item.props.get("open").cloned()
        });
        if open == Some(json!(true)) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "open: {open:?}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    choose(cx, "notes", true);
    // Started again, it has its data back.
    view.update(cx, |keel, cx| keel.start_plugin("demo", cx));
    wait(cx, &view, |keel| {
        keel.plugin_title("demo", "notes") == "Notes"
    });
    frame(cx);
    shows(
        cx,
        "notes",
        "notes",
        "rows",
        json!([{"key": "milk", "cells": ["milk", "red"]}]),
    );
    // Files dropped on the plugin are its own: Keel adds no repository.
    let repositories = view.read_with(cx, |keel, _| keel.config.repos.len());
    let dropped = root.join("dropped");
    std::fs::create_dir(&dropped).unwrap();
    frame(cx);
    let position = cx
        .update_window(window, |_, window, _| {
            window.find("trash").bounds().center()
        })
        .unwrap();
    let paths = gpui_kit::ExternalPaths(vec![dropped.clone()].into());
    let steps: [gpui_kit::PlatformInput; 4] = [
        // After a key press gpui hovers nothing until the pointer moves.
        gpui_kit::InputEvent::to_platform_input(gpui_kit::MouseMoveEvent {
            position,
            ..Default::default()
        }),
        gpui_kit::InputEvent::to_platform_input(gpui_kit::FileDropEvent::Entered {
            position,
            paths,
        }),
        gpui_kit::InputEvent::to_platform_input(gpui_kit::FileDropEvent::Pending { position }),
        gpui_kit::InputEvent::to_platform_input(gpui_kit::FileDropEvent::Submit { position }),
    ];
    for step in steps {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.dispatch_event(step, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }
    shows(
        cx,
        "notes",
        "log",
        "lines",
        json!([dropped.to_string_lossy()]),
    );
    assert_eq!(
        view.read_with(cx, |keel, _| keel.config.repos.len()),
        repositories
    );
    // What a text field already uses is not to be had.
    cx.update(|cx| {
        assert!(crate::view::plugins::menus::unusable("secondary-c", cx).is_some());
        assert!(crate::view::plugins::menus::unusable("secondary-shift-u", cx).is_none());
    });

    view.update(cx, |keel, _| keel.stop_plugins_now());
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn refuses_another_major_version_and_reports_what_is_wrong(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("keel plugin bad {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let entry = |id: &str, program: std::path::PathBuf| PluginEntry {
        id: id.into(),
        program,
        enabled: true,
        secrets: Vec::new(),
        source: None,
    };
    let newer = r#"{"type":"register","protocol":"2.0","name":"Newer"}"#;
    let crash = program(
        &root,
        "crash",
        "echo 'it broke' >&2; exit 3",
        "@echo it broke 1>&2\n@exit /b 3\n",
    );
    let saved = Config {
        plugins: vec![
            entry("newer", saying(&root, "newer", &[newer])),
            entry("noise", saying(&root, "noise", &["hello"])),
            entry("crash", crash),
            entry("missing", root.join("missing")),
        ],
        ..Default::default()
    };
    let config = root.join("config.toml");
    saved.save(&config).unwrap();
    let (_, view) = open(cx, config).await;
    let error = |keel: &Keel, id: &str| {
        let loaded = keel.host.loaded.get(id);
        loaded.and_then(|l| l.error.clone()).unwrap_or_default()
    };
    wait(cx, &view, |keel| {
        error(keel, "newer").contains("2.0")
            && !error(keel, "noise").is_empty()
            && error(keel, "crash").contains("it broke")
            && !error(keel, "missing").is_empty()
    });
    view.read_with(cx, |keel, _| {
        assert!(keel.host.loaded["newer"].process.is_none());
        assert!(keel.plugin_commands().is_empty());
    });
    view.update(cx, |keel, _| keel.stop_plugins_now());
    remove_when_idle(cx, &root);
}

/// A plugin that runs servers: its pages are listed by section with a dot, it
/// says what it runs, and Keel asks before quitting and before a pull.
#[gpui_kit::test]
async fn lists_pages_by_section_and_asks_before_quitting(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("keel plugin busy {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let program = saying(
        &root,
        "servers",
        &[
            r#"{"type":"register","protocol":"0.2","name":"Servers","sections":[{"id":"net","title":".NET","icon":"square-terminal"}],"pages":[{"id":"plain","title":"Plain"}]}"#,
            r#"{"type":"update","sections":{"net":{"entries":[{"id":"s:a","title":"A","tone":"good","detail":":5000","action":{"icon":"square","label":"Stop","command":"stop:a"}}]}}}"#,
            r#"{"type":"busy","count":1,"paths":["/r/a/a.csproj"],"message":"1 server runs"}"#,
            r#"{"type":"open_url","url":"file:///etc/passwd"}"#,
        ],
    );
    let config = root.join("config.toml");
    let saved = Config {
        plugins: vec![PluginEntry {
            id: "servers".into(),
            program,
            enabled: true,
            secrets: Vec::new(),
            source: None,
        }],
        ..Default::default()
    };
    saved.save(&config).unwrap();
    let (_, view) = open(cx, config).await;
    wait(cx, &view, |keel| keel.busy_plugins() == 1);
    view.read_with(cx, |keel, _| {
        let (plain, sections) = keel.plugin_sidebar();
        assert_eq!(plain.len(), 1);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].name, ".NET");
        assert_eq!(sections[0].icon.as_deref(), Some("square-terminal"));
        assert_eq!(keel.busy_messages(), ["1 server runs"]);
        let (item, _) = &sections[0].pages[0];
        assert_eq!(
            (item.detail.as_deref(), sections[0].plugin.as_str()),
            (Some(":5000"), "servers")
        );
        assert_eq!(
            keel.plugin_tone("servers", "s:a"),
            Some(crate::view::style::Tone::Good)
        );
        assert_eq!(keel.plugin_tone("servers", "plain"), None);
        assert_eq!(
            keel.busy_plugin_paths(),
            [std::path::PathBuf::from("/r/a/a.csproj")]
        );
    });
    // Quitting asks, as something runs.
    let allowed = view.update(cx, |keel, cx| keel.may_close(cx));
    assert!(!allowed);
    assert!(view.read_with(cx, |keel, _| keel.quit_asked));
    view.update(cx, |keel, _| keel.stop_plugins_now());
    remove_when_idle(cx, &root);
}

/// The SDK writes styles without GPUI, so it is held to what GPUI writes.
#[test]
fn the_sdk_writes_styles_as_gpui_does() {
    use gpui_kit::{FontWeight, Refineable as _, StyleRefinement, Styled as _, div};
    use keel_plugin_sdk as sdk;
    use keel_plugin_sdk::Styled as _;

    let mut theirs = div()
        .flex()
        .flex_col()
        .flex_wrap()
        .flex_1()
        .items_center()
        .justify_between()
        .gap_2()
        .p(gpui_kit::px(8.))
        .m_auto()
        .w(gpui_kit::relative(0.5))
        .h_full()
        .min_w_0()
        .max_h(gpui_kit::rems(3.))
        .bg(gpui_kit::rgb(0xff0000))
        .text_color(gpui_kit::rgb(0x00ff00))
        .border_1()
        .border_color(gpui_kit::rgb(0x0000ff))
        .rounded(gpui_kit::px(4.))
        .text_size(gpui_kit::px(12.))
        .font_weight(FontWeight::BOLD)
        .opacity(0.5)
        .cursor_pointer()
        .truncate();
    let ours = sdk::StyleOf::default()
        .flex()
        .flex_col()
        .flex_wrap()
        .flex_1()
        .items_center()
        .justify_between()
        .gap(sdk::rems(0.5))
        .p(sdk::px(8.))
        .m(sdk::Length::Auto)
        .w(sdk::relative(0.5))
        .h_full()
        .min_w_0()
        .max_h(sdk::rems(3.))
        .bg(sdk::rgb(0xff0000))
        .text_color(sdk::rgb(0x00ff00))
        .border(sdk::px(1.))
        .border_color(sdk::rgb(0x0000ff))
        .rounded(sdk::px(4.))
        .text_size(sdk::px(12.))
        .font_bold()
        .opacity(0.5)
        .cursor_pointer()
        .truncate();
    assert_eq!(
        Value::Object(ours.0.clone()),
        serde_json::to_value(theirs.style()).unwrap()
    );
    // And what Keel reads back is the same style.
    let mut read = StyleRefinement::default();
    read.refine(&super::surface::style(&ours.0));
    assert_eq!(&read, theirs.style());

    // One bad value does not lose the rest.
    let map = json!({"opacity": 0.5, "display": "NoSuch"});
    let style = super::surface::style(map.as_object().unwrap());
    assert_eq!(style.opacity, Some(0.5));
}

macro_rules! names {
    ($($function:ident: $name:ident @ $($path:ident)::+ ($ctor:ident) {
        text: [$($text:ident)*],
        bool: [$($bool:ident)*],
        flag: [$($flag:ident)*],
        float: [$($float:ident)*],
        count: [$($count:ident)*],
        some_count: [$($some:ident)*],
        icon: [$($icon:ident)*],
        takes: [$($add:ident $kind:ident $how:ident)*],
        $($rest:tt)*
    })*) => {
        /// Each component with its text, on/off, decimal and whole properties.
        const COMPONENTS: &[Component] = &[$((
            stringify!($function),
            &[$(stringify!($text),)* $(stringify!($icon)),*],
            &[$(stringify!($bool),)* $(stringify!($flag)),*],
            &[$(stringify!($float)),*],
            &[$(stringify!($count),)* $(stringify!($some)),*],
            &[$(stringify!($kind)),*],
        )),*];
    };
}
/// Name, text, on/off, decimal and whole properties, and the children it takes.
type Component = (
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
    &'static [&'static str],
    &'static [&'static str],
    &'static [&'static str],
);
keel_plugin_protocol::for_each_component!(names);

/// Every component the generator listed, with no child and several, and every
/// property at odd values.
#[gpui_kit::test]
async fn draws_every_component(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (window, surface) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| super::surface::Surface::default())
            })
        })
        .await
        .unwrap();
    let spoken = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let into = spoken.clone();
    cx.update(|cx| {
        cx.subscribe(&surface, move |_, event: &SurfaceEvent, _| {
            into.borrow_mut().push(event.clone());
        })
        .detach();
    });
    let written = [
        "number_input",
        "textarea",
        "editor",
        "slider",
        "color_picker",
        "date_picker",
        "calendar",
        "otp_input",
        "combobox",
        "list",
        "tree",
        "diff",
        "carousel",
        "dropdown_button",
        "popover",
        "description_list",
        "kbd",
        "color_select",
        "time_field",
        "message_scroller",
        "questionnaire",
        "div",
        "v_flex",
        "h_flex",
        "panel",
        "icon_button",
        "action_bar",
        "spacer",
        "text",
        "spinner",
        "divider",
        "log",
        "input",
        "select",
        "table",
        "unknown",
    ];
    let written: [Component; 36] =
        written.map(|kind| (kind, &[][..], &[][..], &[][..], &[][..], &[][..]));
    for &(kind, texts, switches, floats, counts, takes) in COMPONENTS.iter().chain(&written) {
        // Shown in the test's output if a component panics.
        println!("{kind}");
        for (round, (children, count, float, on)) in [
            (1, None, None, false),
            (0, Some(0u64), Some(-1e9), true),
            (1, Some(1), Some(0.), false),
            (3, Some(1_000_000), Some(1e9), true),
        ]
        .into_iter()
        .enumerate()
        {
            let mut node = Node {
                id: format!("{kind} {round}"),
                kind: kind.into(),
                children: (0..children)
                    .map(|at| Node {
                        id: format!("leaf {at}"),
                        kind: "text".into(),
                        ..Node::default()
                    })
                    .collect(),
                events: vec!["on_click".into()],
                ..Node::default()
            };
            // Also every type of child it names.
            if children > 0 {
                node.children.extend(takes.iter().map(|kind| Node {
                    id: format!("child {kind}"),
                    kind: (*kind).into(),
                    ..Node::default()
                }));
            }
            node.props = json!({
                "text": "a", "label": "b", "options": ["x"], "selected": "x",
                "columns": ["c"], "rows": [{"key": "k", "cells": ["v", "more"]}],
                "selectable": on, "lines": ["l"], "value": "v",
            })
            .as_object()
            .unwrap()
            .clone();
            let props = &mut node.props;
            let odd = json!({
                "items": [{"key": "k", "title": "t", "label": "l", "value": "v",
                    "expanded": on, "children": [{"key": "c"}]}],
                "patch": if on { "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n" } else { "no patch" },
                "keys": "cmd-k", "language": "rust", "searchable": on,
                "questions": [{"key": "q", "title": "t", "required": on, "multiple": on,
                    "text": on, "choices": [{"key": "a", "title": "A"}]},
                    {"key": if on { "q" } else { "r" }, "title": "t"}],
            });
            props.extend(odd.as_object().unwrap().clone());
            if let Some(float) = float {
                // Also a lower bound above the upper one, and no step.
                props.insert("min".into(), float.into());
                props.insert("max".into(), (-float).into());
                props.insert("step".into(), 0.into());
            }
            if let Some(count) = count {
                props.insert("length".into(), count.into());
                if kind == "textarea" {
                    props.insert("rows".into(), count.into());
                }
            }
            props.extend(texts.iter().map(|name| ((*name).into(), "".into())));
            props.extend(switches.iter().map(|name| ((*name).into(), on.into())));
            if let Some(float) = float {
                props.extend(floats.iter().map(|name| ((*name).into(), float.into())));
            }
            if let Some(count) = count {
                props.extend(counts.iter().map(|name| ((*name).into(), count.into())));
            }
            surface.update(cx, |surface, cx| surface.set_tree(node, cx).unwrap());
            cx.update_window(window, |_, window, cx| window.render_frame(cx))
                .unwrap();
            cx.run_until_parked();
            // Nothing was done to it, so it has nothing to say.
            let said: Vec<_> = spoken.borrow_mut().drain(..).collect();
            assert!(said.is_empty(), "{kind}: {said:?}");
        }
    }
}

/// An old plugin's properties must still mean something here, not only parse.
#[test]
fn old_messages_name_only_properties_that_exist() {
    let messages = include_str!("../../../../keel-plugin-protocol/tests/0.2-from-plugin.jsonl");
    for line in messages.lines() {
        match serde_json::from_str(line).expect(line) {
            FromPlugin::View { tree, .. } => check(&tree),
            FromPlugin::Patch { patches, .. } => patches.iter().for_each(|patch| match patch {
                Patch::Update { node } | Patch::Replace { node, .. } => check(node),
            }),
            _ => {}
        }
    }
}

/// Fails if the tree names a component or property this Keel does not know.
fn check(node: &Node) {
    let known: Vec<&str> = match node.kind.as_str() {
        "div" | "v_flex" | "h_flex" | "spinner" | "divider" | "spacer" => Vec::new(),
        "action_bar" => vec!["size"],
        "panel" => vec!["flat"],
        "icon_button" => vec!["icon", "label", "text", "variant", "disabled", "selected"],
        "text" => vec!["text"],
        "log" => vec!["lines"],
        "input" => vec!["value", "placeholder", "masked", "prefix"],
        "select" => vec!["options", "selected", "label"],
        "table" => vec!["columns", "rows", "selectable", "selected", "draggable"],
        "number_input" => vec!["value", "placeholder", "min", "max", "step"],
        "textarea" => vec!["value", "placeholder", "rows"],
        "editor" => vec!["value", "language"],
        "slider" => vec!["value", "min", "max", "step"],
        "color_picker" | "color_select" | "date_picker" | "calendar" | "time_field" => {
            vec!["value"]
        }
        "message_scroller" => Vec::new(),
        "questionnaire" => vec!["questions"],
        "otp_input" => vec!["value", "length", "masked"],
        "combobox" => vec!["options", "selected"],
        "list" => vec!["items", "searchable"],
        "tree" => vec!["items"],
        "diff" => vec!["patch"],
        "carousel" => Vec::new(),
        "dropdown_button" => vec!["label", "variant"],
        "popover" => vec!["label"],
        "description_list" => vec!["items", "columns"],
        "kbd" => vec!["keys"],
        kind => {
            let found = COMPONENTS.iter().find(|component| component.0 == kind);
            let (_, texts, switches, floats, counts, _) =
                found.unwrap_or_else(|| panic!("no component `{kind}`"));
            // What the traits add is not in the lists.
            let traits = ["disabled", "selected", "size", "variant", "text"];
            [*texts, *switches, *floats, *counts, &traits[..]].concat()
        }
    };
    for name in node.props.keys() {
        assert!(known.contains(&name.as_str()), "{}.{name}", node.kind);
    }
    node.children.iter().for_each(check);
}

/// What a plugin that has nothing but these registers.
fn registering(
    pages: Vec<Page>,
    overview: Vec<Page>,
    settings: Vec<Field>,
    commands: Vec<Command>,
) -> FromPlugin {
    FromPlugin::Register {
        protocol: VERSION.into(),
        name: "X".into(),
        version: String::new(),
        sections: vec![Section::new("s", "S")],
        pages,
        overview,
        settings,
        commands,
    }
}

/// The content of the one section: an entry `e` with this title.
fn titled(title: &str) -> FromPlugin {
    let mut content = Content::default();
    let section = SectionContent {
        collapsed: false,
        entries: vec![Entry::new("e", title)],
    };
    content.sections.insert("s".into(), section);
    FromPlugin::Update(content)
}

/// A window with a plugin `x` that has no process, for feeding it messages.
async fn fed(cx: &mut TestAppContext, name: &str) -> (std::path::PathBuf, Entity<Keel>) {
    let root = std::env::temp_dir().join(format!("keel plugin {name} {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let (_, view) = open(cx, root.join("config.toml")).await;
    view.update(cx, |keel, _| {
        keel.host
            .loaded
            .insert("x".into(), super::Loaded::default());
    });
    (root, view)
}

fn listed(keel: &Keel) -> Vec<String> {
    let (_, sections) = keel.plugin_sidebar();
    let entries = sections.iter().flat_map(|section| &section.pages);
    entries.map(|(entry, _)| entry.title.clone()).collect()
}

#[gpui_kit::test]
async fn ignores_a_second_register_and_messages_before_the_first(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "once").await;
    view.update(cx, |keel, cx| {
        let before = keel.toasts.len();
        let notify = FromPlugin::Notify {
            level: Level::Info,
            text: "early".into(),
        };
        keel.plugin_message("x", notify, cx);
        keel.plugin_message("x", titled("early"), cx);
        assert_eq!(keel.toasts.len(), before);
        let register = |pages| registering(pages, Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register(vec![Page::new("a", "A")]), cx);
        keel.plugin_message("x", register(vec![Page::new("b", "B")]), cx);
        let titles: Vec<_> = keel.plugin_pages().into_iter().map(|(t, _)| t).collect();
        assert_eq!(titles, ["A"]);
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn shows_entries_from_updates_at_most_every_100_ms(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "rate").await;
    view.update(cx, |keel, cx| {
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
        keel.plugin_message("x", titled("first"), cx);
        keel.plugin_message("x", titled("second"), cx);
        keel.plugin_message("x", titled("third"), cx);
        assert_eq!(listed(keel), ["first"]);
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(100));
    cx.run_until_parked();
    view.read_with(cx, |keel, _| assert_eq!(listed(keel), ["third"]));
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn rejects_what_was_not_registered(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "undeclared").await;
    view.update(cx, |keel, cx| {
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
        let before = keel.toasts.len();
        let mut content = Content::default();
        content
            .sections
            .insert("nope".into(), SectionContent::default());
        keel.plugin_message("x", FromPlugin::Update(content), cx);
        assert_eq!(keel.toasts.len(), before);
        assert!(listed(keel).is_empty());
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn only_the_answer_ends_the_wait_for_ok(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "answer").await;
    view.update(cx, |keel, cx| {
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
        let shown = |busy| FromPlugin::View {
            surface: DIALOG.into(),
            title: "T".into(),
            ok: Some("OK".into()),
            dialog: "a".into(),
            busy,
            version: 1,
            tree: Node {
                id: "~".into(),
                kind: "div".into(),
                ..Node::default()
            },
        };
        let waits = |keel: &Keel| {
            let dialog = keel.host.loaded["x"].dialog.as_ref().unwrap();
            dialog.waiting || dialog.busy
        };
        keel.plugin_message("x", shown(false), cx);
        keel.confirm_plugin_dialog("x", cx);
        let notify = FromPlugin::Notify {
            level: Level::Info,
            text: "working".into(),
        };
        keel.plugin_message("x", notify, cx);
        assert!(waits(keel));
        let other = FromPlugin::DialogAnswered { id: "b".into() };
        keel.plugin_message("x", other, cx);
        assert!(waits(keel));
        let answered = || FromPlugin::DialogAnswered { id: "a".into() };
        keel.plugin_message("x", answered(), cx);
        assert!(!waits(keel));
        keel.plugin_message("x", shown(true), cx);
        keel.plugin_message("x", answered(), cx);
        assert!(waits(keel), "it says it is busy");
        keel.plugin_message("x", FromPlugin::CloseDialog { id: "b".into() }, cx);
        assert!(keel.host.loaded["x"].dialog.is_some());
        keel.plugin_message("x", FromPlugin::CloseDialog { id: "a".into() }, cx);
        assert!(keel.host.loaded["x"].dialog.is_none());
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn forgets_the_surface_of_a_closed_page(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("keel plugin hide {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let (window, view) = open(cx, root.join("config.toml")).await;
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |keel, cx| {
            keel.host
                .loaded
                .insert("x".into(), super::Loaded::default());
            for page in ["p", "side"] {
                let surface = Keel::new_surface("x", page, cx);
                let loaded = keel.host.loaded.get_mut("x").unwrap();
                loaded.surfaces.insert(page.into(), surface);
            }
            keel.tabs.push(Tab::Plugin {
                plugin: "x".into(),
                page: "p".into(),
            });
            keel.close_tab(keel.tabs.len() - 1, window, cx);
            let left: Vec<_> = keel.host.loaded["x"].surfaces.keys().collect();
            assert_eq!(left, ["side"]);
        })
    })
    .unwrap();
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn takes_one_more_register_after_a_change_of_language(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "language").await;
    view.update(cx, |keel, cx| {
        let register = |title: &str| {
            let pages = vec![Page::new("p", title)];
            registering(pages, Vec::new(), Vec::new(), Vec::new())
        };
        keel.plugin_message("x", register("Notes"), cx);
        keel.plugin_language("de", cx);
        keel.plugin_message("x", register("Notizen"), cx);
        keel.plugin_message("x", register("Again"), cx);
        assert_eq!(keel.plugin_title("x", "p"), "Notizen");
    });
    remove_when_idle(cx, &root);
}

/// Gives `x` a process that only keeps what is sent to it.
fn listen(keel: &mut Keel) -> std::sync::mpsc::Receiver<ToPlugin> {
    let (process, sent) = crate::plugin::Process::to_channel();
    keel.host.loaded.get_mut("x").unwrap().process = Some(process);
    sent
}

/// What of the messages to a plugin was refused.
fn refused(sent: &std::sync::mpsc::Receiver<ToPlugin>) -> Vec<String> {
    let what = |message| match message {
        ToPlugin::Rejected { what, .. } => Some(what),
        _ => None,
    };
    sent.try_iter().filter_map(what).collect()
}

#[gpui_kit::test]
async fn says_why_something_was_refused(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "rejected").await;
    view.update(cx, |keel, cx| {
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
        let sent = listen(keel);
        let mut content = Content::default();
        content
            .sections
            .insert("nope".into(), SectionContent::default());
        let unstyled = Node {
            id: "n".into(),
            kind: "div".into(),
            style: [("display".to_owned(), json!("NoSuch"))]
                .into_iter()
                .collect(),
            ..Node::default()
        };
        let messages = [
            FromPlugin::OpenUrl {
                url: "file:///etc/passwd".into(),
            },
            FromPlugin::Copy {
                text: "x".repeat(super::MAX_COPY + 1),
            },
            FromPlugin::OpenPage { page: "no".into() },
            FromPlugin::OpenRepo { path: "/no".into() },
            FromPlugin::Update(content),
            FromPlugin::View {
                surface: DIALOG.into(),
                title: "T".into(),
                ok: None,
                dialog: "a".into(),
                busy: false,
                version: 1,
                tree: unstyled,
            },
        ];
        for message in messages {
            keel.plugin_message("x", message, cx);
        }
        let what = [
            "open_url",
            "copy",
            "open_page",
            "open_repo",
            "update",
            "style",
        ];
        assert_eq!(refused(&sent), what);
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn asks_again_for_a_tree_whose_patch_does_not_fit(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "resync").await;
    let sent = view.update(cx, |keel, cx| {
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
        let sent = listen(keel);
        let surface = Keel::new_surface("x", "p", cx);
        let loaded = keel.host.loaded.get_mut("x").unwrap();
        loaded.surfaces.insert("p".into(), surface);
        for _ in 0..2 {
            let patch = FromPlugin::Patch {
                surface: "p".into(),
                patches: vec![Patch::Replace {
                    id: "gone".into(),
                    node: Node::default(),
                }],
                version: 2,
            };
            keel.plugin_message("x", patch, cx);
        }
        let asked: Vec<_> = sent.try_iter().collect();
        assert_eq!(asked, [ToPlugin::Show { page: "p".into() }]);
        assert!(keel.host.loaded["x"].error.is_none());
        sent
    });
    // The patch that came too soon is made up for.
    cx.executor().advance_clock(super::RESYNC_EVERY);
    cx.run_until_parked();
    let asked: Vec<_> = sent.try_iter().collect();
    assert_eq!(asked, [ToPlugin::Show { page: "p".into() }]);
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn keeps_the_tasks_of_a_plugin_while_it_runs(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "tasks").await;
    view.update(cx, |keel, cx| {
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
        let sent = listen(keel);
        let mut build = PluginTask::new("build", "Build");
        keel.plugin_message("x", FromPlugin::Task(build.clone()), cx);
        keel.cancel_task("x", "build", cx);
        assert_eq!(sent.try_iter().count(), 0, "it cannot be cancelled");
        build.cancellable = true;
        keel.plugin_message("x", FromPlugin::TaskDone { id: "build".into() }, cx);
        keel.plugin_message("x", FromPlugin::Task(build), cx);
        keel.cancel_task("x", "build", cx);
        let cancel = ToPlugin::CancelTask { id: "build".into() };
        assert_eq!(sent.try_iter().collect::<Vec<_>>(), [cancel]);
        for i in 0..10 {
            let task = PluginTask::new(i.to_string(), "t");
            keel.plugin_message("x", FromPlugin::Task(task), cx);
        }
        assert_eq!(refused(&sent), ["task"]);
        assert_eq!(keel.plugin_tasks().len(), 10);
        keel.plugin_output("x", Output::Exited(String::new()), cx);
        assert!(keel.plugin_tasks().is_empty());
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn shows_running_tasks_in_the_status_bar(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("keel plugin bar {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let (window, view) = open(cx, root.join("config.toml")).await;
    let frame = |cx: &mut TestAppContext, click: Option<&'static str>| {
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            if let Some(id) = click {
                window.click(id, cx);
                window.render_frame(cx);
            }
            let found = |id: &'static str| window.try_find(id).is_some();
            [
                found("tasks-open"),
                found("cancel x build"),
                found("cancel x load"),
            ]
        })
        .unwrap()
    };
    let sent = view.update(cx, |keel, cx| {
        keel.host
            .loaded
            .insert("x".into(), super::Loaded::default());
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
        listen(keel)
    });
    assert_eq!(frame(cx, None), [false; 3], "nothing runs");
    view.update(cx, |keel, cx| {
        let build = PluginTask::new("build", "Build")
            .progress(0.5)
            .cancellable();
        let load = PluginTask::new("load", "Load").detail("x".repeat(500));
        for task in [build, load] {
            keel.plugin_message("x", FromPlugin::Task(task), cx);
        }
        cx.notify();
    });
    assert_eq!(frame(cx, None), [true, false, false]);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let label = rust_i18n::t!("tasks_running", n = 2);
        assert_eq!(window.find("tasks-open").label(), Some(&*label));
    })
    .unwrap();
    assert_eq!(frame(cx, Some("tasks-open")), [true, true, false]);
    frame(cx, Some("cancel x build"));
    let cancel = ToPlugin::CancelTask { id: "build".into() };
    assert_eq!(sent.try_iter().collect::<Vec<_>>(), [cancel]);
    remove_when_idle(cx, &root);
}

fn ask(keel: &mut Keel, request: u64, op: SecretOp, key: &str, cx: &mut gpui_kit::Context<Keel>) {
    let value = (op == SecretOp::Set).then(|| Secret("v".into()));
    let message = FromPlugin::Secret {
        request,
        op,
        key: key.into(),
        keys: Vec::new(),
        value,
    };
    keel.plugin_message("x", message, cx);
}

/// What Keel answered to requests for secrets, in order.
fn answers(sent: &std::sync::mpsc::Receiver<ToPlugin>) -> Vec<(u64, Option<String>, bool)> {
    let answer = |message| match message {
        ToPlugin::SecretResult {
            request,
            value,
            error,
            ..
        } => Some((request, value.map(|v| v.0), error.is_some())),
        _ => None,
    };
    sent.try_iter().filter_map(answer).collect()
}

#[gpui_kit::test]
async fn keeps_secrets_and_deletes_them_with_the_plugin(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("keel plugin keys {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let config = root.join("config.toml");
    let (window, view) = open(cx, config.clone()).await;
    wait(cx, &view, |keel| keel.setup.is_some());
    let vault = Arc::new(MemoryVault::default());
    let sent = view.update(cx, |keel, cx| {
        keel.setup.as_mut().unwrap().secrets = Arc::new(Secrets::new(vault.clone()));
        keel.config.plugins.push(PluginEntry {
            id: "x".into(),
            program: root.join("x"),
            enabled: false,
            secrets: Vec::new(),
            source: None,
        });
        keel.host
            .loaded
            .insert("x".into(), super::Loaded::default());
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
        let sent = listen(keel);
        ask(keel, 1, SecretOp::Set, "token", cx);
        ask(keel, 2, SecretOp::Get, "token", cx);
        ask(keel, 3, SecretOp::Set, "a/b", cx);
        sent
    });
    cx.run_until_parked();
    let found = Some("v".to_owned());
    assert_eq!(
        answers(&sent),
        [(3, None, true), (1, None, false), (2, found, false)]
    );
    let saved = std::fs::read_to_string(&config).unwrap();
    assert!(saved.contains("token") && !saved.contains("a/b"), "{saved}");

    view.update(cx, |keel, cx| {
        ask(keel, 4, SecretOp::Delete, "token", cx);
        ask(keel, 5, SecretOp::Set, "other", cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |keel, _| {
        assert_eq!(keel.config.plugins[0].secrets, ["other"]);
    });

    let remove = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |keel, cx| keel.remove_plugin("x", window, cx));
        })
        .unwrap();
        cx.run_until_parked();
    };
    vault.refuses_delete.store(true, Ordering::Relaxed);
    remove(cx);
    view.read_with(cx, |keel, _| {
        assert_eq!(keel.config.plugins.len(), 1, "it stays listed");
        // The toast that says why is taken by the window at once.
        assert!(!keel.config.plugins[0].enabled);
    });
    vault.refuses_delete.store(false, Ordering::Relaxed);
    remove(cx);
    view.read_with(cx, |keel, _| assert!(keel.config.plugins.is_empty()));
    assert!(vault.entries.lock().unwrap().is_empty());
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn a_replacement_keeps_secrets_only_from_the_same_source(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("keel plugin heir {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let (_, view) = open(cx, root.join("config.toml")).await;
    wait(cx, &view, |keel| keel.setup.is_some());
    let vault = Arc::new(MemoryVault::default());
    let source = |url: &str| PluginSource {
        url: url.into(),
        tag: "v1".into(),
        name: Some("p".into()),
    };
    let add = |cx: &mut TestAppContext, url: &str, folder: &str| {
        let (program, source) = (root.join(folder).join("p"), source(url));
        view.update(cx, |keel, cx| keel.add_built_plugin(program, source, cx));
        cx.run_until_parked();
    };
    view.update(cx, |keel, _| {
        keel.setup.as_mut().unwrap().secrets = Arc::new(Secrets::new(vault.clone()));
    });
    add(cx, "u", "one");
    let id = view.read_with(cx, |keel, _| keel.config.plugins[0].id.clone());
    Secrets::new(vault.clone()).set(&id, "token", "v").unwrap();
    view.update(cx, |keel, _| {
        keel.config.plugins[0].secrets = vec!["token".into()];
    });
    add(cx, "u", "two");
    assert_eq!(vault.entries.lock().unwrap().len(), 2);
    add(cx, "elsewhere", "three");
    view.read_with(cx, |keel, _| {
        assert_eq!(keel.config.plugins.len(), 1);
        assert!(keel.config.plugins[0].secrets.is_empty());
        assert_eq!(keel.config.plugins[0].program, root.join("three").join("p"));
    });
    assert!(vault.entries.lock().unwrap().is_empty());
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn cuts_lists_that_are_too_long(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "long").await;
    view.update(cx, |keel, cx| {
        let pages = (0..=MAX_LISTED).map(|i| Page::new(format!("p{i}"), "P"));
        let sections = vec![Section::new("a", "A"), Section::new("b", "B")];
        let mut register = registering(pages.collect(), Vec::new(), Vec::new(), Vec::new());
        if let FromPlugin::Register { sections: of, .. } = &mut register {
            *of = sections;
        }
        keel.plugin_message("x", register, cx);
        assert_eq!(keel.host.loaded["x"].pages.len(), MAX_LISTED);
        let mut content = Content::default();
        for section in ["a", "b"] {
            let entries = (0..MAX_LISTED * 3 / 5)
                .map(|i| Entry::new(format!("{section}{i}"), "E"))
                .collect();
            let filled = SectionContent {
                entries,
                ..SectionContent::default()
            };
            content.sections.insert(section.into(), filled);
        }
        let sent = listen(keel);
        keel.plugin_message("x", FromPlugin::Update(content), cx);
        // Fixed pages and entries, each cut.
        assert_eq!(keel.plugin_pages().len(), 2 * MAX_LISTED);
        assert_eq!(refused(&sent), ["update", "sidebar"]);
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn shows_the_last_progress_that_came_too_soon(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "late").await;
    view.update(cx, |keel, cx| {
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
        listen(keel);
        for progress in [0., 0.5, 1.] {
            let task = PluginTask::new("t", "T").progress(progress);
            keel.plugin_message("x", FromPlugin::Task(task), cx);
        }
    });
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    view.read_with(cx, |keel, _| {
        assert_eq!(keel.plugin_tasks()[0].2.progress, Some(1.));
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn removing_waits_for_the_keychain_and_keeps_the_plugin_stopped(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("keel plugin going {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let (window, view) = open(cx, root.join("config.toml")).await;
    wait(cx, &view, |keel| keel.setup.is_some());
    let vault = Arc::new(MemoryVault::default());
    view.update(cx, |keel, cx| {
        keel.setup.as_mut().unwrap().secrets = Arc::new(Secrets::new(vault.clone()));
        keel.config.plugins.push(PluginEntry {
            id: "x".into(),
            program: root.join("x"),
            enabled: false,
            secrets: vec!["old".into()],
            source: None,
        });
        keel.host
            .loaded
            .insert("x".into(), super::Loaded::default());
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
        listen(keel);
    });
    let remove = |cx: &mut TestAppContext,
                  then: &dyn Fn(&mut Keel, &mut gpui_kit::Context<Keel>)| {
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |keel, cx| {
                keel.remove_plugin("x", window, cx);
                then(keel, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
    };
    // Before the environment is read there is no keychain to delete from.
    let setup = view.update(cx, |keel, _| keel.setup.take());
    remove(cx, &|_, _| {});
    view.update(cx, |keel, _| {
        assert_eq!(keel.config.plugins.len(), 1);
        keel.setup = setup;
    });
    view.update(cx, |keel, cx| {
        keel.host
            .loaded
            .insert("x".into(), super::Loaded::default());
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
        listen(keel);
        ask(keel, 1, SecretOp::Set, "token", cx);
    });
    remove(cx, &|keel, cx| {
        keel.start_plugin("x", cx);
        assert!(!keel.host.loaded.contains_key("x"), "it is being removed");
    });
    view.read_with(cx, |keel, _| assert!(keel.config.plugins.is_empty()));
    assert!(vault.entries.lock().unwrap().is_empty());
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn writes_no_secret_whose_name_cannot_be_saved(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "unsaved").await;
    wait(cx, &view, |keel| keel.setup.is_some());
    let vault = Arc::new(MemoryVault::default());
    let sent = view.update(cx, |keel, cx| {
        keel.setup.as_mut().unwrap().secrets = Arc::new(Secrets::new(vault.clone()));
        keel.config.plugins.push(PluginEntry {
            id: "x".into(),
            program: root.join("x"),
            enabled: false,
            secrets: Vec::new(),
            source: None,
        });
        // A folder cannot be written as a file.
        keel.config_path = Some(root.clone());
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.host.loaded.get_mut("x").unwrap().name = "X".into();
        keel.plugin_message("x", register, cx);
        let sent = listen(keel);
        ask(keel, 1, SecretOp::Set, "token", cx);
        ask(keel, 2, SecretOp::Set, "token", cx);
        sent
    });
    cx.run_until_parked();
    assert_eq!(answers(&sent), [(1, None, true), (2, None, true)]);
    assert!(vault.entries.lock().unwrap().is_empty());
    remove_when_idle(cx, &root);
}

/// A plugin `x` that registered and is listed, with a vault of its own.
async fn kept(
    cx: &mut TestAppContext,
    name: &str,
) -> (std::path::PathBuf, Entity<Keel>, Arc<MemoryVault>) {
    let (root, view) = fed(cx, name).await;
    wait(cx, &view, |keel| keel.setup.is_some());
    let vault = Arc::new(MemoryVault::default());
    view.update(cx, |keel, cx| {
        keel.setup.as_mut().unwrap().secrets = Arc::new(Secrets::new(vault.clone()));
        keel.config.plugins.push(PluginEntry {
            id: "x".into(),
            program: root.join("x"),
            enabled: false,
            secrets: Vec::new(),
            source: None,
        });
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
    });
    (root, view, vault)
}

fn stored(vault: &MemoryVault) -> usize {
    let entries = vault.entries.lock().unwrap();
    entries.values().filter(|value| *value == "v").count()
}

#[gpui_kit::test]
async fn writes_the_secrets_asked_for_before_a_stop(cx: &mut TestAppContext) {
    let (root, view, vault) = kept(cx, "stop").await;
    let sent = view.update(cx, |keel, cx| {
        listen(keel);
        ask(keel, 1, SecretOp::Set, "one", cx);
        ask(keel, 2, SecretOp::Set, "two", cx);
        keel.stop_plugin("x", cx);
        // The next run counts its requests from the start again.
        keel.host
            .loaded
            .insert("x".into(), super::Loaded::default());
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
        listen(keel)
    });
    cx.run_until_parked();
    assert_eq!(stored(&vault), 2);
    assert_eq!(answers(&sent), []);
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn writes_waiting_secrets_before_quitting(cx: &mut TestAppContext) {
    let (root, view, vault) = kept(cx, "quit").await;
    view.update(cx, |keel, cx| {
        listen(keel);
        ask(keel, 1, SecretOp::Set, "one", cx);
        keel.stop_plugins_now();
        assert_eq!(stored(&vault), 1);
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn answers_a_request_for_several_secrets(cx: &mut TestAppContext) {
    let (root, view, _) = kept(cx, "many").await;
    let sent = view.update(cx, |keel, cx| {
        let sent = listen(keel);
        ask(keel, 1, SecretOp::Set, "one", cx);
        let message = FromPlugin::Secret {
            request: 2,
            op: SecretOp::GetMany,
            key: String::new(),
            keys: vec!["one".into(), "none".into()],
            value: None,
        };
        keel.plugin_message("x", message, cx);
        sent
    });
    cx.run_until_parked();
    let found = sent.try_iter().find_map(|message| match message {
        ToPlugin::SecretResult {
            request: 2, values, ..
        } => Some(values),
        _ => None,
    });
    let found: Vec<_> = found.unwrap().into_iter().map(|(k, v)| (k, v.0)).collect();
    assert_eq!(found, [("one".to_owned(), "v".to_owned())]);
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn says_what_it_leaves_out(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "silent").await;
    view.update(cx, |keel, cx| {
        let page = |id: &str| Page::new(id, "P");
        let register = registering(vec![page("p")], vec![page("p")], Vec::new(), Vec::new());
        let sent = listen(keel);
        keel.plugin_message("x", register, cx);
        assert_eq!(refused(&sent), ["register"], "a side with the id of a page");
        let mut content = Content::default();
        let section = SectionContent {
            entries: ["p", "e", "e"].map(|id| Entry::new(id, id)).to_vec(),
            ..SectionContent::default()
        };
        content.sections.insert("s".into(), section);
        keel.plugin_message("x", FromPlugin::Update(content), cx);
        assert_eq!(listed(keel), ["e"]);
        assert_eq!(refused(&sent), ["update", "update"]);
        for _ in 0..=super::TOASTS {
            let notify = FromPlugin::Notify {
                level: Level::Info,
                text: "n".into(),
            };
            keel.plugin_message("x", notify, cx);
        }
        assert_eq!(refused(&sent), ["notify"]);
        keel.host.loaded.get_mut("x").unwrap().picking = true;
        keel.plugin_message("x", FromPlugin::PickFolder { id: "f".into() }, cx);
        assert_eq!(refused(&sent), ["pick_folder"]);
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn takes_a_register_for_each_change_of_language(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "twice").await;
    view.update(cx, |keel, cx| {
        let register = |title: &str| {
            let pages = vec![Page::new("a", title)];
            registering(pages, Vec::new(), Vec::new(), Vec::new())
        };
        keel.plugin_message("x", register("one"), cx);
        keel.plugin_language("de", cx);
        keel.plugin_language("en", cx);
        keel.plugin_message("x", register("two"), cx);
        keel.plugin_message("x", register("three"), cx);
        keel.plugin_message("x", register("four"), cx);
        let titles: Vec<_> = keel.plugin_pages().into_iter().map(|(t, _)| t).collect();
        assert_eq!(titles, ["three"]);
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn a_broken_plugin_keeps_nothing_open(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "broken").await;
    view.update(cx, |keel, cx| {
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
        listen(keel);
        let busy = FromPlugin::Busy {
            count: 1,
            paths: Vec::new(),
            message: Some("runs".into()),
        };
        keel.plugin_message("x", busy, cx);
        let dialog = FromPlugin::View {
            surface: DIALOG.into(),
            title: "T".into(),
            ok: None,
            dialog: "a".into(),
            busy: false,
            version: 1,
            tree: serde_json::from_value(json!({"id": "r", "kind": "div"})).unwrap(),
        };
        keel.plugin_message("x", dialog, cx);
        assert!(keel.host.loaded["x"].dialog.is_some());
        keel.plugin_output("x", Output::Broken, cx);
        assert!(keel.host.loaded["x"].dialog.is_none());
        assert_eq!(keel.busy_plugins(), 0);
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn keeps_a_long_task_list_on_the_screen(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("keel plugin long list {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let (window, view) = open(cx, root.join("config.toml")).await;
    wait(cx, &view, |keel| keel.setup.is_some());
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    view.update(cx, |keel, cx| {
        keel.host
            .loaded
            .insert("x".into(), super::Loaded::default());
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
        // Only what a running plugin works on is listed.
        listen(keel);
        for at in 0..10 {
            let task = PluginTask::new(format!("t{at}"), "T").detail("d");
            keel.plugin_message("x", FromPlugin::Task(task), cx);
        }
        cx.notify();
    });
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("tasks-open", cx);
        window.render_frame(cx);
        let height = window.find("task-list").bounds().size.height;
        assert!(height <= gpui_kit::px(400.), "{height:?}");
    })
    .unwrap();
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn draws_25_sidebar_pages_of_a_plugin_and_opens_the_others(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "sidebar").await;
    view.update(cx, |keel, cx| {
        let fixed = vec![Page::new("servers", "Servers")];
        let register = registering(fixed, Vec::new(), Vec::new(), Vec::new());
        let sent = listen(keel);
        keel.plugin_message("x", register, cx);
        let mut content = Content::default();
        let section = SectionContent {
            entries: (0..30)
                .map(|at| Entry::new(format!("e{at}"), format!("E{at}")))
                .collect(),
            ..SectionContent::default()
        };
        content.sections.insert("s".into(), section);
        keel.plugin_message("x", FromPlugin::Update(content), cx);
        let (pages, _) = keel.plugin_sidebar();
        assert_eq!(pages.len() + listed(keel).len(), 25);
        // The others are reached from the plugin's own page.
        assert!(keel.host.loaded["x"].has_page("e29"));
        assert_eq!(keel.plugin_pages().len(), 31);
        assert_eq!(refused(&sent), ["sidebar"]);
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn cuts_long_texts_and_says_so(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "long texts").await;
    view.update(cx, |keel, cx| {
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
        let sent = listen(keel);
        let long = "ä".repeat(1001);
        let task = PluginTask::new("t", &long).detail(&long);
        keel.plugin_message("x", FromPlugin::Task(task), cx);
        let mut content = Content::default();
        let section = SectionContent {
            entries: vec![Entry::new("e", &long).detail(&long)],
            ..SectionContent::default()
        };
        content.sections.insert("s".into(), section);
        keel.plugin_message("x", FromPlugin::Update(content), cx);
        let notify = FromPlugin::Notify {
            level: Level::Info,
            text: long.clone(),
        };
        keel.plugin_message("x", notify, cx);
        // An id names the task, so a cut one would name another.
        let task = PluginTask::new(&long, "T");
        keel.plugin_message("x", FromPlugin::Task(task), cx);

        let length = |text: &str| text.chars().count();
        let tasks = keel.plugin_tasks();
        assert_eq!(tasks.len(), 1);
        let task = &tasks[0].2;
        assert_eq!(length(&task.title), 1000);
        assert_eq!(task.detail.as_deref().map(length), Some(1000));
        let (_, sections) = keel.plugin_sidebar();
        let entry = &sections[0].pages[0].0;
        assert_eq!(length(&entry.title), 1000);
        assert_eq!(entry.detail.as_deref().map(length), Some(1000));
        assert_eq!(refused(&sent), ["task", "update", "notify", "task"]);
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn says_that_a_tree_is_refused(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "refused tree").await;
    view.update(cx, |keel, cx| {
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
        let sent = listen(keel);
        let mut tree = Node::default();
        for _ in 0..keel_plugin_protocol::MAX_DEPTH {
            tree = Node {
                children: vec![tree],
                ..Node::default()
            };
        }
        let view = FromPlugin::View {
            surface: "dialog".into(),
            title: String::new(),
            ok: None,
            dialog: "d".into(),
            busy: false,
            version: 1,
            tree,
        };
        keel.plugin_message("x", view, cx);
        assert_eq!(refused(&sent), ["view"]);
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn a_folded_section_takes_no_room_in_the_sidebar(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "folded").await;
    view.update(cx, |keel, cx| {
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
        keel.host.loaded.get_mut("x").unwrap().sections =
            vec![Section::new("s", "S").collapsible(), Section::new("t", "T")];
        let content = |section: &str, entries: usize, collapsed: bool| {
            let entries = (0..entries)
                .map(|at| Entry::new(format!("{section}{at}"), "E"))
                .collect();
            (section.to_owned(), SectionContent { entries, collapsed })
        };
        for (folded, drawn) in [(true, [25, 2]), (false, [25, 0])] {
            let update = Content {
                sections: [content("s", 30, folded), content("t", 2, false)].into(),
                ..Content::default()
            };
            keel.plugin_message("x", FromPlugin::Update(update), cx);
            // Past the pause between two updates.
            keel.show_content("x", cx);
            let (_, sections) = keel.plugin_sidebar();
            let sizes: Vec<_> = sections.iter().map(|s| s.pages.len()).collect();
            assert_eq!(sizes, drawn, "folded: {folded}");
        }
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn says_that_a_list_is_cut(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "items").await;
    view.update(cx, |keel, cx| {
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
        let sent = listen(keel);
        let item = json!({"key": "k", "title": "t"});
        let page = |items: usize| {
            let items = vec![item.clone(); items];
            // Nested, as the branches of a tree are.
            serde_json::from_value(json!({"id": "r", "kind": "tree", "props": {"items": [
                {"key": "f", "title": "F", "children": items}]}}))
            .unwrap()
        };
        for (count, reports) in [(10_000, 0), (10_001, 1)] {
            let view = FromPlugin::View {
                surface: "p".into(),
                title: String::new(),
                ok: None,
                dialog: String::new(),
                busy: false,
                version: 1,
                tree: page(count),
            };
            keel.plugin_message("x", view, cx);
            assert_eq!(refused(&sent).len(), reports, "{count} items");
        }
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn sets_a_value_only_on_the_surface_named(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "one surface").await;
    view.update(cx, |keel, cx| {
        let register = registering(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
        for page in ["a", "b"] {
            let shown = Keel::new_surface("x", page, cx);
            let tree = serde_json::from_value(json!({"id": "name", "kind": "input", "props": {}}));
            shown
                .0
                .update(cx, |surface, cx| surface.set_tree(tree.unwrap(), cx))
                .unwrap();
            keel.host
                .loaded
                .get_mut("x")
                .unwrap()
                .surfaces
                .insert(page.into(), shown);
        }
        let message = FromPlugin::SetValue {
            surface: "a".into(),
            node: "name".into(),
            value: "".into(),
        };
        keel.plugin_message("x", message, cx);
        let pending = |page: &str| {
            let shown = &keel.host.loaded["x"].surfaces[page].0;
            shown.read(cx).pending("name").cloned()
        };
        assert_eq!((pending("a"), pending("b")), (Some("".into()), None));
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn refuses_a_0_1_plugin(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "old").await;
    view.update(cx, |keel, cx| {
        let old = r#"{"type":"register","protocol":"0.1","name":"Old"}"#;
        keel.plugin_message("x", serde_json::from_str(old).unwrap(), cx);
        let error = keel.host.loaded["x"].error.clone().unwrap_or_default();
        assert!(error.contains("0.1") && error.contains(VERSION), "{error}");
        assert!(keel.plugin_pages().is_empty());
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn limits_what_a_plugin_can_flood_or_take(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "flood").await;
    let config = root.join("config.toml");
    view.update(cx, |keel, cx| {
        let before = keel.toasts.len();
        // Keys of Keel's own: dropped, and said once, however often they come.
        let taken = Command::new("c", "C").shortcut("secondary-c");
        let register = registering(Vec::new(), Vec::new(), Vec::new(), vec![taken.clone()]);
        keel.plugin_message("x", register, cx);
        assert_eq!(keel.host.loaded["x"].commands[0].shortcut, None);
        let free = Command::new("d", "D").shortcut("secondary-shift-u");
        let content = Content {
            commands: Some(vec![taken, free]),
            ..Content::default()
        };
        keel.plugin_message("x", FromPlugin::Update(content), cx);
        let keys: Vec<_> = keel.host.loaded["x"]
            .all_commands()
            .map(|command| command.shortcut.as_deref())
            .collect();
        assert_eq!(keys, [None, None, Some("secondary-shift-u")]);
        assert_eq!(keel.toasts.len(), before + 1);

        let before = keel.toasts.len();
        for _ in 0..20 {
            let notify = FromPlugin::Notify {
                level: Level::Info,
                text: "hello".into(),
            };
            keel.plugin_message("x", notify, cx);
        }
        // The one about the keys counts too.
        assert_eq!(keel.toasts.len(), before + super::TOASTS);

        // Only the newest data is written, and it is not lost on quitting.
        for n in 1..=3 {
            keel.plugin_message("x", FromPlugin::Save { data: json!(n) }, cx);
        }
        assert_eq!(crate::plugin::load_data(&config, "x").unwrap(), Value::Null);
        keel.stop_plugins_now();
        assert_eq!(crate::plugin::load_data(&config, "x").unwrap(), json!(3));
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn does_not_stack_pickers_or_openings(cx: &mut TestAppContext) {
    let (root, view) = fed(cx, "open").await;
    let pick = || FromPlugin::PickFolder { id: "root".into() };
    view.update(cx, |keel, cx| {
        let pages = vec![Page::new("p", "P")];
        let register = registering(pages, Vec::new(), Vec::new(), Vec::new());
        keel.plugin_message("x", register, cx);
        keel.host.opens.clear();
        for _ in 0..2 {
            let page = FromPlugin::OpenPage { page: "p".into() };
            keel.plugin_message("x", page, cx);
        }
        assert_eq!(keel.host.opens.len(), 1);
        keel.plugin_message("x", pick(), cx);
        keel.plugin_message("x", pick(), cx);
    });
    cx.run_until_parked();
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    assert!(!cx.did_prompt_for_paths(), "a second picker waited");
    view.update(cx, |keel, cx| keel.plugin_message("x", pick(), cx));
    cx.run_until_parked();
    assert!(cx.did_prompt_for_paths(), "cancelling must free the picker");
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn an_overview_side_is_chosen_by_plugin_and_falls_back_to_git(cx: &mut TestAppContext) {
    use crate::config::OverviewSide;

    let (root, view) = fed(cx, "side").await;
    view.update(cx, |keel, cx| {
        let unknown = Field {
            kind: FieldKind::Unknown,
            ..Field::text("b", "B")
        };
        let register = registering(
            vec![Page::new("same", "Same")],
            // The second one has the id of a page and is dropped.
            vec![Page::new("side", "Side"), Page::new("same", "Dup")],
            // A kind Keel does not know is left out.
            vec![Field::text("a", "A"), unknown],
            Vec::new(),
        );
        keel.plugin_message("x", register, cx);
        assert_eq!(keel.host.loaded["x"].settings.len(), 1);
        keel.plugin_setting("x", "a", "w".into(), cx);
        assert_eq!(keel.plugin_value("x", "a"), "w");
        let ids: Vec<&str> = keel.host.loaded["x"]
            .overview
            .iter()
            .map(|s| &*s.id)
            .collect();
        assert_eq!(ids, ["side"]);

        let sides = vec![("x".to_owned(), Page::new("side", "Side"), "Side".to_owned())];
        assert_eq!(keel.overview_selected(&sides), 0);
        keel.config.overview_side = Some(OverviewSide {
            plugin: "x".into(),
            id: "side".into(),
        });
        assert_eq!(keel.overview_selected(&sides), 1);
        // The plugin is gone: Git, and the choice stays for when it is back.
        assert_eq!(keel.overview_selected(&[]), 0);
        assert!(keel.config.overview_side.is_some());
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn a_newer_version_takes_the_place_of_the_old_one(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("keel plugin newer {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let config = root.join("config.toml");
    let saved = Config {
        plugins: vec![PluginEntry {
            id: "dotnet".into(),
            program: root.join("app/keel-dotnet"),
            enabled: true,
            secrets: Vec::new(),
            source: None,
        }],
        ..Default::default()
    };
    saved.save(&config).unwrap();
    let (_, view) = open(cx, config.clone()).await;
    wait(cx, &view, |keel| keel.host.loaded.contains_key("dotnet"));
    for tag in ["plugin/dotnet/v1.0.0", "plugin/dotnet/v1.1.0"] {
        let source = PluginSource {
            url: "u".into(),
            tag: tag.into(),
            name: Some("keel-dotnet".into()),
        };
        let program = root.join(tag).join("keel-dotnet");
        view.update(cx, |keel, cx| {
            keel.host.updates.insert("dotnet".into(), tag.into());
            keel.add_built_plugin(program.clone(), source.clone(), cx);
            assert!(keel.host.updates.is_empty());
        });
        let now = Config::load(&config).unwrap().plugins;
        assert_eq!(
            now,
            [PluginEntry {
                id: "dotnet".into(),
                program,
                enabled: true,
                secrets: Vec::new(),
                source: Some(source),
            }]
        );
    }
    remove_when_idle(cx, &root);
}
