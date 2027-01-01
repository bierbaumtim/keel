use rust_i18n::t;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext, WindowOptions};
use keel_git::{Action, Git, Outcome, Question, Skip};

use super::repo::Request;
use super::shell::Tab;
use super::{Keel, Setup};
use crate::model::Job;

pub(super) fn isolation() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    [
        ("GIT_CONFIG_GLOBAL", null),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_AUTHOR_NAME", "t"),
        ("GIT_AUTHOR_EMAIL", "t@example.invalid"),
        ("GIT_COMMITTER_NAME", "t"),
        ("GIT_COMMITTER_EMAIL", "t@example.invalid"),
    ]
    .into_iter()
    .map(|(name, value)| (name.into(), value.into()))
    .collect()
}

pub(super) fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .envs(isolation())
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// Waits for work that runs on the app's own threads.
pub(super) fn wait(cx: &mut TestAppContext, view: &Entity<Keel>, done: impl Fn(&Keel) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        // Keel pauses on a timer, which the test clock only reaches when moved.
        cx.executor().advance_clock(Duration::from_millis(1));
        cx.run_until_parked();
        if cx.update(|cx| done(view.read(cx))) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Windows cannot delete a folder a git process still works in, so this first
/// waits for all workers, also those of closed tabs.
pub(super) fn remove_when_idle(cx: &mut TestAppContext, folder: &Path) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        cx.run_until_parked();
        if crate::worker::is_idle() {
            break;
        }
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
    std::fs::remove_dir_all(folder).unwrap();
}

fn outcomes(keel: &Keel) -> Vec<(String, Outcome)> {
    keel.rows
        .iter()
        .filter_map(|row| match &row.job {
            Job::Finished(_, outcome) => Some((row.entry.name(), outcome.clone())),
            _ => None,
        })
        .collect()
}

