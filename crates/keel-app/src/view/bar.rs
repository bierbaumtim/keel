//! The one bar of actions, for Keel's pages and for plugins alike.
//!
//! It never wraps. Without room for all, buttons with an icon leave out their
//! text first, from the end. Then a search field becomes a button; a click on it
//! makes the field as wide as the bar and puts the actions into the menu. What
//! still does not fit moves, from the end, into that menu.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _, DropdownButton};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, Size, h_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::style::{OffIf as _, clickable};

/// What a click does.
pub type Click = Rc<dyn Fn(&mut Window, &mut App)>;

/// A click that calls the view `cx` belongs to.
pub fn click<T: 'static>(
    cx: &mut Context<T>,
    what: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
) -> Click {
    let view = cx.entity();
    Rc::new(move |window, app| {
        view.update(app, |this, cx| what(this, window, cx));
    })
}

/// What picking an option does with it.
pub type Pick = Rc<dyn Fn(String, &mut Window, &mut App)>;
/// What a tick does with its new state.
pub type Change = Rc<dyn Fn(bool, &mut Window, &mut App)>;
type Draw = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// The width of a search field, and of its button.
const SEARCH: f32 = 180.;
const SEARCH_BUTTON: f32 = 32.;
/// The width of a selection in the bar.
const CHOICE: f32 = 160.;
/// What the button of the menu needs.
const MORE: f32 = 40.;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Look {
    #[default]
    Plain,
    Primary,
    Ghost,
    Danger,
}

/// A button: an icon, a text or both. With only an icon it needs `tip`.
#[derive(Clone)]
pub struct Btn {
    id: SharedString,
    icon: Option<Icon>,
    text: Option<String>,
    tip: Option<String>,
    look: Look,
    disabled: bool,
    selected: bool,
    bare: bool,
    click: Click,
}

impl Btn {
    pub fn new(id: impl Into<SharedString>, click: Click) -> Self {
        Self {
            id: id.into(),
            icon: None,
            text: None,
            tip: None,
            look: Look::Plain,
            disabled: false,
            selected: false,
            bare: false,
            click,
        }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }

    /// The tooltip, the name for screen readers and the line in the menu.
    pub fn tip(mut self, tip: impl Into<String>) -> Self {
        self.tip = Some(tip.into());
        self
    }

    /// Leaves the text to the tooltip and the menu, as a bar does by itself
    /// where it has no room.
    pub fn icon_only(mut self) -> Self {
        self.bare = true;
        self
    }

    pub fn look(mut self, look: Look) -> Self {
        self.look = look;
        self
    }

    pub fn primary(self) -> Self {
        self.look(Look::Primary)
    }

    pub fn ghost(self) -> Self {
        self.look(Look::Ghost)
    }

