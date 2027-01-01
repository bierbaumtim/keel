//! The components written by hand: they keep state, or take what JSON names
//! only as data.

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

/// A text field of any kind: what it says about itself.
pub(super) struct Field<M: InputModeKind> {
    pub(super) state: Entity<InputBaseState<M>>,
    _changes: Subscription,
}

type Entry<T> = (Entity<T>, Subscription);

/// A button of `icon_button`, which tells the plugin when it is clicked.
fn bar_button(node: &Node, surface: &WeakEntity<Surface>) -> Btn {
    let (surface, id) = (surface.clone(), node.id.clone());
    let wants = node.wants("on_click");
    let click: Click = Rc::new(move |_, cx| {
        if wants {
            let _ = surface.update(cx, |_, cx| emit(cx, &id, "on_click", Value::Null));
        }
    });
    let mut button = Btn::new(node.id.clone(), click)
        .disabled(node.flag("disabled"))
        .selected(node.flag("selected"));
    if let Some(name) = node.text("icon") {
        button = button.icon(super::lucide(Some(name)));
    }
    if let Some(text) = node.text("text") {
        button = button.text(text);
    }
    if let Some(label) = node.text("label") {
        button = button.tip(label);
    }
    match node.text("variant") {
        Some("primary") => button.primary(),
        Some("ghost") | None if node.text("text").is_none() => button.ghost(),
        _ => button,
    }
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

fn date(value: Option<&str>) -> Option<jiff::civil::Date> {
    value?.parse().ok()
}

impl Surface {
    /// The state of an element, made when it is new or `key` differs.
    #[allow(
        clippy::expect_used,
        reason = "the entry is put there right above, with this type"
    )]
    fn held<T: 'static>(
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
    fn carry_over<T: 'static>(&mut self, node: &Node, key: &Value, read: impl FnOnce(&T) -> Value) {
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
    fn value_for(&mut self, node: &Node, name: &str) -> Option<Value> {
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

    /// Single line, several lines or code: what is typed, kept and reported.
    fn field<M: InputModeKind>(
        &mut self,
        node: &Node,
        window: &mut Window,
        cx: &mut Context<Self>,
        build: impl FnOnce(&mut Window, &mut Context<InputBaseState<M>>) -> InputBaseState<M> + 'static,
    ) -> Entity<InputBaseState<M>> {
        let key = json!([
            node.kind,
            node.props.get("placeholder"),
            node.props.get("masked"),
            node.props.get("language"),
            node.props.get("rows"),
            node.props.get("min"),
            node.props.get("max"),
            node.props.get("step"),
        ]);
        self.carry_over(node, &key, |field: &Field<M>| {
            field.state.read(cx).value().to_string().into()
        });
        let id = node.id.clone();
        let field = self.held(node, key, window, cx, |window, cx| {
            let state = cx.new(|cx| build(window, cx));
            let changes = cx.subscribe_in(
                &state,
                window,
                move |_, state, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        let value = state.read(cx).value().to_string();
                        emit(cx, &id, "on_change", value.into());
                    }
                },
            );
            Field {
                state,
                _changes: changes,
            }
        });
        let shown = field.state.clone();
        if let Some(value) = self.value_for(node, "value")
            && let Some(value) = value.as_str().map(str::to_owned)
            && shown.read(cx).value() != value.as_str()
        {
            shown.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        shown
    }

    #[cfg(test)]
    pub(super) fn field_of<M: InputModeKind>(&mut self, id: &str) -> Option<&mut Field<M>> {
        self.held.get_mut(id)?.state.downcast_mut()
    }

    fn line(
        &mut self,
        node: &Node,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let placeholder = node.text("placeholder").unwrap_or_default().to_owned();
        let value = node.text("value").unwrap_or_default().to_owned();
        let masked = node.flag("masked");
        self.field(node, window, cx, move |window, cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .default_value(value)
                .masked(masked)
        })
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
            "input" => {
                let state = self.line(node, window, cx);
                let mut input = gpui_kit::component::input::Input::new(&state);
                if let Some(prefix) = node.text("prefix") {
                    input = input.prefix(super::lucide(Some(prefix)));
                }
                styled(node, input)
            }
            "icon_button" => {
                let button = bar_button(node, &cx.weak_entity());
                let element = button.build(id.clone(), gpui_kit::component::Size::Medium);
                styled(node, element)
            }
            "spacer" => styled(node, div().flex_1()),
            "action_bar" => {
                let surface = cx.weak_entity();
                let size = match node.text("size") {
                    Some("small") => gpui_kit::component::Size::Small,
                    Some("xsmall") => gpui_kit::component::Size::XSmall,
                    _ => gpui_kit::component::Size::Medium,
                };
                let mut bar = ActionBar::new(id.clone()).size(size);
                for child in &node.children {
                    match child.kind.as_str() {
                        "icon_button" => bar = bar.button(bar_button(child, &surface)),
                        "input" => {
                            bar = bar.search(SearchField {
                                state: self.line(child, window, cx),
                                icon: super::lucide(Some(child.text("prefix").unwrap_or("search"))),
                                label: child.text("placeholder").unwrap_or_default().to_owned(),
                            });
                        }
                        "checkbox" => {
                            let (node_id, surface) = (child.id.clone(), surface.clone());
                            let event = if child.wants("on_click") {
                                "on_click"
                            } else {
                                "on_change"
                            };
                            let change: Change = Rc::new(move |checked, _, cx| {
                                let _ = surface.update(cx, |_, cx| {
                                    emit(cx, &node_id, event, Value::from(checked))
                                });
                            });
                            let label = child.text("label").unwrap_or_default();
                            let checked = child.props.get("checked").and_then(Value::as_bool);
                            let tick =
                                Tick::new(child.id.clone(), label, checked == Some(true), change)
                                    .disabled(child.flag("disabled"));
                            bar = bar.tick(tick);
                        }
                        "text" => {
                            let text = child.text("text").unwrap_or_default().to_owned();
                            bar = bar.custom(None, move |_, cx| {
                                div()
                                    .whitespace_nowrap()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(text.clone())
                                    .into_any_element()
                            });
                        }
                        "select" => {
                            // The list is built as a page's is; the bar draws it
                            // in a width of its own.
                            drop(self.select(child, window, cx));
                            let Some(choice) = self.selects.get(&child.id) else {
                                continue;
                            };
                            let state = choice.state.clone();
                            let options = strings(child, "options");
                            let (node_id, owner) = (child.id.clone(), surface.clone());
                            let pick: crate::view::bar::Pick = Rc::new(move |value, _, cx| {
                                let _ = owner.update(cx, |_, cx| {
                                    emit(cx, &node_id, "on_change", value.into())
                                });
                            });
                            let title = child.text("label").unwrap_or_default().to_owned();
                            bar = bar.choice(
                                crate::view::bar::Choice {
                                    title: if title.is_empty() {
                                        child.id.clone()
                                    } else {
                                        title
                                    },
                                    options,
                                    selected: state
                                        .read(cx)
                                        .selected_value()
                                        .map(|value| value.to_string()),
                                    pick,
                                },
                                move |_, _| {
                                    gpui_kit::component::select::Select::new(&state)
                                        .into_any_element()
                                },
                            );
                        }
                        "spacer" => bar = bar.spacer(),
                        _ => {}
                    }
                }
                super::wrapped(node, bar)
            }
            "number_input" => {
                let step = node.number("step").filter(|step| *step > 0.).unwrap_or(1.);
                let low = node.number("min").unwrap_or(f64::MIN);
                let high = node.number("max").unwrap_or(f64::MAX).max(low);
                let value = node.text("value").unwrap_or_default().to_owned();
                let placeholder = node.text("placeholder").unwrap_or_default().to_owned();
                // The state steps within the bounds by itself.
                let state = self.field(node, window, cx, move |window, cx| {
                    InputState::new(window, cx)
                        .step(step)
                        .min(low)
                        .max(high)
                        .placeholder(placeholder)
                        .default_value(value)
                });
                styled(node, NumberInput::new(&state))
            }
            "textarea" => {
                let placeholder = node.text("placeholder").unwrap_or_default().to_owned();
                let value = node.text("value").unwrap_or_default().to_owned();
                let rows = (number(node, "rows", 4.) as usize).clamp(1, 100);
                let state = self.field(node, window, cx, move |window, cx| {
                    TextareaState::new(window, cx)
                        .rows(rows)
                        .placeholder(placeholder)
                        .default_value(value)
                });
                styled(node, Textarea::new(&state))
            }
            "editor" => {
                let value = node.text("value").unwrap_or_default().to_owned();
                let language = node.text("language").unwrap_or("text").to_owned();
                let state = self.field(node, window, cx, move |window, cx| {
                    EditorState::new(window, cx)
                        .language(language)
                        .line_number(true)
                        .default_value(value)
                });
                let element = div()
                    .w_full()
                    .h(px(120.))
                    .flex_shrink_0()
                    .child(Editor::new(&state).h_full());
                styled(node, element)
            }
            "slider" => {
                let (low, high) = (number(node, "min", 0.), number(node, "max", 100.));
                let high = high.max(low + 1.);
                let step = number(node, "step", 1.).abs().max(f32::EPSILON);
                let start = number(node, "value", low).clamp(low, high);
                let owner = node.id.clone();
                let key = json!([low, high, step]);
                let entry = self.held(node, key, window, cx, |_, cx| {
                    let state = cx.new(|_| {
                        SliderState::new()
                            .min(low)
                            .max(high)
                            .step(step)
                            .default_value(start)
                    });
                    let changes = cx.subscribe(&state, move |_, _, event: &SliderEvent, cx| {
                        if let SliderEvent::Change(SliderValue::Single(value)) = event {
                            emit(cx, &owner, "on_change", json!(value));
                        }
                    });
                    (state, changes)
                });
                let state = entry.0.clone();
                if let Some(value) = self.value_for(node, "value").and_then(|v| v.as_f64()) {
                    let value = (value as f32).clamp(low, high);
                    state.update(cx, |state, cx| state.set_value(value, window, cx));
                }
                styled(node, Slider::new(&state))
            }
            "color_picker" | "color_select" => {
                let owner = node.id.clone();
                let entry = self.held(node, Value::Null, window, cx, |window, cx| {
                    let state = cx.new(|cx| ColorPickerState::new(window, cx));
                    let changes =
                        cx.subscribe(&state, move |_, _, event: &ColorPickerEvent, cx| {
                            let ColorPickerEvent::Change(color) = event;
                            if let Some(color) = color {
                                emit(cx, &owner, "on_change", color.to_hex().into());
                            }
                        });
                    (state, changes)
                });
                let state = entry.0.clone();
                if let Some(color) = self.value_for(node, "value")
                    && let Some(color) = color.as_str().and_then(|c| Hsla::parse_hex(c).ok())
                {
                    state.update(cx, |state, cx| state.set_value(color, window, cx));
                }
                match node.kind.as_str() {
                    "color_select" => styled(node, ColorSelect::new(&state)),
                    _ => styled(node, ColorPicker::new(&state)),
                }
            }
            "date_picker" => {
                let owner = node.id.clone();
                let entry = self.held(node, Value::Null, window, cx, |window, cx| {
                    let state = cx.new(|cx| DatePickerState::new(window, cx));
                    let changes = cx.subscribe(&state, move |_, _, event: &DatePickerEvent, cx| {
                        let DatePickerEvent::Change(chosen) = event;
                        if let DateTime::Single(Some(chosen)) = chosen {
                            let day = chosen.date().to_string();
                            emit(cx, &owner, "on_change", day.into());
                        }
                    });
                    (state, changes)
                });
                let state = entry.0.clone();
                if let Some(value) = self.value_for(node, "value")
                    && let Some(day) = date(value.as_str())
                {
                    state.update(cx, |state, cx| state.set_date(day, window, cx));
                }
                styled(node, DatePicker::new(&state))
            }
            "calendar" => {
                let owner = node.id.clone();
                let entry = self.held(node, Value::Null, window, cx, |window, cx| {
                    let state = cx.new(|cx| CalendarState::new(window, cx));
                    let changes = cx.subscribe(&state, move |_, _, event: &CalendarEvent, cx| {
                        let CalendarEvent::Selected(Date::Single(Some(day))) = event else {
                            return;
                        };
                        emit(cx, &owner, "on_change", day.to_string().into());
                    });
                    (state, changes)
                });
                let state = entry.0.clone();
                if let Some(value) = self.value_for(node, "value")
                    && let Some(day) = date(value.as_str())
                {
                    state.update(cx, |state, cx| state.set_date(day, window, cx));
                }
                styled(node, Calendar::new(&state))
            }
            "time_field" => {
                let owner = node.id.clone();
                let entry = self.held(node, Value::Null, window, cx, |window, cx| {
                    let state = cx.new(|cx| TimeFieldState::new(window, cx));
                    let changes = cx.subscribe(&state, move |_, _, event: &TimeFieldEvent, cx| {
                        let TimeFieldEvent::Change(time) = event;
                        emit(cx, &owner, "on_change", time.to_string().into());
                    });
                    (state, changes)
                });
                let state = entry.0.clone();
                if let Some(value) = self.value_for(node, "value")
                    && let Some(time) = value.as_str().and_then(|t| t.parse().ok())
                {
                    state.update(cx, |state, cx| state.set_time(time, window, cx));
                }
                styled(node, TimeField::new(&state))
            }
            "message_scroller" => {
                let count = node.children.len();
                let entry: &mut (Entity<MessageScrollerState>, usize, Subscription) =
                    self.held(node, Value::Null, window, cx, |_, cx| {
                        let state = cx.new(|cx| MessageScrollerState::new(count, cx));
                        let redraw = cx.observe(&state, |_, _, cx| cx.notify());
                        (state, count, redraw)
                    });
                let (state, before) = (entry.0.clone(), entry.1);
                entry.1 = count;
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
            "questionnaire" => self.questionnaire(node, window, cx),
            "otp_input" => {
                let length = (number(node, "length", 6.) as usize).clamp(1, 32);
                let masked = node.flag("masked");
                let owner = node.id.clone();
                let key = json!([length, masked]);
                let entry = self.held(node, key, window, cx, |window, cx| {
                    let state = cx.new(|cx| OtpState::new(length, window, cx).masked(masked));
                    let changes = cx.subscribe(&state, move |_, state, event: &OtpEvent, cx| {
                        if matches!(event, OtpEvent::Change) {
                            let value = state.read(cx).value().to_string();
                            emit(cx, &owner, "on_change", value.into());
                        }
                    });
                    (state, changes)
                });
                let state = entry.0.clone();
                if let Some(value) = self.value_for(node, "value")
                    && let Some(value) = value.as_str().map(str::to_owned)
                    && state.read(cx).value().as_ref() != value
                {
                    state.update(cx, |state, cx| state.set_value(value, window, cx));
                }
                super::wrapped(node, OtpInput::new(&state))
            }
            "combobox" => {
                let options: Vec<SharedString> = strings(node, "options")
                    .into_iter()
                    .map(SharedString::from)
                    .collect();
                let owner = node.id.clone();
                let key = json!([node.props.get("options")]);
                let items = options.clone();
                self.carry_over(node, &key, |(state, _): &Entry<ComboboxState<Choices>>| {
                    let chosen = state.read(cx).selected_values();
                    json!(chosen.iter().map(ToString::to_string).collect::<Vec<_>>())
                });
                let entry: &mut Entry<ComboboxState<Choices>> =
                    self.held(node, key, window, cx, |window, cx| {
                        let state = cx.new(|cx| {
                            ComboboxState::new(Choices::new(items), Vec::new(), window, cx)
                                .multiple(true)
                                .searchable(true)
                        });
                        let changes = cx.subscribe(
                            &state,
                            move |_, _, event: &ComboboxEvent<Choices>, cx| {
                                if let ComboboxEvent::Change(values) = event {
                                    let values: Vec<String> =
                                        values.iter().map(|v| v.to_string()).collect();
                                    emit(cx, &owner, "on_change", json!(values));
                                }
                            },
                        );
                        (state, changes)
                    });
                let state = entry.0.clone();
                if let Some(chosen) = self.value_for(node, "selected") {
                    let chosen = chosen.as_array().cloned().unwrap_or_default();
                    let rows: Vec<IndexPath> = options
                        .iter()
                        .enumerate()
                        .filter(|(_, option)| {
                            chosen.iter().any(|c| c.as_str() == Some(option.as_ref()))
                        })
                        .map(|(row, _)| IndexPath::default().row(row))
                        .collect();
                    state.update(cx, |state, cx| {
                        state.set_selected_indices(rows, window, cx);
                    });
                }
                styled(node, Combobox::new(&state))
            }
            "list" => {
                let owner = node.id.clone();
                let key = json!([node.props.get("searchable")]);
                let searchable = node.flag("searchable");
                let entry: &mut Entry<ListState<Entries>> =
                    self.held(node, key, window, cx, |window, cx| {
                        let state = cx.new(|cx| {
                            ListState::new(Entries::default(), window, cx).searchable(searchable)
                        });
                        let events =
                            cx.subscribe(&state, move |_, state, event: &ListEvent, cx| {
                                let (name, row) = match event {
                                    ListEvent::Select(row) => ("on_select", row),
                                    ListEvent::Confirm(row) => ("on_open", row),
                                    ListEvent::Cancel => return,
                                };
                                if let Some(key) = state.read(cx).delegate().key(row.row) {
                                    emit(cx, &owner, name, key.to_string().into());
                                }
                            });
                        (state, events)
                    });
                let state = entry.0.clone();
                if self.changed(node, "items").is_some() {
                    let items = objects(node, "items")
                        .map(|item| (word(item, "key"), word(item, "title"), word(item, "detail")))
                        .collect();
                    state.update(cx, |list, cx| {
                        // What is chosen is known by its key, not by its row.
                        let chosen = list
                            .selected_index()
                            .and_then(|at| list.delegate().key(at.row).cloned());
                        list.delegate_mut().take(items);
                        if let Some(key) = chosen {
                            let row = list.delegate().row(Some(key.as_ref()));
                            list.set_selected_index(row, window, cx);
                        }
                        cx.notify();
                    });
                }
                if let Some(key) = self.pending.remove(&node.id) {
                    state.update(cx, |list, cx| {
                        let row = list.delegate().row(key.as_str());
                        list.set_selected_index(row, window, cx);
                    });
                }
                let element = div()
                    .id(id)
                    .w_full()
                    .h(px(120.))
                    .flex_shrink_0()
                    .child(List::new(&state));
                styled(node, element)
            }
            "tree" => {
                let entry: &mut Entry<TreeState> =
                    self.held(node, Value::Null, window, cx, |_, cx| {
                        let state = cx.new(|cx| TreeState::new(cx));
                        let redraw = cx.observe(&state, |_, _, cx| cx.notify());
                        (state, redraw)
                    });
                let state = entry.0.clone();
                if self.changed(node, "items").is_some() {
                    let was = self.branches.remove(&node.id).unwrap_or_default();
                    let mut now = Branches::new();
                    let items = branches(objects(node, "items"), 0, &was, &mut now);
                    self.branches.insert(node.id.clone(), now);
                    state.update(cx, |tree, cx| {
                        let chosen = tree.selected_item().map(|item| item.id.clone());
                        tree.set_items(items, cx);
                        // Not by opening folders: the user may have closed its own.
                        let row = chosen.and_then(|key| tree.index_of(&key));
                        tree.set_selected_index(row, cx);
                    });
                }
                let (surface, owner) = (cx.weak_entity(), node.id.clone());
                let tree = Tree::new(&state, move |row, entry, _, _, _| {
                    let (surface, owner) = (surface.clone(), owner.clone());
                    let item = entry.item();
                    let (key, folder) = (item.id.clone(), entry.is_folder());
                    let open = match (folder, entry.is_expanded()) {
                        (false, _) => "  ",
                        (true, true) => "▾ ",
                        (true, false) => "▸ ",
                    };
                    ListItem::new(row)
                        .pl(px(8. + 16. * entry.depth() as f32))
                        .child(format!("{open}{}", item.label))
                        .on_click(move |_, _, cx| {
                            let key = key.to_string();
                            let _ = surface
                                .update(cx, |_, cx| emit(cx, &owner, "on_select", key.into()));
                        })
                });
                let element = div()
                    .id(id)
                    .w_full()
                    .h(px(120.))
                    .flex_shrink_0()
                    .child(tree);
                styled(node, element)
            }
            "diff" => {
                let patch = node.text("patch").unwrap_or_default().to_owned();
                let key = json!([patch]);
                let parsed: &mut Option<Entry<DiffState>> =
                    self.held(node, key, window, cx, |_, cx| {
                        let files = DiffFile::parse(&patch).ok()?;
                        let state = cx.new(|cx| DiffState::new(files, cx));
                        let redraw = cx.observe(&state, |_, _, cx| cx.notify());
                        Some((state, redraw))
                    });
                match parsed {
                    Some((state, _)) => {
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
                let entry: &mut Entry<CarouselState> =
                    self.held(node, json!(count), window, cx, |_, cx| {
                        let state = cx.new(|_| CarouselState::new(count));
                        let redraw = cx.observe(&state, |_, _, cx| cx.notify());
                        (state, redraw)
                    });
                let state = entry.0.clone();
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
            _ => return None,
        };
        Some(element)
    }
}

impl Surface {
    /// Questions answered one after another.
    fn questionnaire(
        &mut self,
        node: &Node,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let owner = node.id.clone();
        let key = json!([node.props.get("questions")]);
        // A key used twice would make no questionnaire at all.
        let questions = once(objects(node, "questions"));
        let asked = questions.clone();
        let built: &mut Entry<QuestionnaireState> =
            self.held(node, key, window, cx, move |window, cx| {
                let items: Vec<_> = asked
                    .iter()
                    .map(|question| {
                        let title = word(question, "title");
                        let flag = |name| question.get(name) == Some(&Value::Bool(true));
                        let mut item =
                            QuestionnaireItemDefinition::new(word(question, "key"), title.clone())
                                .with_required(flag("required"))
                                .with_multiple(flag("multiple"));
                        for choice in once(choices_of(question)) {
                            item = item.with_choice(QuestionnaireChoiceDefinition::new(
                                word(&choice, "key"),
                                word(&choice, "title"),
                            ));
                        }
                        if flag("text") {
                            let input = cx.new(|cx| InputState::new(window, cx));
                            item = item.with_input(QuestionnaireInputDefinition::new(input, title));
                        }
                        item
                    })
                    .collect();
                #[allow(
                    clippy::expect_used,
                    reason = "a key twice is a bug of the plugin, which has no way to be reported"
                )]
                let state = cx
                    .new(|cx| QuestionnaireState::new(items, cx).expect("every key is there once"));
                let events = cx.subscribe(&state, move |_, _, event: &QuestionnaireEvent, cx| {
                    let QuestionnaireEvent::Submit(submission) = event else {
                        return;
                    };
                    let answers: serde_json::Map<String, Value> = submission
                        .items()
                        .iter()
                        .map(|item| {
                            let answer = item.answer();
                            let mut given: Vec<String> =
                                answer.choices().iter().map(|c| c.to_string()).collect();
                            given.extend(answer.freeform().map(|text| text.to_string()));
                            (item.name().to_string(), json!(given))
                        })
                        .collect();
                    emit(cx, &owner, "on_submit", Value::Object(answers));
                });
                (state, events)
            });
        let state = built.0.clone();
        let items = questions.iter().map(|question| {
            let key = word(question, "key");
            let choices = once(choices_of(question)).into_iter().map(|choice| {
                let value = word(&choice, "key");
                QuestionnaireChoice::new(&state, key.clone(), value).child(word(&choice, "title"))
            });
            let text = (question.get("text") == Some(&Value::Bool(true)))
                .then(|| QuestionnaireInput::new(&state, key.clone()));
            QuestionnaireItem::new(&state, key.clone())
                .child(word(question, "title"))
                .child(QuestionnaireChoices::new(&state, key.clone()).children(choices))
                .children(text)
                .child(QuestionnaireError::new(&state, key))
        });
        let questionnaire = Questionnaire::new(&state)
            .child(QuestionnaireProgress::new(&state))
            .children(items)
            .child(QuestionnaireActions::new(&state));
        styled(node, questionnaire)
    }
}

