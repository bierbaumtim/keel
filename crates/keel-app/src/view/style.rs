//! The floating containers and the colours that say what state something is in.

use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::*;
use keel_git::Kind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// New, or ahead.
    Good,
    /// Gone, behind, or in the way.
    Bad,
    /// Changed.
    Warn,
    /// Moved.
    Info,
}

pub fn tone(tone: Tone, cx: &App) -> Hsla {
    let theme = cx.theme();
    match tone {
        Tone::Good => theme.success,
        Tone::Bad => theme.danger,
        Tone::Warn => theme.warning,
        Tone::Info => theme.info,
    }
}

pub fn kind_color(kind: Option<Kind>, cx: &App) -> Hsla {
    let shade = match kind {
        Some(Kind::Added | Kind::Untracked) => Tone::Good,
        Some(Kind::Deleted | Kind::Conflicted) => Tone::Bad,
        Some(Kind::Renamed | Kind::Copied) => Tone::Info,
        Some(Kind::Modified | Kind::TypeChanged) => Tone::Warn,
        None => return cx.theme().foreground,
    };
    tone(shade, cx)
}

/// A container that floats on the window's background.
pub fn panel(cx: &App) -> Div {
    v_flex()
        .p_2()
        .rounded_xl()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
}