    /// For what removes or destroys.
    pub fn danger(self) -> Self {
        self.look(Look::Danger)
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    fn title(&self) -> String {
        self.text.clone().or(self.tip.clone()).unwrap_or_default()
    }

    pub fn build(&self, id: SharedString, size: Size) -> Button {
        let mut button = clickable(id).with_size(size);
        if let Some(icon) = &self.icon {
            button = button.icon(icon.clone());
        }
        if let Some(text) = self.text.as_ref().filter(|_| !self.bare) {
            button = button.label(text.clone());
        }
        let name = self.tip.clone().or(self.text.clone());
        if let Some(name) = name {
            button = button.tooltip(name.clone()).accessibility_label(name);
        }
        let button = button.off_if(self.disabled).selected(self.selected);
        let button = match self.look {
            Look::Plain => button,
            Look::Primary => button.primary(),
            Look::Ghost => button.ghost(),
            Look::Danger => button.danger(),
        };
        let click = self.click.clone();
        button.on_click(move |_, window, cx| click(window, cx))
    }
}

/// A box to tick, with its text.
#[derive(Clone)]
pub struct Tick {
    id: SharedString,
    text: String,
    checked: bool,
    disabled: bool,
    change: Change,
}

impl Tick {
    pub fn new(
        id: impl Into<SharedString>,
        text: impl Into<String>,
        checked: bool,
        change: Change,
    ) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            checked,
            disabled: false,
            change,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    fn build(&self, id: SharedString) -> Checkbox {
        let change = self.change.clone();
        Checkbox::new(id)
            .cursor_pointer()
            .label(self.text.clone())
            .checked(self.checked)
            .disabled(self.disabled)
            .on_click(move |checked: &bool, window, cx| change(*checked, window, cx))
    }
}

/// The search field: the bar shows it in a fixed width, or as a button.
#[derive(Clone)]
pub struct SearchField {
    pub state: Entity<InputState>,
    pub icon: Icon,
    pub label: String,
}

impl SearchField {
    fn input(&self) -> Input {
        Input::new(&self.state)
            .prefix(self.icon.clone())
            .aria_label(self.label.clone())
    }
}

/// A line of the menu for something that is not a button.
#[derive(Clone)]
pub struct MenuLine {
    pub title: String,
    pub disabled: bool,
    pub click: Click,
}

/// A selection from a list. In the bar it is drawn by the caller; in the menu
/// it is a submenu with the options.
#[derive(Clone)]
pub struct Choice {
    pub title: String,
    pub options: Vec<String>,
    pub selected: Option<String>,
    pub pick: Pick,
}

/// What the menu shows for an item that moved there.
enum Moved {
    Line(MenuLine, bool),
    Choice(Choice),
}

#[derive(Clone)]
enum Item {
    Choice {
        choice: Choice,
        draw: Draw,
    },
    Button(Btn),
    Tick(Tick),
    Search(SearchField),
    Custom {
        draw: Draw,
        /// Draws it without its text.
        short: Option<Draw>,
        menu: Vec<MenuLine>,
    },
    Spacer,
}

impl Item {
    /// It without its text, if it has one that can go.
    fn short(&self) -> Option<Item> {
        match self {
            Item::Button(button)
                if button.icon.is_some() && button.text.is_some() && !button.bare =>
            {
                Some(Item::Button(button.clone().icon_only()))
            }
            Item::Custom {
                short: Some(short),
                menu,
                ..
            } => Some(Item::Custom {
                draw: short.clone(),
                short: None,
                menu: menu.clone(),
            }),
            _ => None,
        }
    }

    /// The lines it has in the menu, if it can move there.
    fn entries(&self) -> Vec<MenuLine> {
        match self {
            Item::Button(button) => vec![MenuLine {
                title: button.title(),
                disabled: button.disabled,
                click: button.click.clone(),
            }],
            Item::Tick(tick) => {
                let (change, on) = (tick.change.clone(), tick.checked);
                vec![MenuLine {
                    title: tick.text.clone(),
                    disabled: tick.disabled,
                    click: Rc::new(move |window, cx| change(!on, window, cx)),
                }]
            }
            Item::Custom { menu, .. } => menu.clone(),
            Item::Search(_) | Item::Spacer | Item::Choice { .. } => Vec::new(),
        }
    }

    fn moved(&self) -> Vec<Moved> {
        match self {
            Item::Choice { choice, .. } => vec![Moved::Choice(choice.clone())],
            _ => {
                let checked = self.checked();
                self.entries()
                    .into_iter()
                    .map(|entry| Moved::Line(entry, checked))
                    .collect()
            }
        }
    }

    fn checked(&self) -> bool {
        match self {
            Item::Tick(tick) => tick.checked,
            Item::Button(button) => button.selected,
            _ => false,
        }
    }

    /// `probe`: the copy that is only measured, which needs ids of its own.
    fn element(&self, probe: bool, size: Size, window: &mut Window, cx: &mut App) -> AnyElement {
        let own = |id: &SharedString| {
            if probe {
                SharedString::from(format!("{id} probe"))
            } else {
                id.clone()
            }
        };
        match self {
            Item::Button(button) => button.build(own(&button.id), size).into_any_element(),
            Item::Tick(tick) => tick.build(own(&tick.id)).into_any_element(),
            Item::Custom { draw, .. } => draw(window, cx),
            // Measured at its width: the state of the list is drawn once.
            Item::Choice { .. } if probe => div().w(px(CHOICE)).into_any_element(),
            Item::Choice { draw, .. } => div()
                .w(px(CHOICE))
                .flex_shrink_0()
                .child(draw(window, cx))
                .into_any_element(),
            Item::Spacer => div().flex_1().into_any_element(),
            Item::Search(field) => div()
                .w(px(SEARCH))
                .flex_shrink_0()
                .child(field.input())
                .into_any_element(),
        }
    }
}

#[derive(IntoElement)]
pub struct ActionBar {
    id: SharedString,
    size: Size,
    items: Vec<Item>,
}

impl ActionBar {
    pub fn new(id: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            size: Size::Medium,
            items: Vec::new(),
        }
    }

