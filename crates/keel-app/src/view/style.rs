//! The floating containers and the colours that say what state something is in.

pub use gpui_kit::assets::IconName as Lucide;
use std::collections::BTreeMap;

use gpui_kit::component::Icon;
use gpui_kit::component::Selectable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::empty::{Empty, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle};
use gpui_kit::component::progress::ProgressCircle;
use gpui_kit::component::resizable::{
    ResizablePanelGroup, h_resizable, resizable_panel, v_resizable,
};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::theme::Theme;
use gpui_kit::component::{ActiveTheme as _, Disableable, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use keel_git::Kind;
use rust_i18n::t;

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

/// Disables a button and gives it the cursor to match: the hand only over what
/// can be clicked, as the library keeps the arrow on everything.
pub trait OffIf: Disableable + Styled + Sized {
    fn off_if(self, disabled: bool) -> Self {
        let button = self.disabled(disabled);
        if disabled {
            button.cursor_default()
        } else {
            button.cursor_pointer()
        }
    }
}

impl<T: Disableable + Styled> OffIf for T {}

/// A button with the hand cursor, which the library leaves out.
pub fn clickable(id: impl Into<ElementId>) -> Button {
    Button::new(id).cursor_pointer()
}

/// An icon button that stays lit while its way of viewing is on.
pub fn toggle(id: &'static str, glyph: Lucide, label: String, on: bool) -> Button {
    let button = clickable(id)
        .icon(icon(glyph))
        .accessibility_label(label.clone())
        .tooltip(label)
        .selected(on);
    if on { button.primary() } else { button.ghost() }
}

/// Opens the folder in Finder, or in the system's file manager elsewhere.
pub fn open_folder(id: &'static str, path: std::path::PathBuf) -> Button {
    let label = if cfg!(target_os = "macos") {
        t!("open_in_finder")
    } else {
        t!("open_folder")
    };
    clickable(id)
        .small()
        .icon(icon(Lucide::FolderOpen))
        .label(label.to_string())
        .on_click(move |_, _, cx| cx.open_with_system(&path))
}

/// Lights up the list row under the pointer. The selected one keeps its colour.
pub trait RowHover: InteractiveElement + Sized {
    fn row_hover(self, selected: bool, cx: &App) -> Self {
        if selected {
            return self;
        }
        let shade = cx.theme().accent.opacity(0.5);
        self.hover(move |row| row.bg(shade))
    }
}

impl<T: InteractiveElement> RowHover for T {}

/// A container that floats on the window's background.
pub fn panel(cx: &App) -> Div {
    v_flex()
        .p_2()
        .rounded_xl()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
}

/// The sizes dragged dividers were left at, by the divider's id, so that a page
/// drawn again looks as it was left.
#[derive(Default)]
pub struct Panes(pub BTreeMap<String, f32>);

impl Global for Panes {}

/// Two panes and a divider to drag; `axis` is the direction they are laid out
/// in. The first keeps the size it was given when the window changes. Without
/// a first pane the second has all the room.
pub fn split(
    id: &'static str,
    axis: Axis,
    default: f32,
    first: Option<AnyElement>,
    second: impl IntoElement,
    cx: &App,
) -> ResizablePanelGroup {
    let size = cx
        .try_global::<Panes>()
        .and_then(|panes| panes.0.get(id).copied())
        .unwrap_or(default);
    let shown = first.is_some();
    let across = axis == Axis::Horizontal;
    let pane = || v_flex().size_full().min_w_0().min_h_0();
    let group = if across {
        h_resizable(id)
    } else {
        v_resizable(id)
    };
    group
        .child(
            resizable_panel()
                .size(px(size))
                .size_range(px(160.)..px(900.))
                .fixed()
                .visible(shown)
                .child(
                    pane()
                        .map(|pane| if across { pane.pr_1() } else { pane.pb_1() })
                        .children(first),
                ),
        )
        .child(
            resizable_panel().child(
                pane()
                    .when(shown, |pane| if across { pane.pl_1() } else { pane.pt_1() })
                    .child(second),
            ),
        )
        .on_resize(move |state, _, cx| {
            if let Some(size) = state.read(cx).sizes().first() {
                let size = f32::from(*size);
                cx.default_global::<Panes>().0.insert(id.into(), size);
            }
        })
}

/// A spinner beside what is being waited for.
pub fn loading(text: impl Into<SharedString>) -> Div {
    h_flex()
        .gap_2()
        .child(Spinner::new().small())
        .child(text.into())
}

/// A progress circle in the middle of the space that what is waited for will fill.
pub fn waiting(text: impl Into<SharedString>, cx: &App) -> Div {
    let text = text.into();
    v_flex()
        .size_full()
        .p_3()
        .gap_2()
        .items_center()
        .justify_center()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(
            ProgressCircle::new(text.clone())
                .loading(true)
                .accessibility_label(text.clone()),
        )
        .child(text)
}

/// Says that there is nothing to show, where it would have been.
pub fn nothing(sign: Lucide, text: impl Into<SharedString>) -> Empty {
    let media = EmptyMedia::new()
        .with_variant(EmptyMediaVariant::Icon)
        .child(icon(sign));
    let title = EmptyTitle::new().child(text.into());
    Empty::new()
        .size_full()
        .header(EmptyHeader::new().media(media).title(title))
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
