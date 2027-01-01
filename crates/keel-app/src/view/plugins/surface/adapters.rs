//! The components written by hand: they keep state, or take what JSON names
//! only as data.

mod bar;
mod inputs;
mod lists;

use self::bar::bar_button;
#[cfg(test)]
pub(super) use self::lists::Entries;
use std::any::Any;
use std::collections::HashMap;

use gpui_kit::base::input::InputBaseState;
use gpui_kit::component::button::{Button, ButtonVariants as _, DropdownButton};
use gpui_kit::component::calendar::{Calendar, CalendarEvent, CalendarState, Date};
use gpui_kit::component::carousel::{
    Carousel, CarouselContent, CarouselItem, CarouselNext, CarouselPrevious, CarouselState,
};
use gpui_kit::component::color_picker::{
    ColorPicker, ColorPickerEvent, ColorPickerState, ColorSelect,
};
use gpui_kit::component::combobox::{Combobox, ComboboxEvent, ComboboxState};
use gpui_kit::component::date_picker::{DatePicker, DatePickerEvent, DatePickerState, DateTime};
use gpui_kit::component::description_list::DescriptionList;
use gpui_kit::component::diff::{Diff, DiffFile, DiffState};
use gpui_kit::component::input::{
    Editor, EditorState, InputEvent, InputModeKind, InputState, NumberInput, OtpEvent, OtpInput,
    OtpState, Textarea, TextareaState,
};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::list::{List, ListDelegate, ListEvent, ListItem, ListState};
use gpui_kit::component::message_scroller::{MessageScroller, MessageScrollerState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::questionnaire::{
    Questionnaire, QuestionnaireActions, QuestionnaireChoice, QuestionnaireChoiceDefinition,
    QuestionnaireChoices, QuestionnaireError, QuestionnaireEvent, QuestionnaireInput,
    QuestionnaireInputDefinition, QuestionnaireItem, QuestionnaireItemDefinition,
    QuestionnaireProgress, QuestionnaireState,
};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState, SliderValue};
use gpui_kit::component::theme::Colorize as _;
use gpui_kit::component::time_field::{TimeField, TimeFieldEvent, TimeFieldState};
use gpui_kit::component::tree::{Tree, TreeItem, TreeState};
use gpui_kit::component::{ActiveTheme as _, IndexPath, v_flex};
use gpui_kit::*;
use keel_plugin_protocol::{MAX_ITEMS, Node};
use serde_json::{Value, json};

use super::{Choices, MAX_COUNT, Surface, emit, menu_of, strings, style};
use crate::view::bar::{ActionBar, Btn, Change, Click, SearchField, Tick};
use std::rc::Rc;

/// The items of a tree by their keys: whether the plugin had each one open,
/// and the one shown.
pub(super) type Branches = HashMap<SharedString, (bool, TreeItem)>;

/// What an element keeps between frames.
pub(super) struct Held {
    /// What it was built from; another value builds it anew.
    key: Value,
    /// The items the plugin sent last.
    given: Option<Value>,
    /// It has got the value it starts with.
    started: bool,
    pub(super) state: Box<dyn Any>,
}

/// The state of a control, and what follows it: its events or its redraws.
pub(super) struct Control<T> {
    pub(super) state: Entity<T>,
    _follows: Subscription,
}

pub(super) struct TreeView {
    pub(super) state: Entity<TreeState>,
    pub(super) branches: Branches,
    _redraw: Subscription,
}

struct Scroller {
    state: Entity<MessageScrollerState>,
    /// The messages it was last told of.
    count: usize,
    _redraw: Subscription,
}

fn styled<E: Styled + IntoElement>(node: &Node, mut element: E) -> AnyElement {
    element.style().refine(&style(&node.style));
    element.into_any_element()
}

/// The objects of a property that is a list.
fn objects<'a>(node: &'a Node, name: &str) -> impl Iterator<Item = &'a Value> {
    let list = node.props.get(name).and_then(Value::as_array);
    list.into_iter().flatten().take(MAX_ITEMS)
}

fn word(value: &Value, name: &str) -> SharedString {
    value
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
        .into()
}

fn number(node: &Node, name: &str, or: f32) -> f32 {
    node.number(name).map_or(or, |value| value as f32)
}