    pub fn size(mut self, size: Size) -> Self {
        self.size = size;
        self
    }

    pub fn button(mut self, button: Btn) -> Self {
        self.items.push(Item::Button(button));
        self
    }

    pub fn tick(mut self, tick: Tick) -> Self {
        self.items.push(Item::Tick(tick));
        self
    }

    /// The field that becomes a button first; the bar has one at most.
    pub fn search(mut self, field: SearchField) -> Self {
        if !self
            .items
            .iter()
            .any(|item| matches!(item, Item::Search(_)))
        {
            self.items.push(Item::Search(field));
        }
        self
    }

    /// Anything else. It is dropped, not moved to the menu, when there is no
    /// room for it, unless `menu` says what the menu is to show instead.
    pub fn custom(
        self,
        menu: Option<MenuLine>,
        draw: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.custom_menu(menu.into_iter().collect(), draw)
    }

    /// Like `custom`, with any number of lines for the menu.
    pub fn custom_menu(
        mut self,
        menu: Vec<MenuLine>,
        draw: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        let draw: Draw = Rc::new(draw);
        self.items.push(Item::Custom {
            draw,
            short: None,
            menu,
        });
        self
    }

    /// Like `custom`, for what has an icon and a text: `draw` is told whether
    /// there is room for the text.
    pub fn custom_short(
        mut self,
        menu: MenuLine,
        draw: impl Fn(bool, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        let draw = Rc::new(draw);
        let short = draw.clone();
        self.items.push(Item::Custom {
            draw: Rc::new(move |window, cx| draw(true, window, cx)),
            short: Some(Rc::new(move |window, cx| short(false, window, cx))),
            menu: vec![menu],
        });
        self
    }

    /// A selection: `draw` shows it in the bar, in a width of its own choosing
    /// that fills the room it is given. In the menu it is a submenu.
    pub fn choice(
        mut self,
        choice: Choice,
        draw: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        let draw: Draw = Rc::new(draw);
        self.items.push(Item::Choice { choice, draw });
        self
    }

    /// A thin line between two groups of buttons.
    pub fn divider(self) -> Self {
        self.custom(None, |_, cx| {
            div()
                .w(px(1.))
                .h(px(18.))
                .bg(cx.theme().border)
                .into_any_element()
        })
    }

    /// Takes the room that is left: what follows is at the end of the bar.
    pub fn spacer(mut self) -> Self {
        self.items.push(Item::Spacer);
        self
    }
}

#[derive(Default)]
struct Fit {
    room: Pixels,
    /// How wide each item is by itself, without the search field.
    widths: Vec<Pixels>,
    /// How wide each item with a short form is in full, and in short, one after
    /// the other.
    forms: Vec<Pixels>,
    /// The search field was asked for and takes the room.
    expanded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    None,
    SearchField,
    Button,
    Wide,
}

#[derive(Debug, PartialEq)]
pub struct Plan {
    /// How many of the items, not counting the search field, are shown.
    pub shown: usize,
    pub search: Mode,
}

/// What fits in `room`, in order: everything; else the search as a button and
/// the items that fit; and the field alone if it was asked for.
pub fn plan(room: f32, gap: f32, widths: &[f32], search: bool, expanded: bool) -> Plan {
    let count = widths.len();
    let gaps = |n: usize| gap * n as f32;
    let all = widths.iter().sum::<f32>() + gaps(count) + if search { SEARCH + gap } else { 0. };
    if all <= room {
        let search = if search {
            Mode::SearchField
        } else {
            Mode::None
        };
        return Plan {
            shown: count,
            search,
        };
    }
    if search && expanded {
        return Plan {
            shown: 0,
            search: Mode::Wide,
        };
    }
    let left = room - if search { SEARCH_BUTTON + gap } else { 0. };
    let fits = |n: usize| {
        let more = if n < count { MORE + gap } else { 0. };
        widths.iter().take(n).sum::<f32>() + gaps(n) + more <= left
    };
    let shown = (0..=count).rev().find(|&n| fits(n)).unwrap_or(0);
    Plan {
        shown,
        search: if search { Mode::Button } else { Mode::None },
    }
}

/// How many of the items with a short form keep their text, so that everything
/// fits in `room`; `widths` gets the widths that go with it. `forms`: where
/// each is in `widths`, and how wide it is with its text and without.
fn keep_text(
    room: f32,
    gap: f32,
    widths: &mut [f32],
    forms: &[(usize, f32, f32)],
    search: bool,
) -> usize {
    let mut kept = forms.len();
    loop {
        for (n, (at, text, icon)) in forms.iter().enumerate() {
            if let Some(width) = widths.get_mut(*at) {
                *width = if n < kept { *text } else { *icon };
            }
        }
        let plan = plan(room, gap, widths, search, false);
        if kept == 0 || (plan.shown == widths.len() && plan.search != Mode::Button) {
            return kept;
        }
        kept -= 1;
    }
}

impl RenderOnce for ActionBar {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let fit = window.use_keyed_state(self.id.clone(), cx, |_, _| Fit::default());
        let (room, widths, forms, expanded) = {
            let fit = fit.read(cx);
            (
                fit.room,
                fit.widths.clone(),
                fit.forms.clone(),
                fit.expanded,
            )
        };
        let (gap, text) = match self.size {
            Size::XSmall | Size::Small => (px(4.), true),
            _ => (px(8.), false),
        };
        let mut widths: Vec<f32> = widths.iter().map(|w| f32::from(*w)).collect();
        // Where each is among the items but the search, and its two forms.
        let shrinking: Vec<(usize, Item, Item)> = self
            .items
            .iter()
            .filter(|item| !matches!(item, Item::Search(_)))
            .enumerate()
            .filter_map(|(at, item)| Some((at, item.clone(), item.short()?)))
            .collect();
        let searches = self
            .items
            .iter()
            .any(|item| matches!(item, Item::Search(_)));
        let count = self.items.len() - usize::from(searches);
        let measured = widths.len() == count && forms.len() == 2 * shrinking.len() && room > px(0.);
        if measured {
            let forms: Vec<(usize, f32, f32)> = shrinking
                .iter()
                .zip(forms.as_chunks::<2>().0)
                .map(|((at, ..), form)| (*at, form[0].into(), form[1].into()))
                .collect();
            let (room, gap) = (f32::from(room), f32::from(gap));
            let kept = keep_text(room, gap, &mut widths, &forms, searches);
            let shorts = self.items.iter_mut().filter_map(|item| {
                let short = item.short()?;
                Some((item, short))
            });
            for (item, short) in shorts.skip(kept) {
                *item = short;
            }
        }
        let field = self.items.iter().find_map(|item| match item {
            Item::Search(field) => Some(field.clone()),
            _ => None,
        });
        let others: Vec<&Item> = self
            .items
            .iter()
            .filter(|item| !matches!(item, Item::Search(_)))
            .collect();
        let plan = if measured {
            plan(
                f32::from(room),
                f32::from(gap),
                &widths,
                field.is_some(),
                expanded,
            )
        } else {
            Plan {
                shown: others.len(),
                search: if field.is_some() {
                    Mode::SearchField
                } else {
                    Mode::None
                },
            }
        };

