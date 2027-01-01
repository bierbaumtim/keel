//! The settings page. An empty field, or a box left as it was, follows the
//! built-in default.

use gpui_kit::component::IndexPath;
use gpui_kit::component::combobox::{Combobox, ComboboxEvent, ComboboxState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::setting::{
    NumberFieldOptions, SettingField, SettingGroup, SettingItem, SettingPage, Settings,
};
use gpui_kit::component::v_flex;
use gpui_kit::*;
use keel_plugin_protocol::FieldKind;
use rust_i18n::t;

use super::Keel;
use crate::config::{Config, JOBS};
use crate::redact;

pub(super) type Choice = ComboboxState<SearchableVec<SharedString>>;

/// What `Config::pull` can be, in the order the list shows them.
const PULL_MODES: [&str; 3] = ["ff-only", "merge", "rebase"];

/// A setting typed as text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Field {
    CodeFont,
    CodeSize,
    Timeout,
    Jobs,
    Depth,
    Skip,
    Redact,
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
            Field::Redact => "redact_patterns",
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
            Field::Redact => t!("redact_patterns_example").into(),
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
            Field::Redact => Some(config.redact_patterns.join(", ")),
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
            Field::Skip => config.scan_skip = list(text),
            Field::Redact => config.redact_patterns = list(text),
        }
        self.save();
        match field {
            Field::CodeFont | Field::CodeSize => self.apply_theme(window, cx),
            Field::Timeout => {
                if let Some(setup) = &self.setup {
                    setup.git.set_network_timeout(self.config.network_seconds());
                }
            }
            Field::Jobs | Field::Depth | Field::Skip | Field::Redact => {}
        }
        cx.notify();
    }

    /// The input of a text field, created when it is first shown. Not the
    /// component's own: that one writes the stored value back while typing.
    fn field_input(
        &mut self,
        field: Field,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some((input, _)) = self.fields.get(&field) {
            return input.clone();
        }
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

    fn text_item(
        &mut self,
        field: Field,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SettingItem {
        let input = self.field_input(field, window, cx);
        let shown = input.clone();
        let (read, keel) = (cx.entity(), cx.entity());
        let control =
            SettingField::render(move |_, _, _| div().w(px(260.)).child(Input::new(&shown)))
                .on_reset(
                    move |cx| !read.read(cx).setting(field).is_empty(),
                    move |window, cx| {
                        input.update(cx, |input, cx| input.set_value("", window, cx));
                        keel.update(cx, |keel, cx| keel.set_setting(field, "", window, cx));
                    },
                );
        SettingItem::new(field.label(), control)
    }

    /// A list to pick one of `items` from, created when it is first shown.
    #[allow(
        clippy::too_many_arguments,
        reason = "one for each part of the setting"
    )]
    fn choice(
        &mut self,
        id: &'static str,
        items: impl FnOnce(&App) -> Vec<SharedString>,
        chosen: fn(&Self, &[SharedString]) -> usize,
        store: fn(&mut Self, usize, &SharedString, &mut Window, &mut Context<Self>),
        searchable: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Choice> {
        if let Some((state, _)) = self.choices.get(id) {
            return state.clone();
        }
        let items = items(cx);
        let selected = vec![IndexPath::default().row(chosen(self, &items))];
        let all = items.clone();
        let state = cx.new(|cx| {
            ComboboxState::new(SearchableVec::new(items), selected, window, cx)
                .searchable(searchable)
        });
        let picked = cx.subscribe_in(
            &state,
            window,
            move |this, _, event: &ComboboxEvent<SearchableVec<SharedString>>, window, cx| {
                let ComboboxEvent::Change(values) = event else {
                    return;
                };
                if let Some(value) = values.first()
                    && let Some(at) = all.iter().position(|item| item == value)
                {
                    store(this, at, value, window, cx);
                }
            },
        );
        self.choices.insert(id, (state.clone(), picked));
        state
    }

    /// The installed fonts, after the entry for the theme's own.
    fn font_item(&mut self, window: &mut Window, cx: &mut Context<Self>) -> SettingItem {
        let state = self.choice(
            "code_font",
            |cx| {
                let fonts = cx.text_system().all_font_names();
                // Names with a leading dot are the system's private fonts.
                let fonts = fonts.into_iter().filter(|name| !name.starts_with('.'));
                std::iter::once(SharedString::from(t!("theme_default").to_string()))
                    .chain(fonts.map(SharedString::from))
                    .collect()
            },
            |this, items| {
                let font = this.config.code_font.as_deref();
                font.and_then(|font| items.iter().position(|item| item == font))
                    .unwrap_or_default()
            },
            |this, at, font, window, cx| {
                let font = if at == 0 { "" } else { font.as_ref() };
                this.set_setting(Field::CodeFont, font, window, cx);
            },
            true,
            window,
            cx,
        );
        let shown = state.clone();
        let (read, keel) = (cx.entity(), cx.entity());
        let control =
            SettingField::render(move |_, _, _| div().w(px(260.)).child(Combobox::new(&shown)))
                .on_reset(
                    move |cx| read.read(cx).config.code_font.is_some(),
                    move |window, cx| {
                        state.update(cx, |state, cx| {
                            state.set_selected_indices([IndexPath::default()], window, cx)
                        });
                        keel.update(cx, |keel, cx| {
                            keel.set_setting(Field::CodeFont, "", window, cx)
                        });
                    },
                );
        SettingItem::new(Field::CodeFont.label(), control)
    }

    fn pull_item(&mut self, window: &mut Window, cx: &mut Context<Self>) -> SettingItem {
        let state = self.choice(
            "default_pull",
            |_| {
                [t!("pull_ff_only"), t!("pull_merge"), t!("pull_rebase")]
                    .map(|label| SharedString::from(label.to_string()))
                    .to_vec()
            },
            |this, _| {
                let chosen = PULL_MODES.iter().position(|mode| *mode == this.config.pull);
                chosen.unwrap_or_default()
            },
            |this, at, _, _, cx| {
                if let Some(mode) = PULL_MODES.get(at) {
                    this.config.pull = (*mode).into();
                    this.save();
                    cx.notify();
                }
            },
            false,
            window,
            cx,
        );
        let control =
            SettingField::render(move |_, _, _| div().w(px(260.)).child(Combobox::new(&state)));
        SettingItem::new(t!("default_pull").to_string(), control)
    }

    /// A number; only one other than `default` is stored.
    fn number_item(
        field: Field,
        default: f64,
        (min, max): (f64, f64),
        cx: &mut Context<Self>,
    ) -> SettingItem {
        let (read, keel) = (cx.entity(), cx.entity());
        let options = NumberFieldOptions { min, max, step: 1. };
        let control = SettingField::number_input(
            options,
            move |cx| read.read(cx).setting(field).parse().unwrap_or(default),
            move |value: f64, cx| {
                let value = value.round();
                let text = if value == default {
                    String::new()
                } else {
                    value.to_string()
                };
                later(&keel, cx, move |keel, window, cx| {
                    keel.set_setting(field, &text, window, cx)
                });
            },
        )
        .default_value(default);
        SettingItem::new(field.label(), control)
    }

    /// A yes or no; only a choice other than `default` is stored.
    fn flag_item(
        id: &'static str,
        default: bool,
        value: fn(&Config) -> bool,
        store: fn(&mut Config, Option<bool>),
        cx: &mut Context<Self>,
    ) -> SettingItem {
        let (read, keel) = (cx.entity(), cx.entity());
        let control = SettingField::checkbox(
            move |cx| value(&read.read(cx).config),
            move |checked, cx| {
                later(&keel, cx, move |keel, _, cx| {
                    store(&mut keel.config, (checked != default).then_some(checked));
                    keel.save();
                    cx.notify();
                })
            },
        )
        .default_value(default);
        SettingItem::new(t!(id).to_string(), control)
    }

    fn theme_item(cx: &mut Context<Self>) -> SettingItem {
        let (read, keel) = (cx.entity(), cx.entity());
        let options = vec![
            option("system", t!("theme_system")),
            option("light", t!("theme_light")),
            option("dark", t!("theme_dark")),
        ];
        let control = SettingField::dropdown(
            options,
            move |cx| read.read(cx).config.theme.clone().into(),
            move |value: SharedString, cx| {
                later(&keel, cx, move |keel, window, cx| {
                    keel.set_theme(&value, window, cx)
                })
            },
        )
        .default_value("system");
        SettingItem::new(t!("theme_label").to_string(), control)
    }

    fn language_item(cx: &mut Context<Self>) -> SettingItem {
        let keel = cx.entity();
        let options = vec![
            option("de", "Deutsch".into()),
            option("en", "English".into()),
        ];
        let control = SettingField::dropdown(
            options,
            |_| rust_i18n::locale().to_string().into(),
            move |value: SharedString, cx| {
                later(&keel, cx, move |keel, _, cx| {
                    rust_i18n::set_locale(&value);
                    keel.config.language = Some(value.to_string());
                    // Their texts are in the language left.
                    keel.fields.clear();
                    keel.choices.clear();
                    keel.plugin_language(&value, cx);
                    keel.save();
                    cx.notify();
                })
            },
        );
        SettingItem::new(t!("language_label").to_string(), control)
    }

    pub(super) fn settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let appearance = [
            Self::theme_item(cx),
            Self::language_item(cx),
            self.font_item(window, cx),
            Self::number_item(Field::CodeSize, 13., (8., 32.), cx),
            Self::flag_item(
                "overview_plugin_label",
                false,
                |config| config.overview_plugin_label.unwrap_or(false),
                |config, value| config.overview_plugin_label = value,
                cx,
            ),
            Self::flag_item(
                "wrap_files",
                false,
                |config| config.wrap_files.unwrap_or(false),
                |config, value| config.wrap_files = value,
                cx,
            ),
        ];
        let timeout = keel_git::NETWORK_TIMEOUT.as_secs() as f64;
        let git = [
            self.pull_item(window, cx),
            Self::flag_item(
                "fetch_prune",
                true,
                |config| config.prune,
                |config, value| config.prune = value.unwrap_or(true),
                cx,
            ),
            Self::flag_item(
                "signoff_default",
                false,
                |config| config.signoff.unwrap_or(false),
                |config, value| config.signoff = value,
                cx,
            ),
            Self::flag_item(
                "merge_editor_default",
                false,
                |config| config.merge_editor.unwrap_or(false),
                |config, value| config.merge_editor = value,
                cx,
            ),
            Self::flag_item(
                "refresh_on_focus",
                true,
                |config| config.refresh_on_focus.unwrap_or(true),
                |config, value| config.refresh_on_focus = value,
                cx,
            ),
            Self::number_item(Field::Timeout, timeout, (10., 3600.), cx),
            Self::number_item(Field::Jobs, JOBS as f64, (1., 64.), cx),
        ];
        let depth = keel_git::MAX_DEPTH as f64;
        let scans = [
            Self::number_item(Field::Depth, depth, (1., 32.), cx),
            self.text_item(Field::Skip, window, cx),
        ];
        let secrets = SettingGroup::new()
            .items([self.text_item(Field::Redact, window, cx)])
            .footer(|_, _| {
                let built_in = [redact::VALUES, redact::KEYED, redact::WHOLE];
                let [values, keyed, whole] = built_in.map(|patterns| patterns.join(", "));
                v_flex()
                    .gap_1()
                    .child(t!("redact_values", patterns = values).to_string())
                    .child(t!("redact_keyed", patterns = keyed).to_string())
                    .child(t!("redact_whole", patterns = whole).to_string())
            });
        let page = |title: String, items: Vec<SettingItem>| {
            SettingPage::new(title).group(SettingGroup::new().items(items))
        };
        let mut pages = vec![
            page(t!("appearance").into(), appearance.into()),
            page(t!("git").into(), git.into()),
            page(t!("scans").into(), scans.into()),
            SettingPage::new(t!("secrets").to_string()).group(secrets),
            self.plugin_settings(cx),
        ];
        pages.extend(self.plugin_setting_pages(window, cx));
        div()
            .size_full()
            .child(Settings::new("settings").pages(pages))
            .into_any_element()
    }

    /// A page for each running plugin that has settings, as it described them.
    fn plugin_setting_pages(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<SettingPage> {
        let mut ids: Vec<String> = self
            .host
            .loaded
            .iter()
            .filter(|(_, loaded)| loaded.has_settings())
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort();
        let mut pages = Vec::new();
        for id in ids {
            let (name, settings) = {
                let Some(loaded) = self.host.loaded.get(&id) else {
                    continue;
                };
                (loaded.display_name(&id), loaded.settings().to_vec())
            };
            let mut items = Vec::new();
            for setting in settings {
                let (read, keel) = (cx.entity(), cx.entity());
                let (plugin, key) = (id.clone(), setting.id.clone());
                let current = {
                    let (plugin, key) = (plugin.clone(), key.clone());
                    move |cx: &App| read.read(cx).plugin_value(&plugin, &key)
                };
                let store = {
                    let (plugin, key) = (plugin.clone(), key.clone());
                    move |value: serde_json::Value, cx: &mut App| {
                        let (plugin, key) = (plugin.clone(), key.clone());
                        later(&keel, cx, move |keel, _, cx| {
                            keel.plugin_setting(&plugin, &key, value, cx)
                        })
                    }
                };
                let label = setting.label.clone();
                let mut item = match setting.kind {
                    FieldKind::Flag => SettingItem::new(
                        label,
                        SettingField::checkbox(
                            move |cx| current(cx).as_bool().unwrap_or(false),
                            move |checked, cx| store(checked.into(), cx),
                        ),
                    ),
                    FieldKind::Number => {
                        let options = NumberFieldOptions {
                            min: setting.min.unwrap_or(0.),
                            max: setting.max.unwrap_or(1e9),
                            step: 1.,
                        };
                        SettingItem::new(
                            label,
                            SettingField::number_input(
                                options,
                                move |cx| current(cx).as_f64().unwrap_or_default(),
                                move |value: f64, cx| store(value.round().into(), cx),
                            ),
                        )
                    }
                    FieldKind::Text | FieldKind::Unknown => {
                        let input = self.plugin_input(&id, &setting, window, cx);
                        let field = SettingField::render(move |_, _, _| {
                            div().w(px(260.)).child(Input::new(&input))
                        });
                        SettingItem::new(label, field)
                    }
                };
                if let Some(text) = setting.description.clone() {
                    item = item.description(text);
                }
                items.push(item);
            }
            pages.push(SettingPage::new(name).group(SettingGroup::new().items(items)));
        }
        pages
    }

    /// The text field of a plugin's setting, made when first shown; typing
    /// tells the plugin.
    fn plugin_input(
        &mut self,
        id: &str,
        setting: &keel_plugin_protocol::Field,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let key = (id.to_owned(), setting.id.clone());
        if let Some((input, _)) = self.host.inputs.get(&key) {
            return input.clone();
        }
        let value = self.plugin_value(id, &setting.id);
        let value = value.as_str().unwrap_or_default().to_owned();
        let placeholder = setting.placeholder.clone().unwrap_or_default();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .default_value(value)
        });
        let (plugin, name) = key.clone();
        let changed = cx.subscribe_in(
            &input,
            window,
            move |this, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    this.plugin_setting(&plugin, &name, value.into(), cx);
                }
            },
        );
        self.host.inputs.insert(key, (input.clone(), changed));
        input
    }
}

/// The entries of a comma separated field.
fn list(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

fn option(value: &'static str, label: std::borrow::Cow<str>) -> (SharedString, SharedString) {
    (value.into(), label.to_string().into())
}

/// Runs `change` once the field that calls this is done: its callback has no
/// window.
fn later(
    keel: &Entity<Keel>,
    cx: &mut App,
    change: impl FnOnce(&mut Keel, &mut Window, &mut Context<Keel>) + 'static,
) {
    let window = cx.active_window().or_else(|| cx.windows().first().copied());
    let keel = keel.clone();
    cx.defer(move |cx| {
        if let Some(window) = window {
            let _ = window.update(cx, |_, window, cx| {
                keel.update(cx, |keel, cx| change(keel, window, cx))
            });
        }
    });
}
