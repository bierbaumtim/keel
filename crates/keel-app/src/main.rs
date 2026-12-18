#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

extern crate gpui_kit as gpui;

use gpui_kit::{AppContext as _, TaskExt as _};

mod view;

rust_i18n::i18n!("locales", fallback = "en");

fn main() {
    // Git and ssh start this same binary when they want to ask something.
    if std::env::var_os("KEEL_ASKPASS").is_some() {
        let prompt = std::env::args().nth(1).unwrap_or_default();
        eprintln!("{}{}", keel_git::PROMPT_MARKER, prompt.replace('\n', " "));
        std::process::exit(1);
    }

    let german = sys_locale::get_locale().is_some_and(|locale| locale.starts_with("de"));
    rust_i18n::set_locale(if german { "de" } else { "en" });

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(view::Keel::new))
                .detach_and_log_err(cx);
            cx.activate(true);
        });
}