        let (id, size) = (self.id.clone(), self.size);
        let name = |what: &str, at: usize| SharedString::from(format!("{id} {what} {at}"));

        // What is shown is measured where it stands; only what is hidden is drawn
        // a second time, out of sight, so that it is known when it fits again.
        let total = others.len();
        let spacers: Vec<bool> = others
            .iter()
            .map(|item| matches!(item, Item::Spacer))
            .collect();
        let store = {
            let fit = fit.clone();
            move |at: usize, widths: Vec<Pixels>, cx: &mut App| {
                fit.update(cx, |fit, cx| {
                    let mut all = fit.widths.clone();
                    all.resize(total, px(0.));
                    for (n, width) in widths.into_iter().enumerate() {
                        if let Some(slot) = all.get_mut(at + n) {
                            *slot = width;
                        }
                    }
                    if fit.widths != all {
                        fit.widths = all;
                        cx.notify();
                    }
                });
            }
        };
        let probes: Vec<AnyElement> = others
            .iter()
            .skip(plan.shown)
            .map(|item| {
                div()
                    .flex_shrink_0()
                    .child(item.element(true, size, window, cx))
                    .into_any_element()
            })
            .collect();
        let hidden_at = plan.shown;
        let measure = store.clone();
        let probe = h_flex()
            .absolute()
            .top_0()
            .left_0()
            .h_0()
            .overflow_hidden()
            .invisible()
            .gap(gap)
            .children(probes)
            .on_children_prepainted(move |children, _, cx| {
                let widths = children.iter().map(|b| b.size.width).collect();
                measure(hidden_at, widths, cx);
            });
        // Both forms are always measured, so that neither has to be guessed.
        // Ids of their own keep what they remember, as an open menu, apart from
        // the bar.
        let forms = (!shrinking.is_empty()).then(|| {
            let fit = fit.clone();
            let items = shrinking.iter().flat_map(|(_, full, short)| [full, short]);
            h_flex()
                .absolute()
                .top_0()
                .left_0()
                .h_0()
                .overflow_hidden()
                .invisible()
                .children(items.enumerate().map(|(n, item)| {
                    div()
                        .id(name("form", n))
                        .flex_shrink_0()
                        .child(item.element(true, size, window, cx))
                }))
                .on_children_prepainted(move |children, _, cx| {
                    let forms: Vec<Pixels> = children.iter().map(|b| b.size.width).collect();
                    fit.update(cx, |fit, cx| {
                        if fit.forms != forms {
                            fit.forms = forms;
                            cx.notify();
                        }
                    });
                })
        });
        let sized = fit.clone();
        let room_probe = gpui_kit::canvas(
            move |bounds, _, cx| {
                sized.update(cx, |fit, cx| {
                    if fit.room != bounds.size.width {
                        fit.room = bounds.size.width;
                        cx.notify();
                    }
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();

        let mut row = h_flex()
            .relative()
            .w_full()
            .min_h(match self.size {
                Size::XSmall => px(28.),
                _ => px(32.),
            })
            .gap(gap)
            .items_center()
            .when(text, |row| row.text_sm())
            .child(room_probe)
            .child(probe)
            .children(forms);

        let mut at = 0;
        let mut hidden: Vec<Moved> = Vec::new();
        let mut spaced = false;
        let mut shown: Vec<AnyElement> = Vec::new();
        for item in &self.items {
            if matches!(item, Item::Search(_)) {
                continue;
            }
            if at < plan.shown {
                spaced |= matches!(item, Item::Spacer);
                let element = item.element(false, size, window, cx);
                // A spacer must grow; the rest keep the width they are measured at.
                shown.push(match item {
                    Item::Spacer => element,
                    _ => div().flex_shrink_0().child(element).into_any_element(),
                });
            } else {
                hidden.extend(item.moved());
            }
            at += 1;
        }
        if !shown.is_empty() {
            let measure = store.clone();
            row = row.child(
                h_flex()
                    .gap(gap)
                    .items_center()
                    .when(spaced, |inner| inner.flex_1().min_w_0())
                    .children(shown)
                    .on_children_prepainted(move |children, _, cx| {
                        let widths = children
                            .iter()
                            .zip(&spacers)
                            .map(|(b, spacer)| if *spacer { px(0.) } else { b.size.width })
                            .collect();
                        measure(0, widths, cx);
                    }),
            );
        }
        // The search sits at the trailing edge, whatever it turns into.
        if field.is_some() && !spaced && plan.search != Mode::Wide {
            row = row.child(div().flex_1());
        }
        if !hidden.is_empty() {
            row = row.child(
                DropdownButton::new(name("more", 0))
                    .with_size(size)
                    .button(
                        clickable(name("more button", 0))
                            .ghost()
                            .tooltip("…")
                            .icon(Icon::empty().path("icons/ellipsis.svg")),
                    )
                    .dropdown_menu(move |mut menu, window, cx| {
                        for moved in &hidden {
                            match moved {
                                Moved::Line(entry, checked) => {
                                    let click = entry.click.clone();
                                    let item = PopupMenuItem::new(entry.title.clone())
                                        .checked(*checked)
                                        .disabled(entry.disabled)
                                        .on_click(move |_, window, cx| click(window, cx));
                                    menu = menu.item(item);
                                }
                                Moved::Choice(choice) => {
                                    let choice = choice.clone();
                                    let title = choice.title.clone();
                                    menu = menu.submenu(title, window, cx, move |mut sub, _, _| {
                                        for option in &choice.options {
                                            let (pick, value) =
                                                (choice.pick.clone(), option.clone());
                                            let on = choice.selected.as_ref() == Some(option);
                                            sub = sub.item(
                                                PopupMenuItem::new(option.clone())
                                                    .checked(on)
                                                    .on_click(move |_, window, cx| {
                                                        pick(value.clone(), window, cx)
                                                    }),
                                            );
                                        }
                                        sub
                                    });
                                }
                            }
                        }
                        menu
                    }),
            );
        }
        match (&field, plan.search) {
            (Some(field), Mode::SearchField) => {
                row = row.child(div().w(px(SEARCH)).flex_shrink_0().child(field.input()));
            }
            (Some(field), Mode::Wide) => {
                let close = fit.clone();
                row = row
                    .child(div().flex_1().min_w_0().child(field.input()))
                    .child(
                        clickable(name("close", 0))
                            .with_size(size)
                            .ghost()
                            .icon(Icon::empty().path("icons/x.svg"))
                            .on_click(move |_, _, cx| {
                                close.update(cx, |fit, cx| {
                                    fit.expanded = false;
                                    cx.notify();
                                });
                            }),
                    );
            }
            (Some(field), Mode::Button) => {
                let (open, state) = (fit.clone(), field.state.clone());
                row = row.child(
                    clickable(name("search", 1))
                        .with_size(size)
                        .ghost()
                        .icon(field.icon.clone())
                        .tooltip(field.label.clone())
                        .accessibility_label(field.label.clone())
                        .on_click(move |_, window, cx| {
                            open.update(cx, |fit, cx| {
                                fit.expanded = true;
                                cx.notify();
                            });
                            state.update(cx, |state, cx| state.focus(window, cx));
                        }),
                );
            }
            _ => {}
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use super::{MORE, Mode, Plan, SEARCH, SEARCH_BUTTON, keep_text, plan};

    const GAP: f32 = 4.;

    #[test]
    fn gives_way_in_order_search_then_the_end() {
        let widths = [28.; 4];
        // All of it: 4 * 28, the gaps between five things, and the field.
        let all = 4. * 28. + 4. * GAP + SEARCH + GAP;
        let field = Plan {
            shown: 4,
            search: Mode::SearchField,
        };
        assert_eq!(plan(all, GAP, &widths, true, false), field);
        // A little less: the field becomes a button, the items stay.
        let button = Plan {
            shown: 4,
            search: Mode::Button,
        };
        assert_eq!(plan(all - 1., GAP, &widths, true, false), button);
        // Narrower: what does not fit goes to the menu, which needs room too.
        let tight = 2. * 28. + 2. * GAP + SEARCH_BUTTON + GAP + MORE + GAP;
        let two = Plan {
            shown: 2,
            search: Mode::Button,
        };
        assert_eq!(plan(tight, GAP, &widths, true, false), two);
        assert_eq!(plan(10., GAP, &widths, true, false).shown, 0);
        // Asked for: the field alone, everything else in the menu.
        let wide = Plan {
            shown: 0,
            search: Mode::Wide,
        };
        assert_eq!(plan(all - 1., GAP, &widths, true, true), wide);
        // No field: only the items give way, and nothing is wide.
        let none = Plan {
            shown: 1,
            search: Mode::None,
        };
        assert_eq!(plan(100., GAP, &widths, false, true), none);
    }

    #[test]
    fn text_gives_way_before_a_button_does() {
        // A picker, and two buttons that may shrink.
        let forms = [(1, 120., 24.), (2, 90., 24.)];
        let keeps = |room: f32| {
            let mut widths = [150., 0., 0.];
            let kept = keep_text(room, GAP, &mut widths, &forms, false);
            (kept, widths, plan(room, GAP, &widths, false, false).shown)
        };
        let gaps = 3. * GAP;
        assert_eq!(keeps(360. + gaps), (2, [150., 120., 90.], 3));
        assert_eq!(keeps(359. + gaps), (1, [150., 120., 24.], 3));
        assert_eq!(keeps(293. + gaps), (0, [150., 24., 24.], 3));
        // Only when the icons do not fit either is there something in the menu.
        assert_eq!(keeps(197. + gaps), (0, [150., 24., 24.], 1));
    }
}
