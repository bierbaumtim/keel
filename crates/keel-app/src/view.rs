use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::*;
use keel_git::{Git, GitError, GitOutput, MIN_VERSION, Prompt};
use rust_i18n::t;

/// Result of looking for git at startup.
struct Setup {
    git: Git,
    env_read: bool,
    version: Result<Option<(u32, u32)>, GitError>,
}

impl Setup {
    fn load() -> Self {
        let env = keel_git::login_env();
        let env_read = env.is_some() || cfg!(windows);
        let git = Git::new(env.unwrap_or_default(), std::env::current_exe().ok());
        let version = git.version();
        Self {
            git,
            env_read,
            version,
        }
    }

    fn usable(&self) -> bool {
        matches!(&self.version, Ok(Some(version)) if *version >= MIN_VERSION)
    }
}

pub struct Keel {
    setup: Option<Setup>,
    repo: Option<PathBuf>,
    fetching: bool,
    result: Option<Result<GitOutput, GitError>>,
}

impl Keel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            let setup = cx.background_spawn(async { Setup::load() }).await;
            this.update(cx, |this, cx| {
                this.setup = Some(setup);
                cx.notify();
            })
        })
        .detach();
        Self {
            setup: None,
            repo: None,
            fetching: false,
            result: None,
        }
    }

    fn choose_repo(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return Ok(());
            };
            this.update(cx, |this, cx| {
                // A running fetch belongs to the repository it was started for.
                if !this.fetching {
                    this.repo = paths.into_iter().next();
                    this.result = None;
                    cx.notify();
                }
            })
        })
        .detach();
    }

    fn fetch(&mut self, cx: &mut Context<Self>) {
        let (Some(setup), Some(repo)) = (&self.setup, &self.repo) else {
            return;
        };
        let (git, repo) = (setup.git.clone(), repo.clone());
        self.fetching = true;
        self.result = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { git.fetch(&repo) }).await;
            this.update(cx, |this, cx| {
                this.fetching = false;
                this.result = Some(result);
                cx.notify();
            })
        })
        .detach();
    }

    /// Headline and git's own output, which stays untranslated.
    fn status(&self) -> (String, String) {
        if self.fetching {
            return (t!("fetching").into(), String::new());
        }
        match &self.result {
            None => Default::default(),
            Some(Err(GitError::Timeout)) => (t!("fetch_timeout").into(), String::new()),
            Some(Err(error)) => (t!("fetch_failed").into(), error.to_string()),
            Some(Ok(output)) => {
                let headline = if output.success {
                    t!("fetch_ok")
                } else {
                    match Prompt::refused_in(&output.stderr) {
                        Some(Prompt::Passphrase) => t!("prompt_passphrase"),
                        Some(Prompt::HostKey) => t!("prompt_host_key"),
                        Some(Prompt::Password) => t!("prompt_password"),
                        None => t!("fetch_failed"),
                    }
                };
                (headline.into(), output.stderr.clone())
            }
        }
    }

    fn setup_lines(&self) -> Vec<String> {
        let Some(setup) = &self.setup else {
            return vec![t!("loading_env").into()];
        };
        let number = |(major, minor): (u32, u32)| format!("{major}.{minor}");
        let git = match &setup.version {
            Ok(Some(version)) if setup.usable() => {
                t!("git_ready", version = number(*version))
            }
            Ok(Some(version)) => t!(
                "git_too_old",
                version = number(*version),
                min = number(MIN_VERSION)
            ),
            Ok(None) => t!("git_missing", error = "git --version"),
            Err(error) => t!("git_missing", error = error.to_string()),
        };
        let mut lines = vec![git.into()];
        if !setup.env_read {
            lines.push(t!("env_failed").into());
        }
        lines
    }
}

impl Render for Keel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let usable = self.setup.as_ref().is_some_and(Setup::usable);
        let repo = match &self.repo {
            Some(repo) => repo.display().to_string(),
            None => t!("no_repo").into(),
        };
        let (headline, output) = self.status();
        let muted = cx.theme().muted_foreground;

        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("choose")
                            .label(t!("choose_repo").to_string())
                            .disabled(self.fetching)
                            .on_click(cx.listener(|this, _, _, cx| this.choose_repo(cx))),
                    )
                    .child(
                        Button::new("fetch")
                            .primary()
                            .label(t!("fetch").to_string())
                            .disabled(!usable || self.repo.is_none() || self.fetching)
                            .on_click(cx.listener(|this, _, _, cx| this.fetch(cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("language")
                            .ghost()
                            .label(t!("language").to_string())
                            .on_click(cx.listener(|_, _, _, cx| {
                                let next = if &*rust_i18n::locale() == "de" {
                                    "en"
                                } else {
                                    "de"
                                };
                                rust_i18n::set_locale(next);
                                cx.notify();
                            })),
                    ),
            )
            .child(repo)
            .child(headline)
            .child(
                div()
                    .id("output")
                    .flex_1()
                    .overflow_y_scroll()
                    .text_color(muted)
                    .child(output),
            )
            .child(
                v_flex()
                    .text_sm()
                    .text_color(muted)
                    .children(self.setup_lines()),
            )
    }
}