#[gpui_kit::test]
async fn scans_a_folder_and_runs_bulk_actions(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root: PathBuf = std::env::temp_dir().join(format!("keel ui {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repos = root.join("repos");
    std::fs::create_dir_all(&repos).unwrap();
    git(&root, &["init", "-q", "-b", "main", "origin"]);
    git(
        &root.join("origin"),
        &["commit", "-q", "--allow-empty", "-m", "one"],
    );
    for name in ["a", "b"] {
        git(&repos, &["clone", "-q", "../origin", name]);
    }
    git(&repos.join("a"), &["branch", "only-in-a"]);
    let config = root.join("config.toml");

    cx.update(gpui_kit::init);
    let path = config.clone();
    let (window, view) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let load = || {
                    let git = Git::new(isolation(), None);
                    let version = git.version();
                    Setup {
                        git,
                        env_read: true,
                        secrets: std::sync::Arc::new(crate::secrets::Secrets::new(
                            std::sync::Arc::new(crate::secrets::MemoryVault::default()),
                        )),
                        env: Vec::new(),
                        version,
                    }
                };
                cx.new(|cx| Keel::new(Some(path), load, window, cx))
            })
        })
        .await
        .unwrap();
    let frame = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
    };
    wait(cx, &view, |keel| keel.setup.is_some());
    frame(cx);

    // The settings page draws, a typed value applies at once, and emptying the
    // field brings the default back.
    let code_size = |cx: &mut TestAppContext, text: &str| {
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |keel, cx| {
                keel.open_tab(crate::config::Tab::Settings, window, cx);
                keel.set_setting(super::settings::Field::CodeSize, text, window, cx);
                keel.set_setting(super::settings::Field::CodeFont, text, window, cx);
            });
            window.render_frame(cx);
            let theme = gpui_kit::component::theme::Theme::global(cx);
            (theme.mono_font_size, theme.mono_font_family.clone())
        })
        .unwrap()
    };
    let default = code_size(cx, "");
    assert_ne!(code_size(cx, "20"), default);
    assert_eq!(code_size(cx, ""), default);

    view.update(cx, |keel, cx| keel.add_folders(vec![repos.clone()], cx));
    wait(cx, &view, |keel| keel.pending.is_some());
    frame(cx);
    view.update(cx, |keel, cx| keel.accept_pending(cx));
    wait(cx, &view, |keel| {
        keel.rows.len() == 2 && keel.rows.iter().all(|row| row.info().is_some())
    });
    frame(cx);
    assert!(
        std::fs::read_to_string(&config)
            .unwrap()
            .contains("scan_roots")
    );

    // A project belongs to the repository it lies in, others to none.
    cx.update(|cx| {
        let keel = view.read(cx);
        let inside = keel.rows[1].entry.path.join("src/Api");
        assert_eq!(keel.repo_of(&inside), Some(1));
        assert_eq!(keel.repo_of(&root.join("elsewhere")), None);
    });
    // The box in the header ticks all shown, and unticks them again.
    for ticked in [true, false] {
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |keel, cx| keel.open_tab(Tab::Overview, window, cx));
            window.render_frame(cx);
            window.click("all", cx);
        })
        .unwrap();
        cx.update(|cx| assert!(view.read(cx).rows.iter().all(|row| row.checked == ticked)));
    }
    let run = |cx: &mut TestAppContext, action: Action| {
        view.update(cx, |keel, cx| {
            keel.run(action, keel.targets(), true, cx);
        });
        wait(cx, &view, |keel| {
            keel.running.is_none() && keel.reading.refreshing.is_empty()
        });
    };
    run(cx, Action::Fetch { prune: true });
    let fetched = cx.update(|cx| outcomes(view.read(cx)));
    assert_eq!(fetched.len(), 2);
    assert!(
        fetched.iter().all(|(_, o)| matches!(o, Outcome::Done(_))),
        "{fetched:?}"
    );

    run(cx, Action::Switch("only-in-a".into()));
    let switched = cx.update(|cx| outcomes(view.read(cx)));
    assert!(matches!(switched[0].1, Outcome::Done(_)), "{switched:?}");
    assert_eq!(switched[1].1, Outcome::Skipped(Skip::NoSuchBranch));
    cx.update(|cx| assert_eq!(view.read(cx).rows[0].branch(), "only-in-a"));

    // The detail panel, the suggestions and the grouped list render, too.
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |keel, cx| {
            keel.focus_repo(keel.rows[1].entry.path.clone(), cx);
            keel.list.grouped = true;
            keel.open_switch(window, cx);
            keel.switcher
                .input
                .update(cx, |input, cx| input.set_value("only", window, cx));
            keel.arrange(cx);
        });
        window.render_frame(cx);
    })
    .unwrap();

    // Opening the field reads the names it suggests.
    wait(cx, &view, |keel| keel.switcher.names.contains("only-in-a"));

    wait(cx, &view, |keel| {
        keel.details.as_ref().is_some_and(|details| {
            Some(&details.path) == keel.focused.as_ref() && !details.commits.is_empty()
        })
    });
    frame(cx);

    // The focused row outweighs the ticks, and ticking a box leaves it alone.
    let tick = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |keel, cx| keel.open_tab(Tab::Overview, window, cx));
            window.render_frame(cx);
            window.click(("check", 0_usize), cx);
        })
        .unwrap();
    };
    view.update(cx, |keel, _| assert_eq!(keel.targets(), [1]));
    tick(cx);
    view.update(cx, |keel, cx| {
        assert!(keel.rows[0].checked);
        assert_eq!(keel.focused_row(), Some(1));
        assert_eq!(keel.targets(), [1]);
        keel.focused = None;
        assert_eq!(keel.targets(), [0]);
        cx.notify();
    });
    tick(cx);
    view.update(cx, |keel, _| {
        assert!(!keel.rows[0].checked);
        assert_eq!(keel.focused_row(), None);
    });

    // A passphrase question from a git thread opens the dialog and gets the answer.
    let ask = |cx: &mut TestAppContext| {
        let asker = view.update(cx, |keel, _| {
            let cancel = std::sync::Arc::<std::sync::atomic::AtomicBool>::default();
            keel.running = Some(super::Running {
                cancel: cancel.clone(),
                total: 1,
                done: 0,
                skipped: 0,
                failed: 0,
            });
            keel.prompts.asker(cancel)
        });
        std::thread::spawn(move || {
            asker(Question {
                repo: "/repo".into(),
                prompt: "Enter passphrase for key '/k': ".into(),
            })
        })
    };
    let answered = ask(cx);
    wait(cx, &view, |keel| keel.prompts.waiting() == 1);
    frame(cx);
    cx.update_window(window, |_, window, cx| {
        let field = view.read(cx).prompts.field().unwrap();
        field.update(cx, |input, cx| input.set_value("secret", window, cx));
        window.render_frame(cx);
        window.press("enter", cx);
    })
    .unwrap();
    wait(cx, &view, |keel| keel.prompts.waiting() == 0);
    assert_eq!(answered.join().unwrap().as_deref(), Some("secret"));

    let skipped = ask(cx);
    wait(cx, &view, |keel| keel.prompts.waiting() == 1);
    frame(cx);
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    wait(cx, &view, |keel| keel.prompts.waiting() == 0);
    assert_eq!(skipped.join().unwrap(), None);

    let aborted = ask(cx);
    wait(cx, &view, |keel| keel.prompts.waiting() == 1);
    view.update(cx, |keel, _| keel.cancel());
    assert_eq!(aborted.join().unwrap(), None);
    view.update(cx, |keel, _| keel.running = None);

    // Ending one action leaves the questions of another.
    let other = ask(cx);
    wait(cx, &view, |keel| keel.prompts.waiting() == 1);
    view.update(cx, |keel, _| keel.prompts.end(&Default::default()));
    cx.update(|cx| assert_eq!(view.read(cx).prompts.waiting(), 1));
    view.update(cx, |keel, _| keel.cancel());
    assert_eq!(other.join().unwrap(), None);
    view.update(cx, |keel, _| keel.running = None);

    // "Cancel all" also works for a question outside a bulk run.
    let asker = view.update(cx, |keel, _| keel.prompts.asker(Default::default()));
    let single = std::thread::spawn(move || {
        asker(Question {
            repo: "/repo".into(),
            prompt: "Enter passphrase for key '/k': ".into(),
        })
    });
    wait(cx, &view, |keel| keel.prompts.waiting() == 1);
    view.update(cx, |keel, _| keel.cancel());
    assert_eq!(single.join().unwrap(), None);

    // Two questions in a row, typed without a click: the second field has to
    // take the focus too.
    let question = |cx: &mut TestAppContext| {
        let asker = view.update(cx, |keel, _| keel.prompts.asker(Default::default()));
        std::thread::spawn(move || {
            asker(Question {
                repo: PathBuf::from("/tmp/r"),
                prompt: "Enter passphrase for key '/k': ".into(),
            })
        })
    };
    let first = question(cx);
    wait(cx, &view, |keel| keel.prompts.waiting() == 1);
    let second = question(cx);
    wait(cx, &view, |keel| keel.prompts.waiting() == 2);
    frame(cx);
    cx.simulate_keystrokes(window, "s 1 enter");
    frame(cx);
    cx.simulate_keystrokes(window, "s 2 enter");
    frame(cx);
    assert_eq!(cx.update(|cx| view.read(cx).prompts.waiting()), 0);
    let mut answers = [first.join().unwrap(), second.join().unwrap()];
    // The threads may have asked in either order.
    answers.sort();
    assert_eq!(answers, [Some("s1".to_owned()), Some("s2".to_owned())]);

    // The dialogs of a repository, with real keys.
    let tab = cx.update(|cx| {
        let keel = view.read(cx);
        crate::config::Tab::Repo(keel.rows[0].entry.path.clone())
    });
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |keel, cx| keel.open_tab(tab.clone(), window, cx))
    })
    .unwrap();
    frame(cx);
    let repo = cx.update(|cx| view.read(cx).shown_repo().unwrap());
    let idle = |cx: &mut TestAppContext| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while cx.update(|cx| repo.read(cx).is_busy()) {
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(10));
            cx.run_until_parked();
        }
    };
    idle(cx);
    // A staged file, which only a hard reset takes away.
    let folder = cx.update(|cx| view.read(cx).rows[0].entry.path.clone());
    let probe = folder.join("reset-probe");
    std::fs::write(&probe, "x").unwrap();
    git(&folder, &["add", "reset-probe"]);
    let reset = |cx: &mut TestAppContext, keys: &str| {
        repo.update(cx, |repo, cx| repo.ask_to_reset_hard(cx));
        frame(cx);
        // A focused button acts on key up, so press, not just key down.
        for key in keys.split(' ') {
            cx.update_window(window, |_, window, cx| window.press(key, cx))
                .unwrap();
        }
        frame(cx);
        cx.update(|cx| assert_eq!(repo.read(cx).modal(), None, "{keys}"));
        idle(cx);
        !probe.exists()
    };
    // Enter straight away is "Cancel"; only the danger button resets.
    assert!(!reset(cx, "enter"));
    assert!(!reset(cx, "escape"));
    assert!(reset(cx, "tab enter"));
    // The window's keys work again without a click.
    cx.simulate_keystrokes(window, "secondary-k");
    frame(cx);
    cx.update(|cx| assert!(view.read(cx).palette.is_some()));
    cx.simulate_keystrokes(window, "secondary-k");
    frame(cx);
    cx.update(|cx| assert!(view.read(cx).palette.is_none()));
    // The name field has the focus; an empty name keeps the dialog.
    cx.update_window(window, |_, window, cx| {
        repo.update(cx, |repo, cx| repo.ask_for_branch(window, cx))
    })
    .unwrap();
    frame(cx);
    cx.simulate_keystrokes(window, "enter");
    cx.update(|cx| assert!(repo.read(cx).modal().is_some()));
    cx.simulate_keystrokes(window, "v i a enter");
    frame(cx);
    cx.update(|cx| assert_eq!(repo.read(cx).modal(), None));
    idle(cx);
    // The tabs as the rest of the test expects them.
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |keel, cx| {
            let index = keel.tabs.iter().position(|open| *open == tab).unwrap();
            keel.close_tab(index, window, cx);
        })
    })
    .unwrap();
    frame(cx);

    // A sidebar entry opens its tab once and jumps to it afterwards.
    let b = cx.update(|cx| view.read(cx).rows[1].entry.path.clone());
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |keel, cx| {
            keel.open_tab(Tab::Settings, window, cx);
            keel.open_tab(Tab::Repo(b.clone()), window, cx);
            keel.open_tab(Tab::Settings, window, cx);
            assert_eq!(
                keel.tabs,
                [Tab::Overview, Tab::Settings, Tab::Repo(b.clone())]
            );
            assert_eq!(keel.active, 1);
            // A dragged tab moves, and the shown page stays the shown page.
            keel.move_tab(0, 2, window, cx);
            assert_eq!(
                keel.tabs,
                [Tab::Settings, Tab::Repo(b.clone()), Tab::Overview]
            );
            assert_eq!(keel.active, 0);
            keel.move_tab(2, 0, window, cx);
            keel.move_tab(0, 9, window, cx);
            assert_eq!(
                keel.tabs,
                [Tab::Overview, Tab::Settings, Tab::Repo(b.clone())]
            );
            assert_eq!(keel.active, 1);
        });
        window.render_frame(cx);
        view.update(cx, |keel, cx| {
            keel.open_tab(Tab::Repo(b.clone()), window, cx)
        });
        window.render_frame(cx);
        view.update(cx, |keel, cx| {
            // Closing a tab left of the shown one keeps showing the same page.
            keel.close_tab(0, window, cx);
            assert_eq!(keel.tabs[keel.active], Tab::Repo(b.clone()));
            keel.close_tab(1, window, cx);
            assert_eq!(keel.tabs, [Tab::Settings]);
            assert!(keel.repo_tabs.is_empty());
            keel.open_tab(Tab::Overview, window, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();

    // What a repository tab asks of the window: a worktree joins the list
    // below its repository, and leaves it again when removed.
    let tree = root.join("tree");
    git(
        &b,
        &["worktree", "add", "-q", "-b", "t", tree.to_str().unwrap()],
    );
    let tree = keel_git::normalize(&tree);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |keel, cx| {
            keel.open_tab(Tab::Repo(b.clone()), window, cx)
        });
        window.render_frame(cx);
    })
    .unwrap();
    let repo_view = cx.update(|cx| view.read(cx).repo_tabs[&b].0.clone());
    view.update(cx, |keel, cx| {
        keel.notice = Some("first\nsecond".into());
        keel.message_open = true;
        cx.notify();
    });
    frame(cx);
    let branch = repo_view.clone();
    let deadline = Instant::now() + Duration::from_secs(30);
    while cx
        .update(|cx| branch.read(cx).status_line().branch)
        .as_deref()
        != Some("main")
    {
        assert!(Instant::now() < deadline, "timed out");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    repo_view.update(cx, |_, cx| {
        cx.emit(Request::OpenWorktree {
            path: tree.clone(),
            main: b.clone(),
        });
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let keel = view.read(cx);
        let row = keel.rows.iter().find(|row| row.entry.path == tree).unwrap();
        assert_eq!(row.entry.main.as_ref(), Some(&b));
        assert_eq!(keel.tabs[keel.active], Tab::Repo(tree.clone()));
    });
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |keel, cx| {
            keel.open_tab(Tab::Repo(b.clone()), window, cx)
        });
    })
    .unwrap();
    repo_view.update(cx, |_, cx| cx.emit(Request::RemovedWorktree(tree.clone())));
    cx.run_until_parked();
    cx.update(|cx| {
        let keel = view.read(cx);
        assert!(keel.rows.iter().all(|row| row.entry.path != tree));
        assert!(!keel.tabs.contains(&Tab::Repo(tree.clone())));
        assert_eq!(keel.tabs[keel.active], Tab::Repo(b.clone()));
    });

    let fresh = root.join("fresh");
    std::fs::create_dir(&fresh).unwrap();
    let fresh = keel_git::normalize(&fresh);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |keel, cx| keel.init_folder(fresh.clone(), window, cx));
    })
    .unwrap();
    wait(cx, &view, |keel| {
        keel.tabs.contains(&Tab::Repo(fresh.clone()))
            && keel.rows.iter().any(|row| row.entry.path == fresh)
    });
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |keel, cx| {
            keel.close_tab(keel.active, window, cx);
            keel.rows.retain(|row| row.entry.path != fresh);
            keel.arrange(cx);
        });
    })
    .unwrap();

    // The open tabs come back with the next start.
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |keel, cx| {
            keel.open_tab(Tab::Repo(b.clone()), window, cx)
        });
    })
    .unwrap();
    let saved = crate::config::Config::load(&config).unwrap();
    assert_eq!(
        saved.tabs.get(saved.active_tab),
        Some(&Tab::Repo(b.clone()))
    );

    // The keyboard alone: pages, tabs, the sidebar and the command center.
    let press = |cx: &mut TestAppContext, key: &str| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press(key, cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    let shown = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let keel = view.read(cx);
            keel.tabs[keel.active].clone()
        })
    };
    press(cx, "secondary-,");
    assert_eq!(shown(cx), Tab::Settings);
    press(cx, "secondary-0");
    assert_eq!(shown(cx), Tab::Overview);
    press(cx, "ctrl-tab");
    assert_ne!(shown(cx), Tab::Overview);
    press(cx, "secondary-b");
    cx.update(|cx| assert!(view.read(cx).config.repos_collapsed));
    press(cx, "secondary-b");
    press(cx, "secondary-k");
    cx.update(|cx| assert!(view.read(cx).palette.is_some()));
    press(cx, "escape");
    cx.update(|cx| assert!(view.read(cx).palette.is_none()));
    // Typing narrows the list; enter runs what is highlighted.
    press(cx, "secondary-k");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let state = view.read(cx).palette.as_ref().unwrap().state.clone();
        state.update(cx, |state, cx| {
            state.set_query(t!("settings").to_string(), window, cx)
        });
    })
    .unwrap();
    press(cx, "enter");
    cx.update(|cx| assert!(view.read(cx).palette.is_none()));
    assert_eq!(shown(cx), Tab::Settings);

    // One entry opens a second list, of the repositories only.
    press(cx, "secondary-k");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let state = view.read(cx).palette.as_ref().unwrap().state.clone();
        state.update(cx, |state, cx| {
            state.set_query(t!("open_repo").to_string(), window, cx)
        });
    })
    .unwrap();
    press(cx, "enter");
    cx.update(|cx| assert!(view.read(cx).palette.is_some()));
    press(cx, "enter");
    cx.update(|cx| assert!(view.read(cx).palette.is_none()));
    assert!(matches!(shown(cx), Tab::Repo(_)));

    // The sidebar hides and comes back.
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("collapse", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert!(view.read(cx).config.sidebar_hidden));

    // Resting on the button shows the hidden sidebar, until the pointer leaves.
    let hover = |cx: &mut TestAppContext, id: &'static str| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.hover(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    let peeks = |cx: &mut TestAppContext, after| {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(after));
        cx.run_until_parked();
        cx.update(|cx| view.read(cx).peek.read(cx).is_open())
    };
    hover(cx, "repo-refresh");
    // Passing over it is not enough.
    hover(cx, "collapse");
    assert!(!peeks(cx, 100));
    hover(cx, "repo-refresh");
    assert!(!peeks(cx, 400));
    hover(cx, "collapse");
    assert!(peeks(cx, 400));
    // Past the sidebar, and clear of anything that lies over the page's top.
    cx.update_window(window, |_, window, cx| {
        use gpui_kit::InputEvent as _;
        window.render_frame(cx);
        window.dispatch_event(
            gpui_kit::MouseMoveEvent {
                position: gpui_kit::point(gpui_kit::px(900.), gpui_kit::px(600.)),
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
    })
    .unwrap();
    assert!(!peeks(cx, 0));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("collapse", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert!(!view.read(cx).config.sidebar_hidden));

    // A dragged size is saved.
    cx.update(|cx| {
        cx.default_global::<super::style::Panes>()
            .0
            .insert("changes".into(), 300.);
    });
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(view.read(cx).config.panes["changes"], 300.));

    // The bulk runs were announced. Toasts slide in from above, over the title
    // bar; let them come to rest.
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(50));
        cx.run_until_parked();
        frame(cx);
    }
    // The title bar opens the command center and the settings.
    cx.update_window(window, |_, window, cx| {
        use gpui_kit::component::WindowExt as _;
        assert_eq!(window.notifications(cx).len(), 2);
        window.render_frame(cx);
        window.click("title-settings", cx);
        window.render_frame(cx);
        window.click("title-commands", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(shown(cx), Tab::Settings);
    cx.update(|cx| assert!(view.read(cx).palette.is_some()));
    press(cx, "escape");

    // In the overview the arrows choose, space ticks, enter opens.
    press(cx, "secondary-0");
    press(cx, "down");
    press(cx, "space");
    cx.update(|cx| {
        let keel = view.read(cx);
        let row = keel.rows.iter().find(|row| row.checked).unwrap();
        assert_eq!(Some(&row.entry.path), keel.focused.as_ref());
    });
    press(cx, "space");
    press(cx, "enter");
    let Tab::Repo(opened) = shown(cx) else {
        panic!("enter must open a repository");
    };

    // In a tab the arrows walk the files, also after a click on a button.
    std::fs::write(opened.join("one.txt"), "1").unwrap();
    std::fs::write(opened.join("two.txt"), "2").unwrap();
    let tab = cx.update(|cx| view.read(cx).repo_tabs[&opened].0.clone());
    tab.update(cx, |tab, cx| tab.refresh(cx));
    let deadline = Instant::now() + Duration::from_secs(30);
    while cx.update(|cx| tab.read(cx).change_count() < 2) {
        assert!(Instant::now() < deadline, "timed out");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    let chosen = |cx: &mut TestAppContext| cx.update(|cx| tab.read(cx).selection());
    press(cx, "down");
    let first = chosen(cx);
    assert!(first.is_some());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("repo-refresh", cx);
    })
    .unwrap();
    cx.run_until_parked();
    press(cx, "down");
    assert_ne!(chosen(cx), first);

    // Every page with a divider can be drawn.
    for page in 1..=9 {
        press(cx, &format!("secondary-{page}"));
        frame(cx);
    }
    // History with a commit opened has a divider of its own.
    press(cx, "secondary-2");
    let deadline = Instant::now() + Duration::from_secs(30);
    while cx.update(|cx| !tab.read(cx).has_opened()) {
        assert!(Instant::now() < deadline, "timed out");
        press(cx, "down");
        std::thread::sleep(Duration::from_millis(10));
    }
    frame(cx);
    // Its message, as Markdown, in place of the files.
    cx.update_window(window, |_, window, cx| {
        tab.update(cx, |tab, cx| {
            tab.show_message(cx);
        });
        window.render_frame(cx);
    })
    .unwrap();

    // A confirmed bulk action runs on the repositories it asked about, only.
    view.update(cx, |keel, cx| {
        keel.confirm = Some(super::link::Confirm {
            action: Action::Fetch { prune: false },
            repos: vec![keel.rows[1].entry.path.clone()],
            servers: 1,
        });
        keel.confirmed(cx);
        assert_eq!(keel.running.as_ref().map(|running| running.total), Some(1));
    });
    wait(cx, &view, |keel| {
        keel.running.is_none() && keel.reading.refreshing.is_empty()
    });

    // Its open tab goes with it.
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |keel, cx| {
            let path = keel.rows[0].entry.path.clone();
            keel.open_tab(Tab::Repo(path.clone()), window, cx);
            keel.rows[0].checked = true;
            keel.remove_picked(window, cx);
            assert!(!keel.tabs.contains(&Tab::Repo(path)));
        });
    })
    .unwrap();
    frame(cx);
    cx.update(|cx| assert_eq!(view.read(cx).rows.len(), 1));
    remove_when_idle(cx, &root);
}