/// The first of each `key`.
fn once<'a>(items: impl Iterator<Item = &'a Value>) -> Vec<Value> {
    let mut seen = std::collections::HashSet::new();
    items
        .filter(|item| seen.insert(word(item, "key")))
        .cloned()
        .collect()
}

fn choices_of(question: &Value) -> impl Iterator<Item = &Value> {
    let choices = question.get("choices").and_then(Value::as_array);
    choices.into_iter().flatten().take(MAX_COUNT)
}

/// The items of a tree; deeper ones than anyone would open are left out.
/// A folder is as the user left it, unless the plugin now says otherwise than
/// it did.
fn branches<'a>(
    items: impl Iterator<Item = &'a Value>,
    depth: usize,
    was: &Branches,
    now: &mut Branches,
) -> Vec<TreeItem> {
    items
        .map(|item| {
            let children = item.get("children").and_then(Value::as_array);
            let children = children.into_iter().flatten().take(MAX_ITEMS);
            let key = word(item, "key");
            let said = item.get("expanded") == Some(&Value::Bool(true));
            let open = match was.get(&key) {
                Some((before, shown)) if *before == said => shown.is_expanded(),
                _ => said,
            };
            let mut branch = TreeItem::new(key.clone(), word(item, "title")).expanded(open);
            // A clone shares whether it is open. Made before the children are
            // there, so that none of them is copied.
            now.insert(key, (said, branch.clone()));
            if depth < 32 {
                branch = branch.children(branches(children, depth + 1, was, now));
            }
            branch
        })
        .collect()
}

