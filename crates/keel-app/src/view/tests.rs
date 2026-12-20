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
        cx.run_until_parked();
        if cx.update(|cx| done(view.read(cx))) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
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

    // Projects are listed for selection, remembered and removed without a trace.
    let services = root.join("services");
    for name in ["Api", "Worker"] {
        let dir = services.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{name}.csproj")), "").unwrap();
    }
    view.update(cx, |keel, cx| {
        keel.scan_projects(vec![services.clone()], cx)
    });
    wait(cx, &view, |keel| keel.pending.is_some());
    // What was found is shown on the side it belongs to.
    assert!(cx.update(|cx| view.read(cx).config.overview_servers));
    frame(cx);
    view.update(cx, |keel, cx| keel.accept_pending(cx));
    frame(cx);
    view.update(cx, |keel, cx| keel.show_side(false, cx));
    let saved = crate::config::Config::load(&config).unwrap();
    let names: Vec<String> = saved.servers.iter().map(|s| s.name()).collect();
    assert_eq!(names, ["Api", "Worker"]);
    assert_eq!(saved.server_roots.len(), 1);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |keel, cx| {
            for server in keel.config.servers.clone() {
                keel.remove_server(&server.path, window, cx);
            }
            assert!(keel.config.server_roots.is_empty());
        })
    })
    .unwrap();
    assert!(services.join("Api/Api.csproj").exists());

    let run = |cx: &mut TestAppContext, action: Action| {
        view.update(cx, |keel, cx| {
            keel.run(action, keel.targets(), true, cx);
        });
        wait(cx, &view, |keel| {
            keel.running.is_none() && keel.refreshing.is_empty()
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
            keel.grouped = true;
            keel.branch
                .update(cx, |input, cx| input.set_value("only", window, cx));
            keel.arrange(cx);
        });
        window.render_frame(cx);
    })
    .unwrap();

    wait(cx, &view, |keel| {
        keel.details.as_ref().is_some_and(|details| {
            Some(&details.path) == keel.focused.as_ref() && !details.commits.is_empty()
        })
    });
    frame(cx);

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
        cx.simulate_keystrokes(window, keys);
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

    // Its open tab goes with it.
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |keel, cx| {
            let path = keel.rows[0].entry.path.clone();
            keel.open_tab(Tab::Repo(path.clone()), window, cx);
            keel.rows[0].checked = true;
            keel.remove_checked(window, cx);
            assert!(!keel.tabs.contains(&Tab::Repo(path)));
        });
    })
    .unwrap();
    frame(cx);
    cx.update(|cx| assert_eq!(view.read(cx).rows.len(), 1));
    std::fs::remove_dir_all(&root).unwrap();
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