impl Surface {
    /// The state of an element, made when it is new or `key` differs.
    #[allow(
        clippy::expect_used,
        reason = "the entry is put there right above, with this type"
    )]
    pub(super) fn held<T: 'static>(
        &mut self,
        node: &Node,
        key: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
        make: impl FnOnce(&mut Window, &mut Context<Self>) -> T,
    ) -> &mut T {
        let fits = self
            .held
            .get(&node.id)
            .is_some_and(|held| held.key == key && held.state.is::<T>());
        if !fits {
            let held = Held {
                key,
                given: None,
                started: false,
                state: Box::new(make(window, cx)),
            };
            self.held.insert(node.id.clone(), held);
        }
        let held = self.held.get_mut(&node.id).expect("just put there");
        held.state.downcast_mut().expect("just checked")
    }

    /// Takes what an element holds into the one built in its place, e.g. for
    /// another placeholder, unless the plugin has set something since.
    pub(super) fn carry_over<T: 'static>(
        &mut self,
        node: &Node,
        key: &Value,
        read: impl FnOnce(&T) -> Value,
    ) {
        let replaced = self.held.get(&node.id).filter(|held| held.key != *key);
        if let Some(old) = replaced.and_then(|held| held.state.downcast_ref::<T>())
            && !self.pending.contains_key(&node.id)
        {
            let value = read(old);
            self.pending.insert(node.id.clone(), value);
        }
    }

    /// What to put into the element: the value it starts with, or one the plugin
    /// has set since.
    pub(super) fn value_for(&mut self, node: &Node, name: &str) -> Option<Value> {
        let set = self.pending.remove(&node.id);
        let held = self.held.get_mut(&node.id)?;
        let new = !std::mem::replace(&mut held.started, true);
        set.or_else(|| new.then(|| node.props.get(name).cloned()).flatten())
    }

    /// The items the plugin sends now, if they are not the ones it sent before.
    fn changed(&mut self, node: &Node, name: &str) -> Option<Value> {
        let value = node.props.get(name)?;
        let held = self.held.get_mut(&node.id)?;
        if held.given.as_ref() == Some(value) {
            return None;
        }
        held.given = Some(value.clone());
        Some(value.clone())
    }

    /// What an element keeps, if it is of this type.
    pub(super) fn kept<T: 'static>(&mut self, id: &str) -> Option<&mut T> {
        self.held.get_mut(id)?.state.downcast_mut()
    }

    /// The control an element keeps. `read` turns an event of it into the value
    /// the plugin is told of.
    pub(super) fn control<T: EventEmitter<E> + 'static, E: 'static>(
        &mut self,
        node: &Node,
        key: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
        make: impl FnOnce(&mut Window, &mut Context<T>) -> T,
        read: impl Fn(&T, &E) -> Option<Value> + 'static,
    ) -> Entity<T> {
        let id = node.id.clone();
        let control: &mut Control<T> = self.held(node, key, window, cx, |window, cx| {
            let state = cx.new(|cx| make(window, cx));
            let changes = cx.subscribe(&state, move |_, state, event: &E, cx| {
                if let Some(value) = read(state.read(cx), event) {
                    emit(cx, &id, "on_change", value);
                }
            });
            Control {
                state,
                _follows: changes,
            }
        });
        control.state.clone()
    }

    #[cfg(test)]
    pub(super) fn field_of<M: InputModeKind>(
        &mut self,
        id: &str,
    ) -> Option<&mut Control<InputBaseState<M>>> {
        self.kept(id)
    }

    /// `None` if the kind is not one of these.
    pub(super) fn adapter(
        &mut self,
        node: &Node,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let id = SharedString::from(node.id.clone());
        let element = match node.kind.as_str() {
            "icon_button" => {
                let button = bar_button(node, &cx.weak_entity());
                let element = button.build(id.clone(), gpui_kit::component::Size::Medium);
                styled(node, element)
            }
            "spacer" => styled(node, div().flex_1()),
            "message_scroller" => {
                let count = node.children.len();
                let scroller: &mut Scroller = self.held(node, Value::Null, window, cx, |_, cx| {
                    let state = cx.new(|cx| MessageScrollerState::new(count, cx));
                    let redraw = cx.observe(&state, |_, _, cx| cx.notify());
                    Scroller {
                        state,
                        count,
                        _redraw: redraw,
                    }
                });
                let before = std::mem::replace(&mut scroller.count, count);
                let state = scroller.state.clone();
                if count > before {
                    // Added at the end: what is being read stays where it is.
                    state.update(cx, |state, cx| {
                        state.splice(before..before, count - before, cx)
                    });
                } else if count < before {
                    state.update(cx, |state, cx| state.reset(count, cx));
                }
                let (surface, messages) = (cx.weak_entity(), node.children.clone());
                let scroller = MessageScroller::new(id, state, move |at, window, cx| {
                    surface
                        .update(cx, |this, cx| match messages.get(at) {
                            Some(message) => this.element(message, window, cx),
                            None => Empty.into_any_element(),
                        })
                        .unwrap_or_else(|_| Empty.into_any_element())
                });
                let element = div().w_full().h(px(160.)).flex_shrink_0().child(scroller);
                styled(node, element)
            }
            "diff" => {
                let patch = node.text("patch").unwrap_or_default().to_owned();
                let key = json!([patch]);
                let parsed: &mut Option<Control<DiffState>> =
                    self.held(node, key, window, cx, |_, cx| {
                        let files = DiffFile::parse(&patch).ok()?;
                        let state = cx.new(|cx| DiffState::new(files, cx));
                        let redraw = cx.observe(&state, |_, _, cx| cx.notify());
                        Some(Control {
                            state,
                            _follows: redraw,
                        })
                    });
                match parsed {
                    Some(Control { state, .. }) => {
                        let element = div()
                            .w_full()
                            .h(px(160.))
                            .flex_shrink_0()
                            .child(Diff::new(state));
                        styled(node, element)
                    }
                    // Not a patch: shown as the text it is.
                    None => styled(
                        node,
                        div()
                            .font_family(cx.theme().mono_font_family.clone())
                            .child(patch),
                    ),
                }
            }
            "carousel" => {
                let count = node.children.len();
                let control: &mut Control<CarouselState> =
                    self.held(node, json!(count), window, cx, |_, cx| {
                        let state = cx.new(|_| CarouselState::new(count));
                        let redraw = cx.observe(&state, |_, _, cx| cx.notify());
                        Control {
                            state,
                            _follows: redraw,
                        }
                    });
                let state = control.state.clone();
                let slides: Vec<_> = node
                    .children
                    .iter()
                    .enumerate()
                    .map(|(at, child)| {
                        CarouselItem::new(SharedString::from(child.id.clone()), at, &state)
                            .child(self.element(child, window, cx))
                    })
                    .collect();
                let carousel = Carousel::new(id, &state)
                    .child(CarouselContent::new(&state).children(slides))
                    .child(CarouselPrevious::new(&state))
                    .child(CarouselNext::new(&state));
                styled(node, carousel)
            }
            "dropdown_button" => {
                let label = node.text("label").unwrap_or_default().to_owned();
                let mut button =
                    Button::new(SharedString::from(format!("action {id}"))).label(label);
                if node.wants("on_click") {
                    let owner = node.id.clone();
                    button = button.on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        emit(cx, &owner, "on_click", Value::Null);
                    }));
                }
                let (entries, owner) = (node.menu.clone(), node.id.clone());
                let surface = cx.weak_entity();
                // It panics without a button or a menu, so it gets both.
                let mut element =
                    DropdownButton::new(id)
                        .button(button)
                        .dropdown_menu(move |menu, _, _| {
                            let (surface, owner) = (surface.clone(), owner.clone());
                            menu_of(&entries, menu, move |entry, cx| {
                                let value = Value::from(entry);
                                let _ =
                                    surface.update(cx, |_, cx| emit(cx, &owner, "on_menu", value));
                            })
                        });
                element = match node.text("variant") {
                    Some("primary") => element.primary(),
                    Some("danger") => element.danger(),
                    Some("ghost") => element.ghost(),
                    _ => element,
                };
                styled(node, element)
            }
            "popover" => {
                let label = node.text("label").unwrap_or_default().to_owned();
                let trigger = Button::new(SharedString::from(format!("open {id}"))).label(label);
                let (surface, content) = (cx.weak_entity(), node.children.clone());
                let popover = Popover::new(id)
                    .trigger(trigger)
                    .content(move |_, window, cx| {
                        let children = surface.update(cx, |this, cx| {
                            content
                                .iter()
                                .map(|child| this.element(child, window, cx))
                                .collect::<Vec<_>>()
                        });
                        v_flex().gap_2().children(children.unwrap_or_default())
                    });
                styled(node, popover)
            }
            "description_list" => {
                let mut list = DescriptionList::new()
                    .columns((number(node, "columns", 1.) as usize).clamp(1, 12));
                for item in objects(node, "items") {
                    list = list.item(word(item, "label"), word(item, "value"), 1);
                }
                super::wrapped(node, list)
            }
            "kbd" => {
                let keys = node.text("keys").unwrap_or_default();
                let os = crate::view::plugins::menus::host();
                match Keystroke::parse_with_os(keys, os) {
                    Ok(stroke) => styled(node, Kbd::new(stroke)),
                    Err(_) => super::wrapped(node, keys.to_owned()),
                }
            }
            "action_bar" => self.action_bar(node, window, cx),
            _ => {
                return self
                    .input(node, window, cx)
                    .or_else(|| self.list(node, window, cx));
            }
        };
        Some(element)
    }
}