/// The rows of a list, filtered by what is searched for.
#[derive(Default)]
pub(super) struct Entries {
    /// Key, title and the line below it.
    all: Vec<(SharedString, SharedString, SharedString)>,
    shown: Vec<usize>,
    query: String,
    selected: Option<usize>,
}

impl Entries {
    fn take(&mut self, items: Vec<(SharedString, SharedString, SharedString)>) {
        self.all = items;
        self.filter();
    }

    fn filter(&mut self) {
        let query = self.query.to_lowercase();
        self.shown = (0..self.all.len())
            .filter(|&at| {
                self.all.get(at).is_some_and(|(_, title, detail)| {
                    title.to_lowercase().contains(&query) || detail.to_lowercase().contains(&query)
                })
            })
            .collect();
    }

    fn row(&self, key: Option<&str>) -> Option<IndexPath> {
        let row = (0..self.shown.len()).find(|&row| self.key(row).map(|k| &**k) == key);
        row.map(|row| IndexPath::default().row(row))
    }

    pub(super) fn key(&self, row: usize) -> Option<&SharedString> {
        Some(&self.all.get(*self.shown.get(row)?)?.0)
    }
}

impl ListDelegate for Entries {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.shown.len()
    }

    fn render_item(
        &mut self,
        row: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let (key, title, detail) = self.all.get(*self.shown.get(row.row)?)?;
        let detail = (!detail.is_empty()).then(|| {
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(detail.clone())
        });
        Some(
            ListItem::new(SharedString::from(format!("item {key}")))
                .selected(self.selected == Some(row.row))
                .child(v_flex().child(title.clone()).children(detail)),
        )
    }

    fn set_selected_index(
        &mut self,
        row: Option<IndexPath>,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) {
        self.selected = row.map(|row| row.row);
        cx.notify();
    }

    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        self.query = query.to_owned();
        self.filter();
        cx.notify();
        Task::ready(())
    }
}
