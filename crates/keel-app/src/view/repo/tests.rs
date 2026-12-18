use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::component::diff::{DiffLineRange, DiffSide};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext, WindowOptions};
use keel_git::{Area, Git, Line};

use super::super::tests::{git, isolation};
use super::history::{Page, Purpose};
use super::{Content, RepoView};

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

    let show = |cx: &mut TestAppContext, file: &str| {
        view.update(cx, |view, cx| view.select(file.into(), Area::Unstaged, cx));
        wait(cx, &view, |view| view.content.is_some());
        frame(cx);
    };
    show(cx, "pic.png");
    cx.update(|cx| match &view.read(cx).content {
        Some(Content::Pictures { new: Some(new), .. }) => assert_eq!(new.dimensions, Some((1, 1))),
        other => panic!("{other:?}"),
    });
    show(cx, "blob.bin");
    cx.update(|cx| {
        assert!(matches!(
            view.read(cx).content,
            Some(Content::Binary { .. })
        ))
    });
    show(cx, "text.rs");

    // Selecting the first removed and the first added line.
    view.update(cx, |view, cx| {
        let diff = view.text.as_ref().unwrap();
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
            view.message
                .clone()
                .update(cx, |field, cx| field.set_value("two", window, cx));
            view.commit(window, cx);
        });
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
    view.update(cx, |view, cx| {
        let newest = view.commits()[0].oid.clone();
        view.open_commit(newest, "two".into(), cx);
    });
    wait(cx, &view, |view| view.text.is_some());
    frame(cx);

    // A new branch through the dialog, then the list of branches.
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
    wait(cx, &view, |view| view.content.is_some());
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
        view.confirm = Some(super::Confirm::Reset {
            mode: keel_git::Reset::Hard,
            oid: oldest.clone(),
            subject: "one".into(),
        });
    });
    frame(cx);
    view.update(cx, |view, cx| view.confirmed(cx));
    wait(cx, &view, |view| !view.busy && view.confirm.is_none());
    view.update(cx, |view, cx| view.show_page(Page::Tags, cx));
    wait(cx, &view, |view| view.history.opened.is_none());
    frame(cx);
    std::fs::remove_dir_all(&repo).unwrap();
}
