//! Styles in the JSON form of GPUI's `StyleRefinement`, named like GPUI's own
//! methods. Keel's tests hold them to what GPUI writes.

use serde_json::{Map, Value, json};

/// A length of a style.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Length {
    Px(f32),
    Rems(f32),
    /// A part of the parent: 1.0 is all of it.
    Relative(f32),
    Auto,
}

pub fn px(value: f32) -> Length {
    Length::Px(value)
}

pub fn rems(value: f32) -> Length {
    Length::Rems(value)
}

pub fn relative(part: f32) -> Length {
    Length::Relative(part)
}

impl From<Length> for Value {
    fn from(length: Length) -> Value {
        match length {
            Length::Px(v) => format!("{v}px").into(),
            Length::Rems(v) => format!("{v}rem").into(),
            Length::Relative(v) => format!("{}%", v * 100.).into(),
            Length::Auto => "auto".into(),
        }
    }
}

/// A color as a value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color(u32);

/// `0xrrggbb`.
pub fn rgb(value: u32) -> Color {
    Color(value << 8 | 0xff)
}

/// `0xrrggbbaa`.
pub fn rgba(value: u32) -> Color {
    Color(value)
}

impl From<Color> for Value {
    fn from(color: Color) -> Value {
        format!("#{:08x}", color.0).into()
    }
}

/// Sets `value` at `path`, such as `padding.top`.
fn set(map: &mut Map<String, Value>, path: &str, value: Value) {
    let Some((head, rest)) = path.split_once('.') else {
        map.insert(path.into(), value);
        return;
    };
    let inner = map.entry(head).or_insert_with(|| Value::Object(Map::new()));
    if let Value::Object(inner) = inner {
        set(inner, rest, value);
    }
}

macro_rules! lengths {
    ($($name:ident => [$($path:literal)*])*) => {$(
        fn $name(mut self, length: Length) -> Self {
            $(set(self.style_map(), $path, length.into());)*
            self
        }
    )*};
}

macro_rules! fixed {
    ($($name:ident => [$($path:literal: $value:tt)*])*) => {$(
        fn $name(mut self) -> Self {
            $(set(self.style_map(), $path, json!($value));)*
            self
        }
    )*};
}

pub trait Styled<M>: Sized {
    fn style_map(&mut self) -> &mut Map<String, Value>;
    fn hover_map(&mut self) -> &mut Map<String, Value>;
    fn active_map(&mut self) -> &mut Map<String, Value>;

    /// Any field of a style by its path, for what has no method here.
    fn style(mut self, path: &str, value: impl Into<Value>) -> Self {
        set(self.style_map(), path, value.into());
        self
    }

    /// The style while the pointer is over the element.
    fn hover(mut self, style: impl FnOnce(StyleOf) -> StyleOf) -> Self {
        let map = style(StyleOf::default()).0;
        self.hover_map().extend(map);
        self
    }

    /// The style while the element is pressed.
    fn active(mut self, style: impl FnOnce(StyleOf) -> StyleOf) -> Self {
        let map = style(StyleOf::default()).0;
        self.active_map().extend(map);
        self
    }

    lengths! {
        w => ["size.width"]
        h => ["size.height"]
        size => ["size.width" "size.height"]
        min_w => ["min_size.width"]
        min_h => ["min_size.height"]
        max_w => ["max_size.width"]
        max_h => ["max_size.height"]
        p => ["padding.top" "padding.right" "padding.bottom" "padding.left"]
        px => ["padding.left" "padding.right"]
        py => ["padding.top" "padding.bottom"]
        pt => ["padding.top"]
        pr => ["padding.right"]
        pb => ["padding.bottom"]
        pl => ["padding.left"]
        m => ["margin.top" "margin.right" "margin.bottom" "margin.left"]
        mx => ["margin.left" "margin.right"]
        my => ["margin.top" "margin.bottom"]
        mt => ["margin.top"]
        mr => ["margin.right"]
        mb => ["margin.bottom"]
        ml => ["margin.left"]
        gap => ["gap.width" "gap.height"]
        gap_x => ["gap.width"]
        gap_y => ["gap.height"]
        rounded => ["corner_radii.top_left" "corner_radii.top_right"
                    "corner_radii.bottom_right" "corner_radii.bottom_left"]
        border => ["border_widths.top" "border_widths.right"
                   "border_widths.bottom" "border_widths.left"]
        text_size => ["text.font_size"]
    }

    fixed! {
        flex => ["display": "Flex"]
        flex_col => ["flex_direction": "Column"]
        flex_row => ["flex_direction": "Row"]
        flex_wrap => ["flex_wrap": "Wrap"]
        flex_1 => ["flex_grow": 1.0 "flex_shrink": 1.0 "flex_basis": "0%"]
        flex_none => ["flex_grow": 0.0 "flex_shrink": 0.0]
        items_start => ["align_items": "FlexStart"]
        items_center => ["align_items": "Center"]
        items_end => ["align_items": "FlexEnd"]
        justify_start => ["justify_content": "Start"]
        justify_center => ["justify_content": "Center"]
        justify_between => ["justify_content": "SpaceBetween"]
        justify_end => ["justify_content": "End"]
        overflow_hidden => ["overflow.x": "Hidden" "overflow.y": "Hidden"]
        size_full => ["size.width": "100%" "size.height": "100%"]
        w_full => ["size.width": "100%"]
        h_full => ["size.height": "100%"]
        min_w_0 => ["min_size.width": "0px"]
        min_h_0 => ["min_size.height": "0px"]
        font_bold => ["text.font_weight": 700.0]
        cursor_pointer => ["mouse_cursor": "PointingHand"]
        truncate => ["overflow.x": "Hidden" "overflow.y": "Hidden"
                     "text.white_space": "Nowrap" "text.text_overflow": {"Truncate": "…"}]
    }

    fn bg(mut self, color: Color) -> Self {
        let solid = Value::from(color);
        let none = json!({"color": "#00000000", "percentage": 0.0});
        set(
            self.style_map(),
            "background",
            json!({"Color": {
                "tag": "Solid",
                "color_space": "Srgb",
                "solid": solid,
                "gradient_angle_or_pattern_height": 0.0,
                "colors": [none, none],
                "pad": 0,
            }}),
        );
        self
    }

    fn text_color(mut self, color: Color) -> Self {
        set(self.style_map(), "text.color", color.into());
        self
    }

    fn border_color(mut self, color: Color) -> Self {
        set(self.style_map(), "border_color", color.into());
        self
    }

    fn opacity(mut self, opacity: f32) -> Self {
        set(self.style_map(), "opacity", opacity.into());
        self
    }
}

/// A style on its own, for [`Styled::hover`] and [`Styled::active`].
#[derive(Debug, Default, Clone)]
pub struct StyleOf(pub Map<String, Value>);

impl Styled<()> for StyleOf {
    fn style_map(&mut self) -> &mut Map<String, Value> {
        &mut self.0
    }

    fn hover_map(&mut self) -> &mut Map<String, Value> {
        &mut self.0
    }

    fn active_map(&mut self) -> &mut Map<String, Value> {
        &mut self.0
    }
}