#[test]
fn brings_back_the_tabs_whose_folders_are_still_there() {
    let repo = |name: &str| Tab::Repo(name.into());
    let restore = |tabs: Vec<Tab>, active_tab: usize| {
        let config = crate::config::Config {
            tabs,
            active_tab,
            ..Default::default()
        };
        super::restore_tabs(&config, |path| path != Path::new("gone"))
    };
    let tabs = vec![Tab::Overview, repo("gone"), repo("a"), repo("a")];
    assert_eq!(
        restore(tabs.clone(), 2),
        (vec![Tab::Overview, repo("a")], 1)
    );
    assert_eq!(restore(tabs, 1), (vec![Tab::Overview, repo("a")], 0));
    assert_eq!(restore(Vec::new(), 3), (vec![Tab::Overview], 0));
}

#[test]
fn reads_the_slowest_repositories_first() {
    let took = [("quick", 1), ("slow", 9), ("middle", 5)]
        .map(|(name, millis)| (PathBuf::from(name), Duration::from_millis(millis)))
        .into();
    let mut paths = ["quick", "new", "middle", "slow"].map(PathBuf::from);
    super::slowest_first(&mut paths, &took);
    assert_eq!(paths, ["new", "slow", "middle", "quick"].map(PathBuf::from));
}

