//! The settings page. An empty field, or a box left as it was, follows the
//! built-in default.

use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use rust_i18n::t;

use super::Keel;
use super::style::{clickable, panel};
use crate::config::{CONSOLE_LINES, JOBS};

/// A setting typed as text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Field {
    CodeFont,
    CodeSize,
    Timeout,
    Jobs,
    Depth,
    Skip,
    Dotnet,
    Lines,
    Grace,
}

impl Field {
    fn key(self) -> &'static str {
        match self {
            Field::CodeFont => "code_font",
            Field::CodeSize => "code_size",
            Field::Timeout => "network_timeout",
            Field::Jobs => "git_jobs",
            Field::Depth => "scan_depth",
            Field::Skip => "scan_skip",
            Field::Dotnet => "dotnet_path",
            Field::Lines => "console_lines",
            Field::Grace => "stop_grace",
        }
    }

    fn label(self) -> String {
        t!(self.key()).into()
    }

    /// What applies while the field is empty; for the folders, an example.
    fn default_text(self) -> String {
        match self {
            Field::CodeFont => t!("theme_default").into(),
            Field::CodeSize => "13".into(),
            Field::Timeout => keel_git::NETWORK_TIMEOUT.as_secs().to_string(),
            Field::Jobs => JOBS.to_string(),
            Field::Depth => keel_git::MAX_DEPTH.to_string(),
            Field::Skip => t!("scan_skip_example").into(),
            Field::Dotnet => "dotnet".into(),
            Field::Lines => CONSOLE_LINES.to_string(),
            Field::Grace => keel_dotnet::GRACE.as_secs().to_string(),
        }
    }
}

impl Keel {
    fn setting(&self, field: Field) -> String {
        let config = &self.config;
        let number = |value: Option<u64>| value.map(|v| v.to_string());
        match field {
            Field::CodeFont => config.code_font.clone(),
            Field::CodeSize => config.code_size.map(|v| v.to_string()),
            Field::Timeout => number(config.network_timeout),
            Field::Jobs => number(config.git_jobs.map(|v| v as u64)),
            Field::Depth => number(config.scan_depth.map(|v| v as u64)),
            Field::Skip => Some(config.scan_skip.join(", ")),
            Field::Dotnet => config.dotnet.clone(),
            Field::Lines => number(config.console_lines.map(|v| v as u64)),
            Field::Grace => number(config.stop_grace),
        }
        .unwrap_or_default()
    }

    /// Takes over what a field holds; anything that is no value is the default.
    pub(super) fn set_setting(
        &mut self,
        field: Field,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = text.trim();
        let word = (!text.is_empty()).then(|| text.to_owned());
        let config = &mut self.config;
        match field {
            Field::CodeFont => config.code_font = word,
            Field::CodeSize => config.code_size = text.parse().ok(),
            Field::Timeout => config.network_timeout = text.parse().ok(),
            Field::Jobs => config.git_jobs = text.parse().ok(),
            Field::Depth => config.scan_depth = text.parse().ok(),
            Field::Skip => {
                config.scan_skip = text
                    .split(',')
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
                    .collect()
            }
            Field::Dotnet => config.dotnet = word,
            Field::Lines => config.console_lines = text.parse().ok(),
            Field::Grace => config.stop_grace = text.parse().ok(),
        }
        self.save();
        match field {
            Field::CodeFont | Field::CodeSize => self.apply_theme(window, cx),
            Field::Timeout => {
                if let Some(setup) = &self.setup {
                    setup.git.set_network_timeout(self.config.network_seconds());
                }
            }
            Field::Dotnet | Field::Lines | Field::Grace => self.configure_servers(cx),
            Field::Jobs | Field::Depth | Field::Skip => {}
        }
        cx.notify();
    }