/// A stand-in for the SDK: the "app" is `nc` listening, as a child of its own.
#[cfg(unix)]
#[gpui_kit::test]
async fn runs_a_server_and_asks_before_quitting(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;

    use super::server::State;
    use super::servers::ServerAction;

    cx.executor().allow_parking();
    let root: PathBuf = std::env::temp_dir().join(format!("keel serve {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let project = root.join("Api.csproj");
    std::fs::write(&project, "").unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let script = root.join("dotnet");
    std::fs::write(
        &script,
        format!(
            r#"#!/bin/sh
[ "$1" = --version ] && {{ echo 8.0.100; exit 0; }}
[ "$1" = build ] && {{ sleep 0.3; echo built; exit 0; }}
# A second project: a service without a port.
case "$3" in *Worker*) exec sleep 30;; esac
printf '\033[32minfo\033[0m: listening on https://localhost:{port}\n'
echo 'warn: something odd'
/usr/bin/nc -l 127.0.0.1 {port} &
wait
"#
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let config = root.join("config.toml");
    let saved = crate::config::Config {
        dotnet: Some(script.display().to_string()),
        server_roots: vec![root.clone()],
        servers: vec![crate::config::ServerEntry {
            label: None,
            path: project.clone(),
            root: root.clone(),
        }],
        tabs: vec![crate::config::Tab::Server(project.clone())],
        ..Default::default()
    };
    saved.save(&config).unwrap();

    cx.update(gpui_kit::init);
    let (window, view) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let load = || {
                    let git = Git::new(isolation(), None);
                    let version = git.version();
                    Setup {
                        git,
                        env_read: true,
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
    wait(cx, &view, |keel| keel.setup.is_some());
    frame(cx);
    view.update(cx, |keel, cx| {
        keel.server_action(&project, ServerAction::Start, cx)
    });

    // The loops sleep on timers, which only pass when the clock is moved.
    let until = |cx: &mut TestAppContext, wanted: &dyn Fn(State, usize) -> bool| {
        for _ in 0..600 {
            cx.executor().advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
            let now = cx.update(|cx| {
                let keel = view.read(cx);
                let server = keel.servers[&project].0.read(cx);
                (server.state(), server.ports().len())
            });
            if wanted(now.0, now.1) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "server never got there: {}",
            cx.update(|cx| view.read(cx).servers[&project].0.read(cx).text())
        );
    };
    until(cx, &|state, ports| state == State::Running && ports == 1);
    frame(cx);
    cx.update(|cx| {
        let server = view.read(cx).servers[&project].0.read(cx);
        assert!(server.text().contains("info: listening"));
        assert_eq!(server.url(port), format!("https://localhost:{port}"));
        assert_eq!(server.issues(), (0, 1));
        assert!(server.uptime().is_some());
    });

    cx.update(|cx| {
        let server = view.read(cx).servers[&project].0.read(cx);
        assert_eq!(server.matching("WARN: Some").len(), 1);
        assert!(server.matching("").len() > 1);
        assert!(server.matching("nowhere").is_empty());
    });

    // Pulling the repository it runs from asks first, fetching does not.
    view.update(cx, |keel, cx| {
        let entry = crate::config::RepoEntry {
            path: root.clone(),
            main: None,
            root: None,
        };
        keel.add(vec![entry], cx);
        keel.run_checked(Action::Pull(keel_git::PullMode::FfOnly), vec![0], cx);
        assert_eq!(keel.confirm.as_ref().map(|c| c.servers), Some(1));
        assert!(keel.running.is_none());
    });
    frame(cx);
    view.update(cx, |keel, cx| {
        keel.confirm = None;
        keel.run_checked(Action::Fetch { prune: true }, vec![0], cx);
        assert!(keel.confirm.is_none() && keel.running.is_some());
    });
    wait(cx, &view, |keel| {
        keel.running.is_none() && keel.refreshing.is_empty()
    });
    // The settings show the path in use.
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |keel, cx| {
            keel.open_tab(crate::config::Tab::Settings, window, cx)
        })
    })
    .unwrap();
    frame(cx);

    // Several servers are picked for a group at once, and one gets a name.
    // Real keys, so that the dialog's focus is checked too.
    let other = root.join("Other.csproj");
    let group = cx
        .update_window(window, |_, window, cx| {
            view.update(cx, |keel, cx| {
                keel.config.servers.push(crate::config::ServerEntry {
                    path: other.clone(),
                    root: root.clone(),
                    label: None,
                });
                let group = keel.new_group(window, cx);
                keel.pick_for_group(group.clone(), cx);
                group
            })
        })
        .unwrap();
    frame(cx);
    cx.simulate_keystrokes(window, "space down space");
    frame(cx);
    assert_eq!(
        cx.update(|cx| view.read(cx).picking.as_ref().map(|p| p.checked.len())),
        Some(2)
    );
    cx.simulate_keystrokes(window, "enter");
    frame(cx);
    cx.update(|cx| {
        assert_eq!(
            view.read(cx).config.groups[0].servers,
            [project.clone(), other.clone()]
        );
    });

    // Escape leaves without adding; with nothing ticked, enter adds the one
    // under the cursor.
    let open = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, _, cx| {
            view.update(cx, |keel, cx| {
                keel.config.groups[0].servers.clear();
                keel.pick_for_group(group.clone(), cx);
            })
        })
        .unwrap();
        frame(cx);
    };
    open(cx);
    cx.simulate_keystrokes(window, "space escape");
    frame(cx);
    cx.update(|cx| assert!(view.read(cx).config.groups[0].servers.is_empty()));
    // Enter on "Cancel", one stop on from the list, must not add.
    open(cx);
    cx.simulate_keystrokes(window, "space tab enter");
    frame(cx);
    cx.update(|cx| assert!(view.read(cx).config.groups[0].servers.is_empty()));
    // Enter on "Add", two stops on, does.
    open(cx);
    cx.simulate_keystrokes(window, "space tab tab enter");
    frame(cx);
    cx.update(|cx| {
        assert_eq!(
            view.read(cx).config.groups[0].servers,
            std::slice::from_ref(&project)
        );
    });
    open(cx);
    cx.simulate_keystrokes(window, "down enter");
    frame(cx);
    cx.update(|cx| {
        assert_eq!(
            view.read(cx).config.groups[0].servers,
            std::slice::from_ref(&other)
        );
    });

    cx.update_window(window, |_, window, cx| {
        view.update(cx, |keel, cx| {
            let file = keel.server_name(&other);
            keel.rename_server(&other, " Billing ", cx);
            assert_eq!(keel.server_name(&other), "Billing");
            keel.rename_server(&other, "", cx);
            assert_eq!(keel.server_name(&other), file);
            keel.delete_group(&group, window, cx);
            keel.remove_server(&other, window, cx);
            keel.open_tab(crate::config::Tab::Server(project.clone()), window, cx);
            keel.start_rename(super::group::Renamed::Server(project.clone()), window, cx);
        })
    })
    .unwrap();
    frame(cx);
    view.update(cx, |keel, _| keel.renaming = None);

    // The overview's server side lists it, and the keys tick and open it.
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |keel, cx| {
            keel.open_tab(crate::config::Tab::Overview, window, cx);
            keel.show_side(true, cx);
            keel.server_overview_key("down", window, cx);
            keel.server_overview_key("space", window, cx);
            assert!(keel.checked_servers.contains(&project));
        })
    })
    .unwrap();
    frame(cx);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |keel, cx| {
            keel.group_servers(window, cx);
            assert_eq!(
                keel.config.groups[0].servers,
                std::slice::from_ref(&project)
            );
            let name = keel.config.groups[0].name.clone();
            keel.delete_group(&name, window, cx);
            keel.open_tab(crate::config::Tab::Overview, window, cx);
            keel.server_overview_key("enter", window, cx);
            assert_eq!(
                keel.tabs[keel.active],
                crate::config::Tab::Server(project.clone())
            );
        })
    })
    .unwrap();
    assert!(
        crate::config::Config::load(&root.join("config.toml"))
            .unwrap()
            .overview_servers
    );

    cx.update_window(window, |_, _, cx| {
        view.update(cx, |keel, cx| {
            assert!(!keel.may_close(cx), "a server is running");
            assert!(keel.quit_asked);
        })
    })
    .unwrap();
    frame(cx);

    view.update(cx, |keel, cx| {
        keel.server_action(&project, ServerAction::Stop, cx)
    });
    until(cx, &|state, ports| state == State::Stopped && ports == 0);
    view.update(cx, |keel, cx| {
        keel.server_action(&project, ServerAction::Restart, cx)
    });
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(view.read(cx).server_state(&project, cx), State::Stopped);
    });
    frame(cx);
    view.update(cx, |keel, cx| assert!(keel.may_close(cx)));

    // A group starts all of its servers, building one after another.
    let worker = root.join("Worker.csproj");
    std::fs::write(&worker, "").unwrap();
    let name = cx
        .update_window(window, |_, window, cx| {
            view.update(cx, |keel, cx| {
                keel.config.servers.push(crate::config::ServerEntry {
                    label: None,
                    path: worker.clone(),
                    root: root.clone(),
                });
                keel.new_group(window, cx);
                let name = keel.config.groups[0].name.clone();
                keel.add_to_group(&name, project.clone(), cx);
                keel.add_to_group(&name, worker.clone(), cx);
                keel.rename_group(&name, "Backend", cx);
                keel.rename_group("Backend", "  ", cx);
                assert_eq!(
                    keel.tabs[keel.active],
                    crate::config::Tab::Group("Backend".into())
                );
                "Backend".to_owned()
            })
        })
        .unwrap();
    frame(cx);
    view.update(cx, |keel, cx| {
        keel.group_action(&name, ServerAction::Start, cx)
    });
    cx.run_until_parked();
    let states = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let keel = view.read(cx);
            [&project, &worker].map(|path| keel.server_state(path, cx))
        })
    };
    assert_eq!(states(cx), [State::Building, State::Waiting]);
    let both = |cx: &mut TestAppContext, wanted: [State; 2]| {
        for _ in 0..600 {
            cx.executor().advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
            let now = states(cx);
            assert!(
                now.iter().filter(|s| **s == State::Building).count() < 2,
                "two builds at once"
            );
            if now == wanted {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("servers never got there: {:?}", states(cx));
    };
    // The one without a port counts as starting until it has had its time.
    both(cx, [State::Running, State::Starting]);
    frame(cx);
    view.update(cx, |keel, cx| {
        keel.maximized = Some(worker.clone());
        cx.notify();
    });
    frame(cx);
    view.update(cx, |keel, cx| {
        keel.group_action(&name, ServerAction::Stop, cx)
    });
    both(cx, [State::Stopped, State::Stopped]);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |keel, cx| keel.delete_group("Backend", window, cx))
    })
    .unwrap();
    let saved = crate::config::Config::load(&root.join("config.toml")).unwrap();
    assert!(saved.groups.is_empty());
    assert!(
        !saved
            .tabs
            .contains(&crate::config::Tab::Group("Backend".into()))
    );
    std::fs::remove_dir_all(root).unwrap();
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
    let _ = std::fs::remove_dir_all(&root);
}