#[gpui_kit::test]
async fn focus_reads_each_repository_once(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root: PathBuf = std::env::temp_dir().join(format!("keel focus {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("file"), "content").unwrap();
    git(&repo, &["add", "file"]);
    git(&repo, &["commit", "-q", "-m", "one"]);

    cx.update(gpui_kit::init);
    let config = root.join("config.toml");
    let (_, view) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let load = || {
                    let git = Git::new(isolation(), None);
                    let version = git.version();
                    Setup {
                        git,
                        env_read: true,
                        secrets: std::sync::Arc::new(crate::secrets::Secrets::new(
                            std::sync::Arc::new(crate::secrets::MemoryVault::default()),
                        )),
                        env: Vec::new(),
                        version,
                    }
                };
                cx.new(|cx| Keel::new(Some(config), load, window, cx))
            })
        })
        .await
        .unwrap();
    wait(cx, &view, |keel| keel.setup.is_some());
    view.update(cx, |keel, cx| keel.add_folders(vec![root.clone()], cx));
    wait(cx, &view, |keel| keel.pending.is_some());
    view.update(cx, |keel, cx| keel.accept_pending(cx));
    let read = |keel: &Keel| keel.rows.len() == 1 && keel.reading.refreshing.is_empty();
    wait(cx, &view, read);
    let started =
        |cx: &mut TestAppContext| cx.update(|cx| view.read(cx).git().unwrap().processes_started());

    // Long enough ago: focus reads again, and once even if it comes twice.
    let before = started(cx);
    view.update(cx, |keel, cx| {
        for at in keel.reading.started.values_mut() {
            *at -= super::FRESH;
        }
        keel.refresh_on_focus(cx);
        keel.refresh_on_focus(cx);
        assert_eq!(
            keel.reading.refreshing.values().collect::<Vec<_>>(),
            [&false]
        );
    });
    wait(cx, &view, read);
    // Filter config and status.
    assert_eq!(started(cx) - before, 2);

    // Just read: focus leaves it, but not what asks for a read after a change.
    view.update(cx, |keel, cx| {
        // A start ahead of the clock stays fresh however slow this machine is.
        for at in keel.reading.started.values_mut() {
            *at = Instant::now() + super::FRESH;
        }
        keel.refresh_on_focus(cx);
        assert!(keel.reading.refreshing.is_empty());
        let path = keel.rows[0].entry.path.clone();
        keel.refresh(vec![path], cx);
        assert_eq!(keel.reading.refreshing.len(), 1);
    });
    wait(cx, &view, read);
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn looks_across_repositories(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root: PathBuf = std::env::temp_dir().join(format!("keel across {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("file"), "needle\n").unwrap();
    git(&repo, &["add", "file"]);
    git(&repo, &["commit", "-q", "-m", "one"]);
    git(&repo, &["branch", "done"]);

    cx.update(gpui_kit::init);
    let config = root.join("config.toml");
    let (window, view) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let load = || {
                    let git = Git::new(isolation(), None);
                    let version = git.version();
                    Setup {
                        git,
                        env_read: true,
                        secrets: std::sync::Arc::new(crate::secrets::Secrets::new(
                            std::sync::Arc::new(crate::secrets::MemoryVault::default()),
                        )),
                        env: Vec::new(),
                        version,
                    }
                };
                cx.new(|cx| Keel::new(Some(config), load, window, cx))
            })
        })
        .await
        .unwrap();
    let frame = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
    };
    let open = |cx: &mut TestAppContext, tab: Tab| {
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |keel, cx| keel.open_tab(tab, window, cx));
            window.render_frame(cx);
        })
        .unwrap();
    };
    wait(cx, &view, |keel| keel.setup.is_some());
    view.update(cx, |keel, cx| keel.add_folders(vec![root.clone()], cx));
    wait(cx, &view, |keel| keel.pending.is_some());
    view.update(cx, |keel, cx| keel.accept_pending(cx));
    wait(cx, &view, |keel| keel.rows.len() == 1);

    // How wide the bar draws each, without the copies it only measures; none for
    // what is in the menu.
    let widths = |cx: &mut TestAppContext, room: f32, ids: &[&'static str]| -> Vec<Option<f32>> {
        let visual = &mut gpui_kit::VisualTestContext::from_window(window, cx);
        visual.simulate_resize(gpui_kit::size(gpui_kit::px(room), gpui_kit::px(800.)));
        for _ in 0..4 {
            frame(cx);
            cx.run_until_parked();
        }
        cx.update_window(window, |_, window, _| {
            ids.iter()
                .map(|id| {
                    let all = window.find_all(*id);
                    let shown = all.iter().find(|found| found.visible())?;
                    Some(f32::from(shown.bounds().size.width))
                })
                .collect()
        })
        .unwrap()
    };
    // Text while there is room, else the icon only, and text again.
    let git_bar = ["add", "group", "fetch", "pull", "switch"].as_slice();
    let repo_bar = [
        "repo-fetch",
        "repo-pull",
        "repo-push",
        "repo-force-push",
        "repo-open-folder",
        "repo-refresh",
    ]
    .as_slice();
    // A button with only its icon is as wide as it is high.
    for (tab, ids, narrow, icon) in [
        (Tab::Overview, git_bar, 900., 32.),
        (Tab::Repo(repo.clone()), repo_bar, 600., 24.),
    ] {
        open(cx, tab);
        for (room, text) in [(1600., true), (narrow, false), (1600., true)] {
            let found = widths(cx, room, ids);
            let good = |width: &Option<f32>| width.is_some_and(|width| (width > icon) == text);
            assert!(found.iter().all(good), "at {room}: {found:?}");
        }
    }

    open(cx, Tab::Search);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |keel, cx| {
            keel.across
                .query
                .update(cx, |query, cx| query.set_value("NEEDLE", window, cx));
            keel.search_all(cx);
        });
    })
    .unwrap();
    wait(cx, &view, |keel| keel.across.hits.len() == 1);
    frame(cx);

    open(cx, Tab::Activity);
    wait(cx, &view, |keel| {
        keel.across
            .commits
            .as_ref()
            .is_some_and(|all| all.len() == 1)
    });
    frame(cx);

    view.update(cx, |keel, cx| keel.open_cleanup(cx));
    wait(cx, &view, |keel| {
        keel.cleanup.as_ref().is_some_and(|c| c.left == 0)
    });
    frame(cx);
    view.update(cx, |keel, cx| keel.delete_checked_branches(cx));
    let deadline = Instant::now() + Duration::from_secs(30);
    while Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["rev-parse", "-q", "--verify", "done"])
        .output()
        .unwrap()
        .status
        .success()
    {
        assert!(Instant::now() < deadline, "not deleted");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }

    // Every page of the repository draws, the reflog and the files among them.
    let path = cx.update(|cx| view.read(cx).rows[0].entry.path.clone());
    open(cx, Tab::Repo(path));
    let tab = cx.update(|cx| view.read(cx).shown_repo().unwrap());
    for page in 0..10 {
        tab.update(cx, |tab, cx| tab.go_to_page(page, cx));
        for _ in 0..20 {
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(10));
        }
        frame(cx);
    }

    // The sparse checkout dialog draws its tree.
    tab.update(cx, |tab, cx| tab.open_sparse(cx));
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
        frame(cx);
    }
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn asks_once_about_repositories_local_changes_block(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root: PathBuf =
        std::env::temp_dir().join(format!("keel bulk stash {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repos = root.join("repos");
    std::fs::create_dir_all(&repos).unwrap();
    git(&root, &["init", "-q", "-b", "main", "origin"]);
    let origin = root.join("origin");
    let lines = |first: &str, last: &str| format!("{first}\n2\n3\n4\n5\n6\n7\n8\n9\n{last}\n");
    let commit = |text: String| {
        std::fs::write(origin.join("f"), text).unwrap();
        git(&origin, &["add", "f"]);
        git(&origin, &["commit", "-q", "-m", "c"]);
    };
    commit(lines("1", "10"));
    for name in ["a", "b"] {
        git(&repos, &["clone", "-q", "../origin", name]);
        git(&repos.join(name), &["config", "core.autocrlf", "false"]);
        std::fs::write(repos.join(name).join("f"), lines("1", "mine")).unwrap();
    }
    commit(lines("theirs", "10"));

    cx.update(gpui_kit::init);
    let path = root.join("config.toml");
    let (window, view) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let load = || {
                    let git = Git::new(isolation(), None);
                    let version = git.version();
                    Setup {
                        git,
                        env_read: true,
                        secrets: std::sync::Arc::new(crate::secrets::Secrets::new(
                            std::sync::Arc::new(crate::secrets::MemoryVault::default()),
                        )),
                        env: Vec::new(),
                        version,
                    }
                };
                cx.new(|cx| Keel::new(Some(path), load, window, cx))
            })
        })
        .await
        .unwrap();
    wait(cx, &view, |keel| keel.setup.is_some());
    view.update(cx, |keel, cx| keel.add_folders(vec![repos.clone()], cx));
    wait(cx, &view, |keel| keel.pending.is_some());
    view.update(cx, |keel, cx| keel.accept_pending(cx));
    wait(cx, &view, |keel| {
        keel.rows.len() == 2 && keel.rows.iter().all(|row| row.info().is_some())
    });

    view.update(cx, |keel, cx| {
        keel.run(
            Action::Pull(keel_git::PullMode::FfOnly),
            keel.targets(),
            true,
            cx,
        );
    });
    wait(cx, &view, |keel| {
        keel.running.is_none() && keel.reading.refreshing.is_empty()
    });
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    view.update(cx, |keel, cx| {
        let stash = keel.stash.as_mut().expect("asks");
        let listed: Vec<_> = stash
            .repos
            .iter()
            .map(|repo| (repo.path.file_name().unwrap(), repo.checked))
            .collect();
        assert_eq!(listed, [("a".as_ref(), true), ("b".as_ref(), true)]);
        assert_eq!(stash.repos[0].files, [PathBuf::from("f")]);
        stash.repos[1].checked = false;
        keel.stash_confirmed(cx);
        assert!(keel.stash.is_none());
    });
    wait(cx, &view, |keel| {
        keel.running.is_none() && keel.reading.refreshing.is_empty()
    });
    let read = |name: &str| std::fs::read_to_string(repos.join(name).join("f")).unwrap();
    assert_eq!(read("a"), lines("theirs", "mine"));
    assert_eq!(read("b"), lines("1", "mine"));
    cx.update(|cx| assert!(view.read(cx).stash.is_none()));
    remove_when_idle(cx, &root);
}

