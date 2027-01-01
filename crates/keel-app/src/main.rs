#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

extern crate gpui_kit as gpui;

use gpui_kit::component::TitleBar;
use gpui_kit::{AppContext as _, TaskExt as _, WindowBounds, WindowOptions};

mod config;
mod model;
mod plugin;
mod redact;
mod remote;
mod secrets;
mod view;
mod worker;

rust_i18n::i18n!("locales", fallback = "en");

fn main() {
    // Git and ssh start this same binary when they want to ask something.
    if std::env::var_os("KEEL_ASKPASS").is_some() {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        std::process::exit(keel_git::askpass_program(&args));
    }

    let german = sys_locale::get_locale().is_some_and(|locale| locale.starts_with("de"));
    rust_i18n::set_locale(if german { "de" } else { "en" });

    gpui_kit::application()
        // All of Lucide: the default set has no git icons.
        .with_assets(gpui_kit::assets::AllAssets)
        .run(|cx| {
            gpui_kit::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let size = gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(760.));
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size, cx)),
                ..TitleBar::window_options()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                let config = config::Config::default_path();
                cx.new(|cx| view::Keel::new(config, view::Setup::load, window, cx))
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
