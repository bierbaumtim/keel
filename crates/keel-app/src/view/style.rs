//! The floating containers and the colours that say what state something is in.

pub use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::Icon;
use gpui_kit::component::theme::Theme;
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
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

/// What the containers float on: black, or a light gray.
pub fn canvas(cx: &App) -> Hsla {
    if cx.theme().mode.is_dark() {
        black()
    } else {
        gray(0.94)
    }
}

fn gray(lightness: f32) -> Hsla {
    hsla(0., 0., lightness, 1.)
}

/// Lays the colours of the containers over the theme just loaded: dark gray
/// on black, or white on light gray. Inputs, editor and diff follow.
pub fn recolor(cx: &mut App) {
    Theme::update(cx, |theme| {
        let dark = theme.mode.is_dark();
        let surface = if dark { gray(0.11) } else { gray(1.) };
        theme.background = surface;
        theme.sidebar = surface;
        theme.popover = surface;
        std::sync::Arc::make_mut(&mut theme.highlight_theme)
            .style
            .editor_background = Some(surface);
        // The bar of a segmented tab bar stands out from canvas and panel.
        theme.tab_bar_segmented = gray(if dark { 0.18 } else { 0.89 });
        if dark {
            // Lines and selections would drown in the lighter surface.
            theme.border = gray(0.21);
            theme.sidebar_border = gray(0.21);
            theme.accent = gray(0.21);
            theme.sidebar_accent = gray(0.21);
        }
    });
}

pub fn icon(name: Lucide) -> Icon {
    Icon::new(name)
}

/// What a segmented tab shows. Under the pointer it takes the shape the
/// selected tab has, so it has to reach to the tab's edges.
pub fn tab_label(
    id: (&'static str, usize),
    label: String,
    selected: bool,
    after: Option<AnyElement>,
    cx: &App,
) -> Stateful<Div> {
    let lit = gray(if cx.theme().mode.is_dark() {
        0.22
    } else {
        0.86
    });
    // The tab's own padding, and the radius of its selection.
    let edge = rems(0.75);
    let radius = (cx.theme().radius_lg - px(2.)).max(px(0.));
    div()
        .id(id)
        .h_full()
        .flex()
        .items_center()
        .gap_1()
        .mx(rems(-0.75))
        .pl(edge)
        .pr(if after.is_some() { rems(0.25) } else { edge })
        .rounded(radius)
        .when(!selected, |tab| tab.hover(move |tab| tab.bg(lit)))
        .child(label)
        .children(after)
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

/// A dialog in the middle of a dimmed window.
pub fn overlay(panel: impl IntoElement, cx: &App) -> Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .bg(cx.theme().background.opacity(0.8))
        .child(panel)
}

#[cfg(test)]
mod tests {
    #[test]
    fn has_the_icons_it_names_and_those_of_the_components() {
        use gpui_kit::AssetSource as _;
        let has = |path: &str| gpui_kit::assets::AllAssets.load(path).unwrap().is_some();
        assert!(has(&super::Lucide::GitMerge.path()));
        assert!(has("icons/close.svg"));
    }

    // Not `super::*`: its `test` would shadow the one the macro expands to.
    use super::{canvas, gray, recolor};
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::component::theme::{Theme, ThemeMode};

    #[gpui_kit::test]
    fn containers_stand_out_from_the_canvas(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            for (mode, surface) in [(ThemeMode::Dark, 0.11), (ThemeMode::Light, 1.)] {
                Theme::change(mode, None, cx);
                recolor(cx);
                assert_eq!(cx.theme().background, gray(surface));
                assert_ne!(canvas(cx), cx.theme().background);
            }
        });
    }
}