#[gpui_kit::test]
async fn opens_the_merge_editor_as_a_dialog(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root: PathBuf =
        std::env::temp_dir().join(format!("keel merge dialog {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repo = root.join("repos").join("r");
    std::fs::create_dir_all(&repo).unwrap();
    let commit = |text: &str| {
        std::fs::write(repo.join("f"), text).unwrap();
        git(&repo, &["add", "f"]);
        git(&repo, &["commit", "-q", "-m", "c"]);
    };
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "core.autocrlf", "false"]);
    commit("base\n");
    git(&repo, &["switch", "-q", "-c", "side"]);
    commit("theirs\n");
    git(&repo, &["switch", "-q", "main"]);
    commit("mine\n");
    assert!(
        !std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["merge", "side"])
            .envs(isolation())
            .output()
            .unwrap()
            .status
            .success()
    );

    cx.update(gpui_kit::init);
    let path = root.join("config.toml");
    let (window, view) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let load = || {
                    let git = Git::new(isolation(), None);
                    let version = git.version();
                    Setup {
                        git,
                        env_read: true,
                        secrets: std::sync::Arc::new(crate::secrets::Secrets::new(
                            std::sync::Arc::new(crate::secrets::MemoryVault::default()),
                        )),
                        env: Vec::new(),
                        version,
                    }
                };
                cx.new(|cx| Keel::new(Some(path), load, window, cx))
            })
        })
        .await
        .unwrap();
    wait(cx, &view, |keel| keel.setup.is_some());
    view.update(cx, |keel, cx| {
        keel.add_folders(vec![root.join("repos")], cx)
    });
    wait(cx, &view, |keel| keel.pending.is_some());
    view.update(cx, |keel, cx| keel.accept_pending(cx));
    wait(cx, &view, |keel| {
        keel.rows.len() == 1 && keel.rows[0].info().is_some()
    });
    let tab = cx.update(|cx| crate::config::Tab::Repo(view.read(cx).rows[0].entry.path.clone()));
    let frame = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
    };
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |keel, cx| keel.open_tab(tab, window, cx))
    })
    .unwrap();
    let shown = cx.update(|cx| view.read(cx).shown_repo().unwrap());
    let until =
        |cx: &mut TestAppContext, what: &str, done: &dyn Fn(&mut TestAppContext) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(30);
            while !done(cx) {
                assert!(Instant::now() < deadline, "timed out: {what}");
                std::thread::sleep(Duration::from_millis(10));
                frame(cx);
            }
        };
    until(cx, "status", &|cx| {
        cx.update(|cx| shown.read(cx).status_line().branch.is_some())
    });
    shown.update(cx, |repo, cx| {
        repo.select("f".into(), keel_git::Area::Unstaged, cx)
    });
    until(cx, "conflict", &|cx| {
        cx.update(|cx| shown.read(cx).conflict_file_read().is_some())
    });
    frame(cx);
    shown.update(cx, |repo, cx| repo.open_three(cx));
    // No forced frames from here: the app has to redraw by itself.
    let deadline = Instant::now() + Duration::from_secs(30);
    while !cx.update(|cx| {
        view.read(cx).modals.iter().any(|(modal, _)| {
            matches!(
                modal,
                super::modal::Modal::Repo(_, super::repo::RepoModal::ThreeWay)
            )
        })
    }) {
        assert!(Instant::now() < deadline, "timed out: dialog");
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
    for _ in 0..3 {
        frame(cx);
    }
    // The app asks for another frame to learn the line height; tests run none.
    view.update(cx, |_, cx| cx.notify());
    frame(cx);
    // The buttons stand in the row above the lines they act on.
    let tops = cx
        .update(|cx| shown.read(cx).three_conflict_tops(cx))
        .unwrap();
    for (column, top) in tops.into_iter().enumerate() {
        let button = cx
            .update_window(window, |_, window, _| {
                window.find(("three-accept", column)).bounds()
            })
            .unwrap();
        // Centred in the row above the conflict's first line.
        let off = button.center().y - (top - gpui_kit::px(10.));
        assert!(
            off.abs() < gpui_kit::px(1.),
            "column {column}: off by {off:?}"
        );
    }
    remove_when_idle(cx, &root);
}