    /// The input of a field, created when it is first shown, and its row.
    fn field_row(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let input = match self.fields.get(&field) {
            Some((input, _)) => input.clone(),
            None => {
                let (value, placeholder) = (self.setting(field), field.default_text());
                let input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(placeholder)
                        .default_value(value)
                });
                let changed = cx.subscribe_in(
                    &input,
                    window,
                    move |this, input, event: &InputEvent, window, cx| {
                        if matches!(event, InputEvent::Change) {
                            let value = input.read(cx).value();
                            this.set_setting(field, &value, window, cx);
                        }
                    },
                );
                self.fields.insert(field, (input.clone(), changed));
                input
            }
        };
        let reset = (!self.setting(field).is_empty()).then(|| {
            let input = input.clone();
            clickable(field.key())
                .ghost()
                .label(t!("reset").to_string())
                .on_click(cx.listener(move |this, _, window, cx| {
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                    this.set_setting(field, "", window, cx);
                }))
        });
        h_flex()
            .gap_2()
            .child(div().w(px(320.)).child(field.label()))
            .child(div().w(px(260.)).child(Input::new(&input)))
            .children(reset)
    }

    /// A yes or no; only a choice other than `default` is stored.
    fn flag(
        &self,
        id: &'static str,
        value: Option<bool>,
        default: bool,
        store: fn(&mut Self, Option<bool>),
        cx: &mut Context<Self>,
    ) -> Checkbox {
        Checkbox::new(id)
            .cursor_pointer()
            .label(t!(id).to_string())
            .checked(value.unwrap_or(default))
            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                store(this, (*checked != default).then_some(*checked));
                this.save();
                cx.notify();
            }))
    }

    pub(super) fn settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let [font, size, timeout, jobs, depth, skip, dotnet, lines, grace] = [
            Field::CodeFont,
            Field::CodeSize,
            Field::Timeout,
            Field::Jobs,
            Field::Depth,
            Field::Skip,
            Field::Dotnet,
            Field::Lines,
            Field::Grace,
        ]
        .map(|field| self.field_row(field, window, cx));
        let wrap = self.flag(
            "wrap_files",
            self.config.wrap_files,
            false,
            |this, value| this.config.wrap_files = value,
            cx,
        );
        let prune = self.flag(
            "fetch_prune",
            Some(self.config.prune),
            true,
            |this, value| this.config.prune = value.unwrap_or(true),
            cx,
        );
        let signoff = self.flag(
            "signoff_default",
            self.config.signoff,
            false,
            |this, value| this.config.signoff = value,
            cx,
        );
        let focus = self.flag(
            "refresh_on_focus",
            self.config.refresh_on_focus,
            true,
            |this, value| this.config.refresh_on_focus = value,
            cx,
        );
        let choice = |id: &'static str, label: String, chosen: bool| {
            let button = clickable(id).label(label);
            if chosen { button.primary() } else { button }
        };
        let theme = |id: &'static str, value: &'static str, label: String| {
            choice(id, label, self.config.theme == value)
                .on_click(cx.listener(move |this, _, window, cx| this.set_theme(value, window, cx)))
        };
        let language = |id: &'static str, value: &'static str, label: &str| {
            choice(id, label.into(), &*rust_i18n::locale() == value).on_click(cx.listener(
                move |this, _, _, cx| {
                    rust_i18n::set_locale(value);
                    this.config.language = Some(value.into());
                    this.save();
                    cx.notify();
                },
            ))
        };
        let pull = |id: &'static str, value: &'static str, label: String| {
            choice(id, label, self.config.pull == value).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.config.pull = value.into();
                    this.save();
                    cx.notify();
                },
            ))
        };
        let section = |title: String, cx: &App| panel(cx).gap_2().child(title);
        let appearance = section(t!("appearance").into(), cx)
            .child(
                h_flex()
                    .gap_2()
                    .child(theme("theme-system", "system", t!("theme_system").into()))
                    .child(theme("theme-light", "light", t!("theme_light").into()))
                    .child(theme("theme-dark", "dark", t!("theme_dark").into())),
            )
            .child(t!("language_label").to_string())
            .child(
                h_flex()
                    .gap_2()
                    .child(language("language-de", "de", "Deutsch"))
                    .child(language("language-en", "en", "English")),
            )
            .child(font)
            .child(size)
            .child(wrap);
        let git = section(t!("git").into(), cx)
            .child(t!("default_pull").to_string())
            .child(
                h_flex()
                    .gap_2()
                    .child(pull(
                        "default-ff-only",
                        "ff-only",
                        t!("pull_ff_only").into(),
                    ))
                    .child(pull("default-merge", "merge", t!("pull_merge").into()))
                    .child(pull("default-rebase", "rebase", t!("pull_rebase").into())),
            )
            .child(prune)
            .child(signoff)
            .child(focus)
            .child(timeout)
            .child(jobs);
        let scans = section(t!("scans").into(), cx).child(depth).child(skip);
        let servers = section(t!("servers").into(), cx)
            .child(dotnet)
            .child(lines)
            .child(grace);
        div()
            .id("settings")
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .gap_2()
                    .child(appearance)
                    .child(git)
                    .child(scans)
                    .child(servers),
            )
            .into_any_element()
    }
}
