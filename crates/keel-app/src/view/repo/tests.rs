use crate::view::style::Panes;
use crate::view::viewer::Rendered;
use crate::view::xsd::Mark;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::component::diff::{DiffConflictResolution, DiffLineRange, DiffSide};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext, WindowOptions, point,
    px, size,
};
use gpui_kit::{InputEvent as _, ScrollDelta, ScrollEvent};
use keel_git::{Area, Git, Line};

use super::super::tests::{git, isolation, remove_when_idle};
use super::history::CommitTip;
use super::history::{Page, Purpose};
use super::render::LIST_WIDTH;
use super::{Confirm, Content, RepoView};

/// A transparent 1×1 PNG.
const PIXEL: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\0\0\0\nIDATx\x9cc\0\x01\0\0\x05\0\x01\r\n-\xb4\0\0\0\0IEND\xaeB`\x82";

fn wait(cx: &mut TestAppContext, view: &Entity<RepoView>, done: impl Fn(&RepoView) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        cx.run_until_parked();
        if cx.update(|cx| done(view.read(cx))) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui_kit::test]
async fn shows_changes_stages_selected_lines_and_commits(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let repo: PathBuf = std::env::temp_dir().join(format!("keel tab {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&repo);
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("text.rs"), "fn a() {}\nfn b() {}\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "one"]);
    std::fs::write(repo.join("text.rs"), "fn a2() {}\nfn b2() {}\n").unwrap();
    std::fs::write(repo.join("pic.png"), PIXEL).unwrap();
    std::fs::write(repo.join("blob.bin"), [0u8, 1, 2, 3].repeat(100)).unwrap();

    cx.update(gpui_kit::init);
    let path = repo.clone();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let filled = slot.clone();
    let (window, _) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                let view =
                    cx.new(|cx| RepoView::new(Git::new(isolation(), None), path, window, cx));
                *filled.borrow_mut() = Some(view.clone());
                view
            })
        })
        .await
        .unwrap();
    let view = slot.borrow().clone().unwrap();
    let frame = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
    };
    wait(cx, &view, |view| view.changes().len() == 3);
    frame(cx);

    // Focus does not repeat a refresh that has only just begun.
    view.update(cx, |view, cx| {
        view.refresh(cx);
        let begun = view.generation;
        // A start ahead of the clock stays fresh however slow this machine is.
        view.refreshed = Instant::now() + crate::view::FRESH;
        view.refresh_if_stale(cx);
        assert_eq!(view.generation, begun);
        view.refreshed = Instant::now() - crate::view::FRESH;
        view.refresh_if_stale(cx);
        assert_eq!(view.generation, begun + 1);
    });

    // Arrows walk the changed files, space stages and unstages.
    view.update(cx, |view, cx| view.step(1, cx));
    let first = cx.update(|cx| view.read(cx).shown.selected.clone().unwrap().0);
    view.update(cx, |view, cx| view.step(1, cx));
    cx.update(|cx| assert_ne!(view.read(cx).shown.selected.as_ref().unwrap().0, first));
    view.update(cx, |view, cx| view.step(-1, cx));
    view.update(cx, |view, cx| view.toggle_stage(cx));
    wait(cx, &view, |view| {
        !view.busy && view.listed(Area::Staged).len() == 1
    });
    view.update(cx, |view, cx| view.toggle_stage(cx));
    wait(cx, &view, |view| {
        !view.busy && view.listed(Area::Staged).is_empty()
    });

    let show = |cx: &mut TestAppContext, file: &str| {
        view.update(cx, |view, cx| view.select(file.into(), Area::Unstaged, cx));
        wait(cx, &view, |view| view.shown.content.is_some());
        frame(cx);
    };
    show(cx, "pic.png");
    cx.update(|cx| match &view.read(cx).shown.content {
        Some(Content::Pictures { new: Some(new), .. }) => assert_eq!(new.dimensions, Some((1, 1))),
        other => panic!("{other:?}"),
    });
    show(cx, "blob.bin");
    cx.update(|cx| {
        assert!(matches!(
            view.read(cx).shown.content,
            Some(Content::Binary { .. })
        ))
    });
    show(cx, "text.rs");

    // Selecting the first removed and the first added line.
    view.update(cx, |view, cx| {
        let diff = view.shown.text.as_ref().unwrap();
        let range = DiffLineRange::new(diff.file.clone(), DiffSide::Modified, 1, 1);
        diff.state
            .clone()
            .update(cx, |state, cx| state.set_selected_lines(Some(range), cx));
        assert_eq!(view.selected_lines(cx), [Line::Added(1)]);
    });
    frame(cx);
    view.update(cx, |view, cx| {
        let lines = view.selected_lines(cx);
        view.apply_lines(lines, keel_git::Apply::Stage, cx);
    });
    wait(cx, &view, |view| {
        !view.busy && view.listed(Area::Staged).len() == 1
    });
    frame(cx);

    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| {
            view.message.clone().update(cx, |field, cx| {
                field.set_value("two\n\nbecause", window, cx)
            });
            view.message
                .clone()
                .update(cx, |field, cx| field.focus(window, cx));
        });
        // The message field commits with the main key and enter.
        window.render_frame(cx);
        window.press("secondary-enter", cx);
    })
    .unwrap();
    wait(cx, &view, |view| {
        !view.busy && view.listed(Area::Staged).is_empty()
    });
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(view.read(cx).message.read(cx).value(), ""));
    let head = Git::new(isolation(), None).blob(&repo, "HEAD", "text.rs".as_ref());
    assert_eq!(
        head.unwrap().unwrap(),
        b"fn a() {}\nfn b() {}\nfn a2() {}\n"
    );
    // History: the graph, and the files of a commit.
    view.update(cx, |view, cx| view.show_page(Page::History, cx));
    wait(cx, &view, |view| view.commits().len() == 2);
    frame(cx);
    // The hover of a commit reads the rest of its message.
    let tip = cx
        .update_window(window, |_, window, cx| {
            let build = view.read(cx).commit_tip(&view.read(cx).commits()[0]);
            build(window, cx).downcast::<CommitTip>().ok().unwrap()
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while cx.update(|cx| tip.read(cx).body.is_none()) {
        assert!(Instant::now() < deadline, "timed out");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    cx.update(|cx| assert_eq!(tip.read(cx).body.as_deref(), Some("because")));
    frame(cx);
    // It stays while the pointer is on it.
    let visual = &mut VisualTestContext::from_window(window, cx);
    let rest = |visual: &mut VisualTestContext| {
        visual.executor().advance_clock(Duration::from_secs(2));
        visual.run_until_parked();
    };
    let row = visual
        .debug_bounds("commit-row-0")
        .expect("no row")
        .center();
    visual.simulate_mouse_move(row, None, Modifiers::default());
    rest(visual);
    let shown = visual.debug_bounds("commit-tip").expect("no hover");
    // The space around the card does not take the row's clicks.
    visual.simulate_click(row + point(px(4.), px(4.)), Modifiers::default());
    assert!(cx.update(|cx| view.read(cx).history.opened.is_some()));
    let visual = &mut VisualTestContext::from_window(window, cx);
    visual.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::default());
    rest(visual);
    visual.simulate_mouse_move(row, None, Modifiers::default());
    rest(visual);
    // There in steps, as a pointer goes.
    for step in 1..=4 {
        let to = row + (shown.center() - row) * (step as f32 / 4.);
        visual.simulate_mouse_move(to, None, Modifiers::default());
    }
    rest(visual);
    assert!(
        visual.debug_bounds("commit-tip").is_some(),
        "gone under the pointer"
    );
    visual.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::default());
    rest(visual);
    assert!(
        visual.debug_bounds("commit-tip").is_none(),
        "stayed after leaving"
    );
    view.update(cx, |view, cx| {
        let newest = view.commits()[0].oid.clone();
        view.open_commit(newest, "two".into(), cx);
    });
    wait(cx, &view, |view| view.shown.text.is_some());
    frame(cx);

    // A new branch through the dialog, then the list of branches.
    // Another page and back: the commits and the opened one are there at once.
    view.update(cx, |view, cx| view.show_page(Page::Changes, cx));
    wait(cx, &view, |view| view.history.opened.is_none());
    view.update(cx, |view, cx| {
        view.show_page(Page::History, cx);
        assert_eq!(view.commits().len(), 2);
        let opened = view.history.opened.as_ref().map(|opened| &opened.oid);
        assert_eq!(opened, Some(&view.commits()[0].oid));
        assert!(view.shown.content.is_some() && view.shown.text.is_some());
    });
    frame(cx);
    view.update(cx, |view, cx| view.show_page(Page::Branches, cx));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| {
            view.ask(Purpose::Branch("HEAD".into()), window, cx);
            let name = view.history.ask.as_ref().unwrap().name.clone();
            name.update(cx, |name, cx| name.set_value("topic", window, cx));
        });
        window.render_frame(cx);
        view.update(cx, |view, cx| view.answer(cx));
    })
    .unwrap();
    wait(cx, &view, |view| {
        !view.busy && view.refs().iter().any(|r| r.name == "topic" && r.head)
    });
    frame(cx);

    // A stash and its contents.
    view.update(cx, |view, cx| view.show_page(Page::Stashes, cx));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| {
            view.ask(Purpose::Stash, window, cx);
            view.answer(cx);
        });
    })
    .unwrap();
    wait(cx, &view, |view| !view.busy && view.stash_list().len() == 1);
    view.update(cx, |view, cx| {
        let stash = view.stash_list()[0].oid.clone();
        view.open_commit(stash, "stash".into(), cx);
    });
    wait(cx, &view, |view| view.shown.content.is_some());
    frame(cx);
    view.update(cx, |view, cx| {
        let stash = view.stash_list()[0].oid.clone();
        view.toggle_commit(stash.clone(), "stash".into(), cx);
        assert!(view.history.opened.is_none());
        view.toggle_commit(stash, "stash".into(), cx);
    });
    wait(cx, &view, |view| view.shown.content.is_some());
    frame(cx);
    // Dropping the stash on display closes it.
    view.update(cx, |view, cx| {
        let stash = view.stash_list()[0].clone();
        view.stash("drop", stash, cx);
    });
    wait(cx, &view, |view| !view.busy && view.stash_list().is_empty());
    wait(cx, &view, |view| view.history.opened.is_none());

    // A detached HEAD is labelled in the history.
    view.update(cx, |view, cx| view.show_page(Page::History, cx));
    wait(cx, &view, |view| view.commits().len() == 2);
    let oldest = cx.update(|cx| view.read(cx).commits()[1].oid.clone());
    git(&repo, &["checkout", "-q", "--detach", &oldest]);
    view.update(cx, |view, cx| view.refresh(cx));
    wait(cx, &view, |view| {
        view.label_names(&oldest).first().map(String::as_str) == Some("● HEAD")
    });
    frame(cx);
    // A new remote through the dialog, and the question before a hard reset.
    view.update(cx, |view, cx| view.show_page(Page::Remotes, cx));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| view.ask(Purpose::AddRemote, window, cx));
        window.render_frame(cx);
        view.update(cx, |view, cx| {
            let ask = view.history.ask.as_ref().unwrap();
            let (name, url) = (ask.name.clone(), ask.note.clone());
            name.update(cx, |name, cx| name.set_value("up", window, cx));
            url.update(cx, |url, cx| url.set_value("../elsewhere", window, cx));
            view.answer(cx);
        });
    })
    .unwrap();
    wait(cx, &view, |view| !view.busy && view.remotes().len() == 1);
    frame(cx);
    view.update(cx, |view, _| {
        view.dialogs.confirm = Some(Confirm::Reset {
            mode: keel_git::Reset::Hard,
            oid: oldest.clone(),
            subject: "one".into(),
        });
    });
    frame(cx);
    view.update(cx, |view, cx| view.confirmed(cx));
    wait(cx, &view, |view| {
        !view.busy && view.dialogs.confirm.is_none()
    });
    git(&repo, &["tag", "v1", &oldest]);
    view.update(cx, |view, cx| view.refresh(cx));
    view.update(cx, |view, cx| view.show_page(Page::Tags, cx));
    wait(cx, &view, |view| {
        view.history.opened.is_none()
            && view.history.hosted.is_some()
            && view.refs().iter().any(|r| r.name == "v1")
    });
    // An unfolded release lists its commits; one opens like in the history.
    view.update(cx, |view, cx| view.select_tag("v1".into(), cx));
    wait(cx, &view, |view| {
        view.history.tag.as_ref().is_some_and(
            |(_, release)| matches!(&release.commits, Some(Ok(commits)) if !commits.is_empty()),
        )
    });
    view.update(cx, |view, cx| {
        view.history.release_tab = 1;
        cx.notify();
    });
    frame(cx);
    view.update(cx, |view, cx| {
        view.open_commit(oldest.clone(), "one".into(), cx);
    });
    wait(cx, &view, |view| view.shown.text.is_some());
    frame(cx);
    remove_when_idle(cx, &repo);
}

#[gpui_kit::test]
async fn edits_a_file_and_guards_unsaved_text(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let repo: PathBuf = std::env::temp_dir().join(format!("keel edit {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&repo);
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.rs"), "one\r\ntwo\r\n").unwrap();
    std::fs::write(repo.join("b.rs"), "b\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "one"]);
    std::fs::write(repo.join("a.rs"), "one\r\nnew\r\ntwo\r\n").unwrap();
    std::fs::write(repo.join("b.rs"), "b2\n").unwrap();

    cx.update(gpui_kit::init);
    let path = repo.clone();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let filled = slot.clone();
    let (window, _) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                let view =
                    cx.new(|cx| RepoView::new(Git::new(isolation(), None), path, window, cx));
                *filled.borrow_mut() = Some(view.clone());
                view
            })
        })
        .await
        .unwrap();
    let view = slot.borrow().clone().unwrap();
    let frame = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
    };
    let file = PathBuf::from("a.rs");
    wait(cx, &view, |view| view.changes().len() == 2);
    view.update(cx, |view, cx| view.select(file.clone(), Area::Unstaged, cx));
    wait(cx, &view, |view| view.shown.content.is_some());
    view.update(cx, |view, cx| view.set_editing(file.clone(), true, cx));
    frame(cx);

    let type_text = |cx: &mut TestAppContext, text: &'static str| {
        cx.update_window(window, |_, window, cx| {
            let editor = view.read(cx).edits.editors[&file].editor.clone();
            editor.update(cx, |state, cx| state.replace_all(text, window, cx));
        })
        .unwrap();
        cx.run_until_parked();
    };
    cx.update(|cx| {
        let editing = &view.read(cx).edits.editors[&file];
        assert_eq!(editing.editor.read(cx).value(), "one\nnew\ntwo\n");
        assert_eq!(editing.base_editor.read(cx).value(), "one\ntwo\n");
        assert!(!editing.dirty);
    });
    type_text(cx, "one\nmine\ntwo\n");
    cx.update(|cx| assert_eq!(view.read(cx).unsaved(), Some(file.clone())));
    cx.executor().advance_clock(Duration::from_millis(200));
    frame(cx);

    // What is typed survives a quit: taken out, then put back in a new editor.
    let kept = cx.update(|cx| view.read(cx).drafts(cx));
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].text, "one\nmine\ntwo\n");
    view.update(cx, |view, _| {
        view.edits.editors.clear();
        view.restore(kept);
        assert_eq!(view.unsaved(), Some("a.rs".into()));
    });
    frame(cx);
    cx.update(|cx| {
        let editing = &view.read(cx).edits.editors[&file];
        assert_eq!(editing.editor.read(cx).value(), "one\nmine\ntwo\n");
        assert!(editing.dirty);
    });

    // A draft of a file without changes can still be dropped.
    view.update(cx, |view, cx| {
        let draft = crate::config::Draft {
            repo: view.path.clone(),
            file: "gone.rs".into(),
            text: "typed".into(),
            disk: String::new(),
        };
        let mine = std::mem::take(&mut view.edits.editors);
        view.restore(vec![draft]);
        view.block_close(cx);
        assert!(matches!(view.dialogs.confirm, Some(Confirm::DropEdits(_))));
        view.confirmed(cx);
        assert_eq!(view.unsaved(), None);
        view.edits.editors = mine;
        view.select("a.rs".into(), Area::Unstaged, cx);
    });
    wait(cx, &view, |view| view.shown.content.is_some());
    frame(cx);

    // Looking at another file keeps the text.
    view.update(cx, |view, cx| {
        view.select("b.rs".into(), Area::Unstaged, cx)
    });
    wait(cx, &view, |view| view.shown.content.is_some());
    frame(cx);
    view.update(cx, |view, cx| view.block_close(cx));
    wait(cx, &view, |view| view.shown.content.is_some());
    frame(cx);

    // Changed underneath: asked first, then written with the old line endings.
    std::fs::write(repo.join("a.rs"), "theirs\r\n").unwrap();
    view.update(cx, |view, cx| view.save_edit(file.clone(), false, cx));
    cx.update(|cx| {
        assert!(matches!(
            view.read(cx).dialogs.confirm,
            Some(Confirm::Overwrite(_))
        ))
    });
    assert_eq!(std::fs::read(repo.join("a.rs")).unwrap(), b"theirs\r\n");
    view.update(cx, |view, cx| view.confirmed(cx));
    assert_eq!(
        std::fs::read(repo.join("a.rs")).unwrap(),
        b"one\r\nmine\r\ntwo\r\n"
    );
    cx.update(|cx| assert_eq!(view.read(cx).unsaved(), None));

    // Without unsaved text the editor follows the file.
    std::fs::write(repo.join("a.rs"), "outside\r\n").unwrap();
    view.update(cx, |view, cx| view.refresh(cx));
    for _ in 0..500 {
        frame(cx);
        let value = cx.update(|cx| {
            view.read(cx)
                .edits
                .editors
                .get(&file)
                .map(|editing| editing.editor.read(cx).value())
        });
        if value.as_deref() == Some("outside\n") {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    cx.update(|cx| {
        let value = view.read(cx).edits.editors[&file].editor.read(cx).value();
        assert_eq!(value, "outside\n");
    });

    // Tabs, trailing blanks and a missing final newline survive a save.
    std::fs::write(repo.join("b.rs"), "a\tb  \n\n\tlast ").unwrap();
    let file = PathBuf::from("b.rs");
    view.update(cx, |view, cx| view.refresh(cx));
    view.update(cx, |view, cx| view.select(file.clone(), Area::Unstaged, cx));
    view.update(cx, |view, cx| view.set_editing(file.clone(), true, cx));
    wait(cx, &view, |view| {
        view.shown
            .versions
            .as_ref()
            .is_some_and(|(of, _)| *of == file)
    });
    frame(cx);
    cx.update(|cx| {
        let editor = view.read(cx).edits.editors[&file].editor.read(cx);
        assert_eq!(editor.value(), "a\tb  \n\n\tlast ");
        assert_eq!(editor.language_name(), "rs");
    });
    cx.update_window(window, |_, window, cx| {
        let editor = view.read(cx).edits.editors[&file].editor.clone();
        editor.update(cx, |state, cx| {
            state.replace_all("a\tc  \n\n\tlast ", window, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    view.update(cx, |view, cx| view.save_edit(file.clone(), false, cx));
    assert_eq!(
        std::fs::read(repo.join("b.rs")).unwrap(),
        b"a\tc  \n\n\tlast "
    );
    remove_when_idle(cx, &repo);
}

#[gpui_kit::test]
async fn merges_resolves_a_conflict_and_rebases(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let repo: PathBuf = std::env::temp_dir().join(format!("keel merge {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&repo);
    std::fs::create_dir_all(&repo).unwrap();
    let commit = |text: &str, message: &str| {
        std::fs::write(repo.join("f.txt"), text).unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", message]);
    };
    git(&repo, &["init", "-q", "-b", "main"]);
    commit("a\nb\nc\n", "base");
    git(&repo, &["switch", "-q", "-c", "side"]);
    commit("a\ntheirs\nc\n", "theirs");
    git(&repo, &["switch", "-q", "main"]);
    commit("a\nmine\nc\n", "mine");

    cx.update(gpui_kit::init);
    let path = repo.clone();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let filled = slot.clone();
    let (window, _) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                let view =
                    cx.new(|cx| RepoView::new(Git::new(isolation(), None), path, window, cx));
                *filled.borrow_mut() = Some(view.clone());
                view
            })
        })
        .await
        .unwrap();
    let view = slot.borrow().clone().unwrap();
    let frame = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
    };
    wait(cx, &view, |view| view.state.is_some());

    view.update(cx, |view, cx| {
        view.open_merge("refs/heads/side".into(), "side".into(), cx)
    });
    wait(cx, &view, |view| {
        view.dialogs
            .merge
            .as_ref()
            .is_some_and(|d| d.preview.is_some())
    });
    // The first file's diff comes up by itself.
    wait(cx, &view, |view| view.shown.text.is_some());
    frame(cx);
    view.update(cx, |view, cx| view.run_merge(cx));
    wait(cx, &view, |view| !view.busy && view.operation_under_way());

    let file = PathBuf::from("f.txt");
    view.update(cx, |view, cx| view.select(file.clone(), Area::Unstaged, cx));
    wait(cx, &view, |view| view.dialogs.conflict.is_some());
    frame(cx);
    pick(cx, &view, Some(DiffConflictResolution::Incoming));
    pick(cx, &view, None);
    pick(cx, &view, Some(DiffConflictResolution::Both));
    frame(cx);
    view.update(cx, |view, cx| view.resolve_file(cx));
    wait(cx, &view, |view| {
        !view.busy && view.listed(Area::Staged).len() == 1 && view.dialogs.conflict.is_none()
    });
    assert_eq!(
        std::fs::read_to_string(repo.join("f.txt")).unwrap(),
        "a\nmine\ntheirs\nc\n"
    );
    // Git's merge message is waiting in the commit field.
    frame(cx);
    cx.update(|cx| {
        let message = view.read(cx).message.read(cx).value();
        assert!(message.starts_with("Merge branch 'side'"), "{message}");
    });
    // The edited message is the one committed, and the field is empty after.
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| {
            view.message
                .clone()
                .update(cx, |field, cx| field.set_value("custom", window, cx));
            view.continue_operation(keel_git::Operation::Merge, window, cx);
        });
    })
    .unwrap();
    wait(cx, &view, |view| !view.busy && !view.operation_under_way());
    frame(cx);
    assert_eq!(
        Git::new(isolation(), None).message(&repo, "HEAD").unwrap(),
        "custom"
    );
    cx.update(|cx| assert_eq!(view.read(cx).message.read(cx).value(), ""));

    // Interactive rebase of the last commit: reword it.
    commit("a\nlast\nc\n", "typo");
    let head = Git::new(isolation(), None)
        .log(&repo, &[], &keel_git::Search::None, 1)
        .unwrap()
        .remove(0)
        .oid;
    view.update(cx, |view, cx| view.open_rebase(head, cx));
    wait(cx, &view, |view| view.dialogs.rebase.is_some());
    frame(cx);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| {
            view.set_action(0, keel_git::RebaseAction::Reword, window, cx);
            let field = view
                .dialogs
                .rebase
                .as_ref()
                .unwrap()
                .messages
                .values()
                .next();
            field
                .unwrap()
                .clone()
                .update(cx, |field, cx| field.set_value("fixed", window, cx));
        });
        window.render_frame(cx);
        view.update(cx, |view, cx| view.run_rebase(cx));
    })
    .unwrap();
    wait(cx, &view, |view| !view.busy);
    let git = Git::new(isolation(), None);
    assert_eq!(git.message(&repo, "HEAD").unwrap(), "fixed");

    // New files in folders: the tree, a closed folder, and the flat list.
    std::fs::create_dir_all(repo.join("sub/dir")).unwrap();
    std::fs::write(repo.join("sub/dir/new.txt"), "n").unwrap();
    view.update(cx, |view, cx| view.refresh(cx));
    wait(cx, &view, |view| view.listed(Area::Unstaged).len() == 1);
    frame(cx);
    view.update(cx, |view, cx| {
        view.closed
            .insert((super::tree::List::Unstaged, "sub".into()));
        cx.notify();
    });
    frame(cx);
    view.update(cx, |view, cx| {
        view.prefs.as_list = true;
        cx.notify();
    });
    frame(cx);
    remove_when_idle(cx, &repo);
}

#[gpui_kit::test]
async fn shows_the_past_of_a_file_and_manages_worktrees(cx: &mut TestAppContext) {
    use super::extra::Shown;
    use super::history::{Page, Purpose};

    cx.executor().allow_parking();
    let root: PathBuf = std::env::temp_dir().join(format!("keel past {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("f.txt"), "one\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    std::fs::write(repo.join("f.txt"), "one\ntwo\n").unwrap();

    cx.update(gpui_kit::init);
    let path = repo.clone();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let filled = slot.clone();
    let (window, _) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                let view =
                    cx.new(|cx| RepoView::new(Git::new(isolation(), None), path, window, cx));
                *filled.borrow_mut() = Some(view.clone());
                view
            })
        })
        .await
        .unwrap();
    let view = slot.borrow().clone().unwrap();
    let frame = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
    };
    wait(cx, &view, |view| view.state.is_some());

    let file = PathBuf::from("f.txt");
    view.update(cx, |view, cx| view.select(file.clone(), Area::Unstaged, cx));
    wait(cx, &view, |view| view.shown.content.is_some());
    frame(cx);
    view.update(cx, |view, cx| view.show_blame(file.clone(), None, cx));
    wait(
        cx,
        &view,
        |view| matches!(&view.dialogs.inspect, Some(i) if matches!(&i.shown, Shown::Blame(Some(Ok(lines))) if lines.len() == 2)),
    );
    frame(cx);
    view.update(cx, |view, cx| view.show_file_history(file.clone(), cx));
    wait(cx, &view, |view| view.shown.content.is_some());
    frame(cx);
    // A refresh must not take the old version off the screen.
    view.update(cx, |view, cx| view.refresh(cx));
    cx.run_until_parked();
    frame(cx);
    view.update(cx, |view, cx| view.close_inspect(cx));
    wait(cx, &view, |view| {
        view.shown.selected.is_some() && view.shown.content.is_some()
    });

    view.update(cx, |view, cx| view.show_page(Page::Worktrees, cx));
    wait(cx, &view, |view| view.worktrees().len() == 1);
    let other = root.join("other");
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| {
            view.ask(Purpose::Worktree, window, cx);
            let ask = view.history.ask.as_ref().unwrap();
            let (name, note) = (ask.name.clone(), ask.note.clone());
            name.update(cx, |name, cx| name.set_value("side", window, cx));
            let folder = other.display().to_string();
            note.update(cx, |note, cx| note.set_value(folder, window, cx));
            // Asking for a new branch is the option.
            view.history.ask.as_mut().unwrap().option = true;
            view.answer(cx);
        });
    })
    .unwrap();
    wait(cx, &view, |view| !view.busy && view.worktrees().len() == 2);
    frame(cx);
    // The bar acts on the chosen worktree only.
    let find = |cx: &mut TestAppContext, id: &'static str| {
        cx.update_window(window, |_, window, _| window.try_find(id).is_some())
            .unwrap()
    };
    let press = |cx: &mut TestAppContext, id: &'static str| {
        cx.update_window(window, |_, window, cx| window.click(id, cx))
            .unwrap();
        cx.run_until_parked();
        frame(cx);
    };
    assert!(!find(cx, "lock-tree"));
    let visual = &mut VisualTestContext::from_window(window, cx);
    let row = visual.debug_bounds("row-side").expect("no row");
    visual.simulate_click(row.center(), Modifiers::default());
    frame(cx);
    assert!(find(cx, "open-tree") && find(cx, "remove-tree"));
    for locked in [true, false] {
        press(cx, "lock-tree");
        wait(cx, &view, |view| {
            !view.busy && view.worktrees()[1].locked.is_some() == locked
        });
        frame(cx);
    }

    // The search of the history opens in the row of the tabs. Closed, it
    // searches for nothing.
    view.update(cx, |view, cx| view.show_page(Page::History, cx));
    wait(cx, &view, |view| view.commits().len() == 1);
    frame(cx);
    assert!(!find(cx, "close-history-search"));
    press(cx, "history-search");
    let visual = &mut VisualTestContext::from_window(window, cx);
    visual.simulate_input("nowhere");
    visual.simulate_keystrokes("enter");
    wait(cx, &view, |view| view.commits().is_empty());
    frame(cx);
    press(cx, "close-history-search");
    wait(cx, &view, |view| view.commits().len() == 1);
    frame(cx);
    assert!(find(cx, "history-search"));

    // An opened commit can have the whole height, and give it back.
    view.update(cx, |view, cx| {
        let commit = view.commits()[0].clone();
        view.open_commit(commit.oid, commit.subject, cx);
    });
    wait(cx, &view, |view| view.shown.text.is_some());
    frame(cx);
    for listed in [false, true] {
        press(cx, "fold");
        let visual = &mut VisualTestContext::from_window(window, cx);
        assert_eq!(visual.debug_bounds("commit-row-0").is_some(), listed);
    }

    // The reflog acts on the opened entry, and can fold its list as well.
    view.update(cx, |view, cx| view.show_page(Page::Reflog, cx));
    wait(cx, &view, |view| !view.reflog().is_empty());
    frame(cx);
    assert!(!find(cx, "reflog-reset"));
    let visual = &mut VisualTestContext::from_window(window, cx);
    let row = visual.debug_bounds("reflog-row-0").expect("no row");
    visual.simulate_click(row.center(), Modifiers::default());
    wait(cx, &view, |view| view.shown.text.is_some());
    frame(cx);
    assert!(find(cx, "reflog-branch"));
    let visual = &mut VisualTestContext::from_window(window, cx);
    assert_eq!(
        visual.debug_bounds("reflog-row-0").unwrap().top(),
        row.top()
    );
    press(cx, "reflog-reset");
    view.update(cx, |view, _| {
        assert!(matches!(
            view.dialogs.confirm.take(),
            Some(Confirm::Reset { .. })
        ));
    });
    frame(cx);
    for listed in [false, true] {
        press(cx, "fold");
        let visual = &mut VisualTestContext::from_window(window, cx);
        assert_eq!(visual.debug_bounds("reflog-row-0").is_some(), listed);
    }

    // The tools of the history are as tall as the tabs, which are alone in
    // their row on the page of the reflog.
    let row = |cx: &mut TestAppContext| {
        let visual = &mut VisualTestContext::from_window(window, cx);
        visual
            .debug_bounds("page-bar")
            .expect("no tabs")
            .size
            .height
    };
    let tabs = row(cx);
    view.update(cx, |view, cx| view.show_page(Page::History, cx));
    wait(cx, &view, |view| view.commits().len() == 1);
    frame(cx);
    let tool = cx
        .update_window(window, |_, window, _| {
            window.find("history-search").bounds().size.height
        })
        .unwrap();
    assert_eq!((tool, row(cx)), (tabs, tabs));
    press(cx, "history-search");
    assert_eq!(row(cx), tabs);
    press(cx, "close-history-search");

    // A menu offers the tabs only while some do not fit.
    for (width, menu) in [(1600., false), (600., true), (1600., false)] {
        let visual = &mut VisualTestContext::from_window(window, cx);
        visual.simulate_resize(size(px(width), px(800.)));
        for _ in 0..4 {
            frame(cx);
        }
        assert_eq!(find(cx, "all-pages"), menu, "at {width}");
    }

    let tree = keel_git::normalize(&other);
    view.update(cx, |view, cx| view.remove_worktree(tree, false, cx));
    wait(cx, &view, |view| !view.busy && view.worktrees().len() == 1);
    view.update(cx, |view, cx| view.show_page(Page::Submodules, cx));
    frame(cx);
    // The explorer shows a file; a second click hides it again.
    view.update(cx, |view, cx| view.show_page(Page::Files, cx));
    wait(cx, &view, |view| view.files() == [PathBuf::from("f.txt")]);
    view.update(cx, |view, cx| view.choose_file("f.txt".into(), cx));
    wait(cx, &view, |view| view.shown.content.is_some());
    frame(cx);
    // The bar has room for all, so nothing is left for its menu.
    assert!(find(cx, "sparse") && find(cx, "view-toggle"));
    assert!(!find(cx, "explorer-bar more button 0"));
    // The buttons have their text where there is room, and only their icon
    // where there is none; neither moves to the menu for that.
    for (width, texts) in [
        (600., [true, true]),
        (LIST_WIDTH, [false, false]),
        (600., [true, true]),
        (LIST_WIDTH, [false, false]),
    ] {
        view.update(cx, |view, cx| view.show_page(Page::Submodules, cx));
        frame(cx);
        cx.update(|cx| {
            let panes = cx.default_global::<Panes>();
            panes.0.insert("files".into(), width);
        });
        view.update(cx, |view, cx| view.show_page(Page::Files, cx));
        for _ in 0..4 {
            frame(cx);
        }
        let found = ["sparse", "view-toggle"].map(|id| {
            let size = cx
                .update_window(window, |_, window, _| window.find(id).bounds().size)
                .unwrap();
            size.width > size.height * 1.5
        });
        assert_eq!(found, texts, "at {width}");
        assert!(!find(cx, "explorer-bar more button 0"), "at {width}");
    }
    cx.update(|cx| cx.default_global::<Panes>().0.clear());
    // Not even the longest name of a branch changes that.
    let long = format!("feature/{}", "long-name-".repeat(8));
    git(&repo, &["branch", &long]);
    view.update(cx, |view, cx| view.refresh(cx));
    wait(cx, &view, |view| view.refs().iter().any(|r| r.name == long));
    let full = format!("refs/heads/{long}");
    view.update(cx, |view, cx| view.choose_rev(Some(full), cx));
    wait(cx, &view, |view| !view.files().is_empty());
    frame(cx);
    frame(cx);
    assert!(find(cx, "remote-rev-button") && find(cx, "view-toggle"));
    assert!(!find(cx, "explorer-bar more button 0"));
    view.update(cx, |view, cx| view.choose_rev(None, cx));
    wait(cx, &view, |view| view.files() == [PathBuf::from("f.txt")]);
    view.update(cx, |view, cx| view.choose_file("f.txt".into(), cx));
    wait(cx, &view, |view| view.shown.content.is_some());
    frame(cx);
    // Another page and back: the list and the chosen file are there at once,
    // also after a refresh that did not read them.
    view.update(cx, |view, cx| view.show_page(Page::Worktrees, cx));
    // Spoilt on purpose: it is good again once the refresh has landed.
    view.update(cx, |view, cx| {
        view.state.as_mut().unwrap().worktrees = Err(String::new());
        view.refresh(cx);
    });
    wait(cx, &view, |view| !view.worktrees().is_empty());
    view.update(cx, |view, cx| {
        assert_eq!(view.files(), [PathBuf::from("f.txt")]);
        view.show_page(Page::Files, cx);
        assert_eq!(view.file, Some("f.txt".into()));
        assert!(view.shown.content.is_some() && view.file_view.is_some());
    });
    frame(cx);
    cx.update(|cx| assert!(view.read(cx).file_view.is_some()));
    view.update(cx, |view, cx| view.show_file_history("f.txt".into(), cx));
    wait(cx, &view, |view| view.shown.content.is_some());
    view.update(cx, |view, cx| view.choose_revision(0, cx));
    cx.update(|cx| assert!(view.read(cx).shown.content.is_none()));
    view.update(cx, |view, cx| view.close_inspect(cx));
    wait(cx, &view, |view| {
        matches!(view.shown.content, Some(Content::Source(..)))
    });
    frame(cx);
    view.update(cx, |view, cx| view.choose_file("f.txt".into(), cx));
    cx.update(|cx| assert!(view.read(cx).file.is_none()));
    // A new file joins the tree, and Markdown is drawn rendered and as text.
    std::fs::write(
        repo.join("readme.md"),
        "# Title\n\n[web](https://example.com)\n",
    )
    .unwrap();
    view.update(cx, |view, cx| view.refresh(cx));
    wait(cx, &view, |view| view.files().len() == 2);
    frame(cx);
    let tree = |cx: &mut TestAppContext| {
        cx.update(|cx| view.read(cx).file_rows.as_ref().unwrap().1.clone())
    };
    // Drawing again builds nothing; only another kind of list does.
    let built = tree(cx);
    assert_eq!(built.len(), 2);
    frame(cx);
    assert!(std::rc::Rc::ptr_eq(&built, &tree(cx)));
    view.update(cx, |view, cx| {
        view.prefs.as_list = true;
        cx.notify();
    });
    frame(cx);
    assert!(!std::rc::Rc::ptr_eq(&built, &tree(cx)));
    view.update(cx, |view, cx| view.choose_file("readme.md".into(), cx));
    wait(cx, &view, |view| view.shown.content.is_some());
    frame(cx);
    // The outline starts folded; the bar with the file's name opens it.
    cx.update_window(window, |_, window, cx| window.click("collapse", cx))
        .unwrap();
    cx.update(|cx| assert!(!view.read(cx).rendering.outline_folded));
    view.update(cx, |view, cx| {
        view.rendering.raw_markdown = true;
        cx.notify();
    });
    frame(cx);
    // The diff of a Markdown file carries its text, to be shown rendered.
    view.update(cx, |view, cx| {
        view.history.page = Page::Changes;
        view.select("readme.md".into(), Area::Unstaged, cx);
    });
    wait(cx, &view, |view| {
        matches!(view.shown.content, Some(Content::Text(_, Some(_))))
    });
    frame(cx);
    view.update(cx, |view, cx| {
        view.rendering.rendered_diff = true;
        cx.notify();
    });
    frame(cx);
    view.update(cx, |view, cx| view.set_split(true, cx));
    frame(cx);
    // Two long versions side by side: scrolling one takes the other along.
    let long = "A paragraph.\n\n".repeat(200);
    std::fs::write(repo.join("readme.md"), &long).unwrap();
    git(&repo, &["add", "readme.md"]);
    git(&repo, &["commit", "-m", "Readme"]);
    std::fs::write(repo.join("readme.md"), format!("New.\n\n{long}")).unwrap();
    view.update(cx, |view, cx| {
        view.shown.selected = None;
        view.shown.text = None;
        view.refresh(cx);
    });
    wait(cx, &view, |view| {
        view.changes().iter().any(|change| {
            change.path == std::path::Path::new("readme.md")
                && change.unstaged == Some(keel_git::Kind::Modified)
        })
    });
    view.update(cx, |view, cx| {
        view.select("readme.md".into(), Area::Unstaged, cx)
    });
    wait(cx, &view, |view| view.shown.text.is_some());
    for _ in 0..3 {
        cx.run_until_parked();
        frame(cx);
    }
    let lists = cx.update(|cx| {
        let text = view.read(cx).shown.text.as_ref().unwrap();
        text.preview.as_ref().unwrap().lists(cx).unwrap()
    });
    cx.update(|cx| {
        let text = view.read(cx).shown.text.as_ref().unwrap();
        assert!(text.preview.as_ref().unwrap().marks(cx, "New."));
    });
    // The wheel over the old side, with nothing else asking for a new frame.
    cx.update_window(window, |_, window, cx| {
        let position = lists[0].viewport_bounds().center();
        window.dispatch_event(
            ScrollEvent {
                position,
                delta: ScrollDelta::Pixels(point(px(0.), px(-300.))),
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
    })
    .unwrap();
    // Without `refresh`: only what the scroll itself made dirty is drawn again.
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
    }
    assert!(lists[0].scroll_px_offset_for_scrollbar().y < px(-100.));
    assert!(lists[1].scroll_px_offset_for_scrollbar().y < px(-100.));
    // A schema is rendered too, as a tree with what changed marked.
    let xsd = |name: &str| {
        format!(
            "<schema xmlns=\"http://www.w3.org/2001/XMLSchema\"><complexType name=\"T\">\
             <sequence><element name=\"{name}\"/></sequence></complexType></schema>"
        )
    };
    std::fs::write(repo.join("a.xsd"), xsd("old")).unwrap();
    git(&repo, &["add", "a.xsd"]);
    git(&repo, &["commit", "-m", "Schema"]);
    std::fs::write(repo.join("a.xsd"), xsd("new")).unwrap();
    view.update(cx, |view, cx| view.refresh(cx));
    wait(cx, &view, |view| {
        view.changes()
            .iter()
            .any(|change| change.path == std::path::Path::new("a.xsd"))
    });
    view.update(cx, |view, cx| {
        view.select("a.xsd".into(), Area::Unstaged, cx)
    });
    wait(cx, &view, |view| {
        matches!(
            view.shown.content,
            Some(Content::Text(_, Some(Rendered::Schema(_))))
        )
    });
    frame(cx);
    cx.update(|cx| {
        let Some(Content::Text(_, Some(Rendered::Schema(schema)))) = &view.read(cx).shown.content
        else {
            panic!("no tree");
        };
        let rows = crate::view::xsd::rows(schema, &|_| false);
        let marked = |name: &str, mark| rows.iter().any(|r| r.name == name && r.mark == mark);
        assert!(marked("new", Mark::Added) && marked("old", Mark::Removed));
        // No sides to compare for a tree.
        assert!(view.read(cx).shown.text.as_ref().unwrap().preview.is_none());
    });
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn pull_asks_before_it_stashes(cx: &mut TestAppContext) {
    use keel_git::{Action, PullMode};

    cx.executor().allow_parking();
    let root: PathBuf = std::env::temp_dir().join(format!("keel stash {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (origin, repo) = (root.join("origin"), root.join("repo"));
    std::fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "-q", "-b", "main"]);
    std::fs::write(origin.join("f.txt"), "one\n").unwrap();
    git(&origin, &["add", "."]);
    git(&origin, &["commit", "-q", "-m", "first"]);
    git(&root, &["clone", "-q", "origin", "repo"]);
    std::fs::write(origin.join("f.txt"), "two\n").unwrap();
    git(&origin, &["commit", "-q", "-am", "second"]);
    std::fs::write(repo.join("f.txt"), "mine\n").unwrap();

    cx.update(gpui_kit::init);
    let path = repo.clone();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let filled = slot.clone();
    let (window, _) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                let view =
                    cx.new(|cx| RepoView::new(Git::new(isolation(), None), path, window, cx));
                *filled.borrow_mut() = Some(view.clone());
                view
            })
        })
        .await
        .unwrap();
    let view = slot.borrow().clone().unwrap();
    wait(cx, &view, |view| view.state.is_some());
    let pull = Action::PullHere {
        mode: PullMode::FfOnly,
        stash: false,
    };
    view.update(cx, |view, cx| view.command(pull, cx));
    wait(cx, &view, |view| {
        matches!(view.dialogs.confirm, Some(Confirm::StashFirst(..)))
    });
    view.update(cx, |view, cx| view.confirmed(cx));
    // Both sides changed the line: conflicts, and git keeps the stash.
    wait(cx, &view, |view| {
        !view.busy && view.conflicted(&"f.txt".into()) && view.stash_list().len() == 1
    });
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    view.update(cx, |view, cx| {
        view.dialogs.confirm = None;
        view.git.take_side(&repo, "f.txt".as_ref(), true).unwrap();
        view.refresh(cx);
    });
    wait(cx, &view, |view| !view.conflicted(&"f.txt".into()));
    // The stash git kept is offered for deletion.
    view.update(cx, |view, cx| assert!(view.operation_bar(cx).is_some()));
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    remove_when_idle(cx, &root);
}

/// Buttons that throw something away only ask. Cancel leaves all as it was;
/// yes does it.
#[gpui_kit::test]
async fn destructive_actions_wait_for_yes(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root: PathBuf = std::env::temp_dir().join(format!("keel ask {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (origin, repo, tree) = (root.join("origin"), root.join("repo"), root.join("tree"));
    std::fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "-q", "--bare", "-b", "main"]);
    git(&root, &["clone", "-q", "origin", "repo"]);
    let write = |name: &str, text: &str| std::fs::write(repo.join(name), text).unwrap();
    write("f.txt", "one\n");
    write("g.txt", "one\n");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    git(&repo, &["push", "-q", "-u", "origin", "HEAD:main"]);
    // `topic` has a commit of its own, so it goes only when forced.
    git(&repo, &["switch", "-q", "-c", "topic"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "unmerged"]);
    git(&repo, &["switch", "-q", "main"]);
    git(&repo, &["tag", "v1"]);
    git(&repo, &["worktree", "add", "-q", "../tree", "-b", "tree"]);
    write("g.txt", "stashed\n");
    git(&repo, &["stash", "push", "-q"]);
    // Ahead of and behind the remote: only a forced push gets through.
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "published"]);
    git(&repo, &["push", "-q"]);
    git(
        &repo,
        &[
            "commit",
            "-q",
            "--amend",
            "--allow-empty",
            "-m",
            "rewritten",
        ],
    );
    write("f.txt", "mine\n");
    write("g.txt", "mine\n");

    cx.update(gpui_kit::init);
    let path = repo.clone();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let filled = slot.clone();
    let (window, _) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                let view =
                    cx.new(|cx| RepoView::new(Git::new(isolation(), None), path, window, cx));
                *filled.borrow_mut() = Some(view.clone());
                view
            })
        })
        .await
        .unwrap();
    let view = slot.borrow().clone().unwrap();
    let frame = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
    };
    // A click clears the selection, so it is made anew for each one.
    let select_line = |cx: &mut TestAppContext| {
        // Another file's diff may still be on screen while this one is read.
        wait(cx, &view, |view| {
            !view.busy
                && view
                    .shown
                    .text
                    .as_ref()
                    .is_some_and(|text| text.patch.ends_with(b"+mine\n"))
                && view.shown.selected == Some(("g.txt".into(), Area::Unstaged))
        });
        frame(cx);
        view.update(cx, |view, cx| {
            let diff = view.shown.text.as_ref().unwrap();
            let range = DiffLineRange::new(diff.file.clone(), DiffSide::Modified, 1, 1);
            diff.state
                .clone()
                .update(cx, |state, cx| state.set_selected_lines(Some(range), cx));
            cx.notify();
        });
        frame(cx);
    };
    // Clicks `button`, or the first row's if it has one per row.
    let click = |cx: &mut TestAppContext, button: &'static str| {
        // The button shows up, and becomes active, a few frames after what it
        // acts on.
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if button == "discard-lines" {
                select_line(cx);
            }
            frame(cx);
            cx.update_window(window, |_, window, cx| {
                if window.try_find(button).is_some() {
                    return window.click(button, cx);
                }
                let row = (0..8usize)
                    .map(|index| (button, index))
                    .find(|&id| window.try_find(id).is_some());
                if let Some(id) = row {
                    window.click(id, cx);
                }
            })
            .unwrap();
            cx.run_until_parked();
            if cx.update(|cx| view.read(cx).dialogs.confirm.is_some()) {
                break;
            }
            assert!(Instant::now() < deadline, "{button} did not ask");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let ran = |args: &[&str], dir: &std::path::Path| {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .envs(isolation())
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    };
    // Asked and cancelled, then asked and confirmed.
    let ask = |cx: &mut TestAppContext, button: &'static str, state: &dyn Fn() -> String| {
        let before = state();
        click(cx, button);
        view.update(cx, |view, cx| {
            view.dialogs.confirm = None;
            cx.notify();
        });
        assert_eq!(state(), before, "{button} acted without a yes");
        click(cx, button);
        view.update(cx, |view, cx| view.confirmed(cx));
        wait(cx, &view, |view| {
            !view.busy && view.dialogs.confirm.is_none()
        });
        assert_ne!(state(), before, "{button} did nothing");
    };
    wait(cx, &view, |view| view.changes().len() == 2);

    ask(cx, "discard", &|| {
        std::fs::read_to_string(repo.join("f.txt")).unwrap()
    });

    view.update(cx, |view, cx| {
        view.select("g.txt".into(), Area::Unstaged, cx)
    });
    wait(cx, &view, |view| view.shown.text.is_some());
    frame(cx);
    ask(cx, "discard-lines", &|| {
        std::fs::read_to_string(repo.join("g.txt")).unwrap()
    });

    ask(cx, "repo-force-push", &|| {
        ran(&["log", "-1", "--format=%s", "main"], &origin)
    });

    view.update(cx, |view, cx| view.show_page(Page::Branches, cx));
    wait(cx, &view, |view| {
        view.refs().iter().any(|r| r.name == "topic")
    });
    let topic = || ran(&["branch", "--list", "topic"], &repo);
    // A click selects a branch, a second one lets go of it; its tick is for
    // the history alone.
    let full = "refs/heads/topic";
    let row = view.update(cx, |view, _| {
        let mut branches = view
            .refs()
            .iter()
            .filter(|r| r.kind != keel_git::RefKind::Tag);
        branches.position(|r| r.full == full).unwrap()
    });
    let press = |cx: &mut TestAppContext, id: &'static str| {
        frame(cx);
        if id == "branch" {
            let visual = &mut VisualTestContext::from_window(window, cx);
            let row = visual.debug_bounds("branch-row-topic").expect("no row");
            visual.simulate_click(row.center(), Modifiers::default());
        } else {
            cx.update_window(window, |_, window, cx| window.click((id, row), cx))
                .unwrap();
        }
        cx.run_until_parked();
        view.update(cx, |view, _| {
            let chosen = view.selected_branch().map(|branch| branch.full.clone());
            (chosen, view.history.shown.contains(full))
        })
    };
    let chosen = Some(full.to_owned());
    assert_eq!(press(cx, "in-graph"), (None, true));
    assert_eq!(press(cx, "branch"), (chosen.clone(), true));
    assert_eq!(press(cx, "in-graph"), (chosen.clone(), false));
    assert_eq!(press(cx, "branch"), (None, false));
    assert_eq!(press(cx, "branch"), (chosen, false));
    click(cx, "delete");
    view.update(cx, |view, cx| view.confirmed(cx));
    wait(cx, &view, |view| {
        !view.busy && matches!(view.dialogs.confirm, Some(Confirm::DeleteBranch(_, true)))
    });
    assert!(!topic().is_empty(), "not forced unasked");
    view.update(cx, |view, cx| view.confirmed(cx));
    wait(cx, &view, |view| {
        !view.busy && view.dialogs.confirm.is_none()
    });
    assert_eq!(topic(), "");
    wait(cx, &view, |view| view.selected_branch().is_none());

    view.update(cx, |view, cx| view.show_page(Page::Tags, cx));
    wait(cx, &view, |view| view.refs().iter().any(|r| r.name == "v1"));
    view.update(cx, |view, cx| view.select_tag("v1".into(), cx));
    ask(cx, "delete-tag", &|| ran(&["tag"], &repo));

    view.update(cx, |view, cx| view.show_page(Page::Stashes, cx));
    wait(cx, &view, |view| view.stash_list().len() == 1);
    view.update(cx, |view, cx| {
        let stash = view.stash_list()[0].clone();
        view.toggle_commit(stash.oid, stash.message, cx);
    });
    wait(cx, &view, |view| view.history.opened.is_some());
    ask(cx, "drop", &|| ran(&["stash", "list"], &repo));

    view.update(cx, |view, cx| view.show_page(Page::Remotes, cx));
    wait(cx, &view, |view| view.remotes().len() == 1);
    let row = |cx: &mut TestAppContext, name: &'static str| {
        frame(cx);
        let visual = &mut VisualTestContext::from_window(window, cx);
        let row = visual.debug_bounds(name).expect("no row");
        visual.simulate_click(row.center(), Modifiers::default());
        cx.run_until_parked();
        view.update(cx, |view, _| {
            view.chosen(view.history.page).map(str::to_owned)
        })
    };
    assert_eq!(row(cx, "row-origin").as_deref(), Some("origin"));
    assert_eq!(row(cx, "row-origin"), None);
    assert_eq!(row(cx, "row-origin").as_deref(), Some("origin"));
    ask(cx, "remove-remote", &|| ran(&["remote"], &repo));

    // The window asks for a worktree once no server runs in it. Git refuses one
    // with changes, and then asks again before forcing.
    std::fs::write(tree.join("new"), "x").unwrap();
    let folder = keel_git::normalize(&tree);
    view.update(cx, |view, cx| view.confirm_removal(folder.clone(), cx));
    assert!(tree.join("new").exists());
    view.update(cx, |view, cx| view.confirmed(cx));
    wait(cx, &view, |view| {
        !view.busy && matches!(view.dialogs.confirm, Some(Confirm::RemoveWorktree(_, true)))
    });
    assert!(tree.join("new").exists(), "not forced unasked");
    view.update(cx, |view, cx| view.confirmed(cx));
    wait(cx, &view, |view| {
        !view.busy && view.dialogs.confirm.is_none()
    });
    assert!(!tree.exists());

    // In the middle of a merge: taking a side and aborting ask too.
    git(&repo, &["reset", "-q", "--hard"]);
    git(&repo, &["switch", "-q", "-c", "other"]);
    write("f.txt", "theirs\n");
    git(&repo, &["commit", "-q", "-am", "theirs"]);
    git(&repo, &["switch", "-q", "main"]);
    write("f.txt", "ours\n");
    git(&repo, &["commit", "-q", "-am", "ours"]);
    ran(&["merge", "other"], &repo);
    view.update(cx, |view, cx| view.show_page(Page::Changes, cx));
    view.update(cx, |view, cx| view.refresh(cx));
    wait(cx, &view, |view| view.conflicted(&"f.txt".into()));
    view.update(cx, |view, cx| {
        view.select("f.txt".into(), Area::Unstaged, cx)
    });
    let file = || std::fs::read_to_string(repo.join("f.txt")).unwrap();
    ask(cx, "take-incoming", &file);
    assert_eq!(file(), "theirs\n");
    ask(cx, "abort", &|| {
        ran(&["rev-parse", "-q", "--verify", "MERGE_HEAD"], &repo)
    });

    remove_when_idle(cx, &root);
}

/// Git cannot take apart the patch that stages a deletion or unstages a new
/// file, so no line actions are offered for them.
#[gpui_kit::test]
async fn whole_files_only_for_deleted_and_new_ones(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let repo: PathBuf = std::env::temp_dir().join(format!("keel whole {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&repo);
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    for name in ["changed", "deleted"] {
        std::fs::write(repo.join(name), "one\ntwo\n").unwrap();
    }
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    std::fs::write(repo.join("changed"), "one\nmore\n").unwrap();
    std::fs::remove_file(repo.join("deleted")).unwrap();
    std::fs::write(repo.join("added"), "one\ntwo\n").unwrap();
    git(&repo, &["add", "added"]);

    cx.update(gpui_kit::init);
    let path = repo.clone();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let filled = slot.clone();
    let (window, _) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                let view =
                    cx.new(|cx| RepoView::new(Git::new(isolation(), None), path, window, cx));
                *filled.borrow_mut() = Some(view.clone());
                view
            })
        })
        .await
        .unwrap();
    let view = slot.borrow().clone().unwrap();
    wait(cx, &view, |view| view.changes().len() == 3);
    for (file, area, side, by_line) in [
        ("changed", Area::Unstaged, DiffSide::Modified, true),
        ("deleted", Area::Unstaged, DiffSide::Original, false),
        ("added", Area::Staged, DiffSide::Modified, false),
    ] {
        view.update(cx, |view, cx| view.select(file.into(), area, cx));
        wait(cx, &view, |view| {
            view.shown.text.is_some() && view.shown.selected == Some((file.into(), area))
        });
        for select in [false, true] {
            cx.update_window(window, |_, window, cx| window.render_frame(cx))
                .unwrap();
            if select {
                view.update(cx, |view, cx| {
                    let diff = view.shown.text.as_ref().unwrap();
                    let range = DiffLineRange::new(diff.file.clone(), side, 1, 1);
                    diff.state
                        .clone()
                        .update(cx, |state, cx| state.set_selected_lines(Some(range), cx));
                    cx.notify();
                });
            }
        }
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.try_find("lines").is_some(), by_line, "{file}");
        })
        .unwrap();
    }
    remove_when_idle(cx, &repo);
}

#[gpui_kit::test]
async fn hides_secret_values_until_they_are_revealed(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let repo: PathBuf = std::env::temp_dir().join(format!("keel secrets {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&repo);
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join(".env"), "TOKEN=old-secret\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "one"]);
    std::fs::write(repo.join(".env"), "TOKEN=new-secret\n").unwrap();

    cx.update(gpui_kit::init);
    let path = repo.clone();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let filled = slot.clone();
    let (window, _) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                let view =
                    cx.new(|cx| RepoView::new(Git::new(isolation(), None), path, window, cx));
                *filled.borrow_mut() = Some(view.clone());
                view
            })
        })
        .await
        .unwrap();
    let view = slot.borrow().clone().unwrap();
    let frame = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
    };
    let diff = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let text = view.read(cx).shown.text.as_ref().unwrap();
            text.state.read(cx).files()[0]
                .source_lines()
                .map(|(_, line)| line.to_string())
                .collect::<String>()
        })
    };
    let toggle = |cx: &mut TestAppContext, path: Option<&str>| {
        view.update(cx, |view, cx| {
            view.shown.revealed = path.map(PathBuf::from);
            view.sync_redaction(cx);
        });
    };
    let file = PathBuf::from(".env");
    wait(cx, &view, |view| view.changes().len() == 1);

    view.update(cx, |view, cx| view.step(1, cx));
    wait(cx, &view, |view| view.shown.text.is_some());
    frame(cx);
    assert!(!diff(cx).contains("secret"));
    toggle(cx, Some(".env"));
    assert!(diff(cx).contains("new-secret"));

    // Editing needs the values shown, and hiding them again loses nothing.
    view.update(cx, |view, cx| view.set_editing(file.clone(), true, cx));
    frame(cx);
    let editor = cx.update(|cx| view.read(cx).edits.editors[&file].editor.clone());
    cx.update_window(window, |_, window, cx| {
        editor.update(cx, |state, cx| {
            state.replace_all("TOKEN=typed-secret\n", window, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    toggle(cx, None);
    frame(cx);
    assert!(view.update(cx, |view, cx| view.editor_view(cx).is_none()));
    assert!(!diff(cx).contains("secret"));
    view.update(cx, |view, cx| view.save_edit(file.clone(), false, cx));
    wait(cx, &view, |view| view.shown.text.is_some());
    let saved = std::fs::read_to_string(repo.join(".env")).unwrap();
    assert_eq!(saved, "TOKEN=typed-secret\n");

    // The explorer too, and revealing ends with another file.
    toggle(cx, Some(".env"));
    view.update(cx, |view, cx| view.show_page(Page::Files, cx));
    wait(cx, &view, |view| !view.files().is_empty());
    view.update(cx, |view, cx| view.choose_file(file.clone(), cx));
    wait(cx, &view, |view| view.shown.content.is_some());
    frame(cx);
    let shown = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let (_, state) = view.read(cx).file_view.as_ref().unwrap();
            state.read(cx).value().to_string()
        })
    };
    assert_eq!(shown(cx), "TOKEN=••••••••\n");
    toggle(cx, Some(".env"));
    frame(cx);
    assert_eq!(shown(cx), "TOKEN=typed-secret\n");

    remove_when_idle(cx, &repo);
}

#[gpui_kit::test]
async fn counts_a_long_history_after_listing_it(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let repo: PathBuf = std::env::temp_dir().join(format!("keel long {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&repo);
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    let commits: String = (1..=600)
        .map(|n| format!("commit refs/heads/main\ncommitter t <t@e> {n} +0000\ndata 1\nc\n"))
        .collect();
    let mut import = std::process::Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["fast-import", "--quiet"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::io::Write::write_all(&mut import.stdin.take().unwrap(), commits.as_bytes()).unwrap();
    assert!(import.wait().unwrap().success());

    cx.update(gpui_kit::init);
    let path = repo.clone();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let filled = slot.clone();
    cx.update(|cx| {
        gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
            let view = cx.new(|cx| RepoView::new(Git::new(isolation(), None), path, window, cx));
            *filled.borrow_mut() = Some(view.clone());
            view
        })
    })
    .await
    .unwrap();
    let view = slot.borrow().clone().unwrap();
    let listed = |view: &RepoView| match &view.history.commits {
        Some(Ok(graphed)) => (graphed.commits.len(), graphed.total),
        _ => (0, 0),
    };

    view.update(cx, |view, cx| view.show_page(Page::History, cx));
    wait(cx, &view, |view| listed(view) == (501, 600));

    // The next page reads further; the pager keeps its total meanwhile.
    view.update(cx, |view, cx| view.show_commits(1, cx));
    cx.update(|cx| assert_eq!(listed(view.read(cx)).1, 600));
    wait(cx, &view, |view| listed(view) == (600, 600));
    remove_when_idle(cx, &repo);
}

/// Chooses for the first conflict of the file shown, as its buttons do.
fn pick(cx: &mut TestAppContext, view: &Entity<RepoView>, choice: Option<DiffConflictResolution>) {
    let state = cx.update(|cx| {
        view.read(cx)
            .dialogs
            .conflict
            .as_ref()
            .unwrap()
            .state
            .clone()
    });
    state.update(cx, |state, cx| {
        let path = state.files()[0].path().clone();
        state.resolve_conflict(&path, 0, choice, cx);
    });
    cx.run_until_parked();
}

/// A repository in which merging left `name` in conflict, and a view on it
/// with that file selected.
async fn conflicted_view(
    cx: &mut TestAppContext,
    name: &str,
    [base, theirs, mine]: [&[u8]; 3],
) -> (PathBuf, Entity<RepoView>, gpui_kit::AnyWindowHandle) {
    cx.executor().allow_parking();
    let repo: PathBuf =
        std::env::temp_dir().join(format!("keel conflict {name} {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&repo);
    std::fs::create_dir_all(&repo).unwrap();
    let commit = |text: &[u8]| {
        std::fs::write(repo.join(name), text).unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "c"]);
    };
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "core.autocrlf", "false"]);
    commit(base);
    git(&repo, &["switch", "-q", "-c", "side"]);
    commit(theirs);
    git(&repo, &["switch", "-q", "main"]);
    commit(mine);
    let merge = std::process::Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["merge", "side"])
        .envs(isolation())
        .output()
        .unwrap();
    assert!(!merge.status.success(), "no conflict");

    cx.update(gpui_kit::init);
    let path = repo.clone();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let filled = slot.clone();
    let (window, _) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                let view =
                    cx.new(|cx| RepoView::new(Git::new(isolation(), None), path, window, cx));
                *filled.borrow_mut() = Some(view.clone());
                view
            })
        })
        .await
        .unwrap();
    let view = slot.borrow().clone().unwrap();
    wait(cx, &view, |view| view.state.is_some());
    let file = PathBuf::from(name);
    view.update(cx, |view, cx| view.select(file, Area::Unstaged, cx));
    wait(cx, &view, |view| {
        view.shown.versions.is_some() && view.shown.content.is_some()
    });
    (repo, view, window)
}

#[gpui_kit::test]
async fn conflict_keeps_crlf_and_non_utf8_bytes(cx: &mut TestAppContext) {
    let (repo, view, _) = conflicted_view(
        cx,
        "f.txt",
        [
            b"a\r\nb\r\n.\r\n.\r\n.\r\n\xff\r\n",
            b"a\r\ntheirs\r\n.\r\n.\r\n.\r\n\xff\r\n",
            b"a\r\nmine\r\n.\r\n.\r\n.\r\n\xff\r\n",
        ],
    )
    .await;
    pick(cx, &view, Some(DiffConflictResolution::Incoming));
    view.update(cx, |view, cx| view.resolve_file(cx));
    wait(cx, &view, |view| {
        !view.busy && view.dialogs.conflict.is_none()
    });
    assert_eq!(
        std::fs::read(repo.join("f.txt")).unwrap(),
        b"a\r\ntheirs\r\n.\r\n.\r\n.\r\n\xff\r\n"
    );
    remove_when_idle(cx, &repo);
}

#[gpui_kit::test]
async fn revealing_keeps_the_choices(cx: &mut TestAppContext) {
    let (repo, view, window) =
        conflicted_view(cx, ".env", [b"KEY=base\n", b"KEY=theirs\n", b"KEY=mine\n"]).await;
    let frame = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
    };
    let shown = |cx: &mut TestAppContext| {
        cx.update(|cx| view.read(cx).dialogs.conflict.as_ref().unwrap().masked)
    };
    frame(cx);
    assert!(shown(cx).is_some());
    pick(cx, &view, Some(DiffConflictResolution::Current));
    view.update(cx, |view, cx| {
        view.shown.revealed = Some(".env".into());
        cx.notify();
    });
    frame(cx);
    assert!(shown(cx).is_none());
    cx.update(|cx| {
        let choices = view.read(cx).dialogs.conflict.as_ref().unwrap().choices(cx);
        assert_eq!(choices, [Some(keel_git::Choice::Current)]);
    });
    remove_when_idle(cx, &repo);
}

#[gpui_kit::test]
async fn unclear_markers_show_no_conflict_view(cx: &mut TestAppContext) {
    let (repo, view, _) =
        conflicted_view(cx, "f.md", [b"base\n", b"Title\n=======\n", b"mine\n"]).await;
    cx.update(|cx| {
        let view = view.read(cx);
        assert!(view.dialogs.conflict.is_none());
        assert!(view.conflicted(&"f.md".into()));
    });
    remove_when_idle(cx, &repo);
}

/// Opens the merge editor for the selected file and waits for the reading.
fn open_three(cx: &mut TestAppContext, view: &Entity<RepoView>, window: gpui_kit::AnyWindowHandle) {
    view.update(cx, |view, cx| view.open_three(cx));
    wait(cx, view, |view| {
        view.dialogs.three_read.is_some() || view.dialogs.three.is_some()
    });
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    cx.run_until_parked();
}

fn accept(
    cx: &mut TestAppContext,
    view: &Entity<RepoView>,
    window: gpui_kit::AnyWindowHandle,
    choice: keel_git::Choice,
) {
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| view.three_accept(0, choice, window, cx));
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
async fn merge_editor_saves_the_result_with_its_line_endings(cx: &mut TestAppContext) {
    let (repo, view, window) = conflicted_view(
        cx,
        "saved.txt",
        [
            b"\xef\xbb\xbfa\r\nb\r\nz\r\n",
            b"\xef\xbb\xbfa\r\ntheirs\r\nz\r\n",
            b"\xef\xbb\xbfa\r\nmine\r\nz\r\n",
        ],
    )
    .await;
    let conflicted = std::fs::read(repo.join("saved.txt")).unwrap();
    open_three(cx, &view, window);
    // Unresolved: nothing is written.
    view.update(cx, |view, cx| view.three_save(cx));
    assert_eq!(std::fs::read(repo.join("saved.txt")).unwrap(), conflicted);
    accept(cx, &view, window, keel_git::Choice::Both);
    // The first press on close only warns.
    view.update(cx, |view, cx| assert!(view.close_three(cx)));
    assert!(cx.update(|cx| view.read(cx).dialogs.three.is_some()));
    view.update(cx, |view, cx| view.three_save(cx));
    wait(cx, &view, |view| {
        !view.busy && view.dialogs.conflict.is_none()
    });
    assert_eq!(
        std::fs::read(repo.join("saved.txt")).unwrap(),
        b"\xef\xbb\xbfa\r\nmine\r\ntheirs\r\nz\r\n"
    );
    assert!(!cx.update(|cx| view.read(cx).conflicted(&"saved.txt".into())));
    remove_when_idle(cx, &repo);
}

#[gpui_kit::test]
async fn merge_editor_asks_before_replacing_edits_and_keeps_newer_ones(cx: &mut TestAppContext) {
    let (repo, view, window) =
        conflicted_view(cx, "edited.txt", [b"b\n", b"theirs\n", b"mine\n"]).await;
    std::fs::write(repo.join("edited.txt"), b"by hand\n").unwrap();
    view.update(cx, |view, cx| view.refresh(cx));
    wait(cx, &view, |view| {
        view.conflict_file_read()
            .is_none_or(|(_, disk)| disk == b"by hand\n")
    });
    // Without markers there is no conflict view to open it from.
    assert!(cx.update(|cx| view.read(cx).conflict_file_read().is_none()));

    let edited = b"<<<<<<< HEAD\nmine, edited\n=======\ntheirs\n>>>>>>> side\n";
    std::fs::write(repo.join("edited.txt"), edited).unwrap();
    view.update(cx, |view, cx| view.refresh(cx));
    wait(cx, &view, |view| view.conflict_file_read().is_some());
    open_three(cx, &view, window);
    cx.update(|cx| {
        let view = view.read(cx);
        assert!(matches!(
            view.dialogs.confirm,
            Some(Confirm::MergeEditor(_))
        ));
        assert!(view.dialogs.three.is_none());
    });
    view.update(cx, |view, cx| view.confirmed(cx));
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    cx.run_until_parked();
    accept(cx, &view, window, keel_git::Choice::Current);

    // Changed again while the editor is open: that wins.
    std::fs::write(repo.join("edited.txt"), b"newer\n").unwrap();
    view.update(cx, |view, cx| view.three_save(cx));
    assert!(cx.update(|cx| view.read(cx).dialogs.three.is_some()));
    assert_eq!(std::fs::read(repo.join("edited.txt")).unwrap(), b"newer\n");
    view.update(cx, |view, cx| {
        view.close_three(cx);
        view.close_three(cx);
    });
    assert!(cx.update(|cx| view.read(cx).dialogs.three.is_none()));
    remove_when_idle(cx, &repo);
}

#[gpui_kit::test]
async fn merge_editor_opens_with_the_file_when_set_as_default(cx: &mut TestAppContext) {
    let (repo, view, window) =
        conflicted_view(cx, "auto.txt", [b"b\n", b"theirs\n", b"mine\n"]).await;
    assert!(cx.update(|cx| view.read(cx).dialogs.three_read.is_none()));
    view.update(cx, |view, cx| {
        view.prefs.merge_editor_default = true;
        view.shown.selected = None;
        view.select("auto.txt".into(), Area::Unstaged, cx);
    });
    wait(cx, &view, |view| {
        view.dialogs.three_read.is_some() || view.dialogs.three.is_some()
    });
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    cx.run_until_parked();
    assert!(cx.update(|cx| view.read(cx).dialogs.three.is_some()));

    // Closed stays closed, also across a refresh and a click on the same file.
    view.update(cx, |view, cx| {
        view.close_three(cx);
        view.refresh(cx);
        view.select("auto.txt".into(), Area::Unstaged, cx);
    });
    for _ in 0..30 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    cx.update(|cx| {
        let view = view.read(cx);
        assert!(view.dialogs.three.is_none() && view.dialogs.three_read.is_none());
    });
    remove_when_idle(cx, &repo);
}

#[gpui_kit::test]
async fn a_refused_push_offers_to_pull_and_then_push(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root: PathBuf = std::env::temp_dir().join(format!("keel repush {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
    git(&root, &["clone", "-q", "origin.git", "mine"]);
    let repo = root.join("mine");
    git(&repo, &["config", "core.autocrlf", "false"]);
    let commit = |dir: &std::path::Path, file: &str| {
        std::fs::write(dir.join(file), file).unwrap();
        git(dir, &["add", file]);
        git(dir, &["commit", "-q", "-m", file]);
    };
    commit(&repo, "base");
    git(&repo, &["push", "-q", "-u", "origin", "HEAD:main"]);
    git(&root, &["clone", "-q", "origin.git", "other"]);
    commit(&root.join("other"), "theirs");
    git(&root.join("other"), &["push", "-q"]);
    commit(&repo, "ours");

    cx.update(gpui_kit::init);
    let path = repo.clone();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let filled = slot.clone();
    cx.update(|cx| {
        gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
            let view = cx.new(|cx| RepoView::new(Git::new(isolation(), None), path, window, cx));
            *filled.borrow_mut() = Some(view.clone());
            view
        })
    })
    .await
    .unwrap();
    let view = slot.borrow().clone().unwrap();
    wait(cx, &view, |view| view.state.is_some());
    view.update(cx, |view, cx| view.push(false, cx));
    wait(cx, &view, |view| {
        matches!(view.dialogs.confirm, Some(Confirm::PullThenPush(_)))
    });
    view.update(cx, |view, cx| view.confirmed(cx));
    let ours = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(root.join("origin.git"))
            .args(["ls-tree", "--name-only", "main"])
            .envs(isolation())
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    while ours(cx) != "base\nours\ntheirs\n" {
        assert!(Instant::now() < deadline, "not pushed: {}", ours(cx));
        std::thread::sleep(Duration::from_millis(10));
    }
    wait(cx, &view, |view| !view.busy);
    remove_when_idle(cx, &root);
}
