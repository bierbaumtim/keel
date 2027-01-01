//! The elements the user types or chooses something in.

use super::super::{lucide, wrapped};
use super::*;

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

fn date(value: Option<&str>) -> Option<jiff::civil::Date> {
    value?.parse().ok()
}

impl Surface {
    /// `None` for an element that is no input.
    pub(super) fn input(
        &mut self,
        node: &Node,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let element = match node.kind.as_str() {
            "input" => self.text_input(node, window, cx),
            "number_input" => self.number_input(node, window, cx),
            "textarea" => self.textarea(node, window, cx),
            "editor" => self.code_editor(node, window, cx),
            "slider" => self.slider(node, window, cx),
            "color_picker" | "color_select" => self.color(node, window, cx),
            "date_picker" => self.date_picker(node, window, cx),
            "calendar" => self.calendar(node, window, cx),
            "time_field" => self.time_field(node, window, cx),
            "questionnaire" => self.questionnaire(node, window, cx),
            "otp_input" => self.otp_input(node, window, cx),
            "combobox" => self.combobox(node, window, cx),
            _ => return None,
        };
        Some(element)
    }

    /// A line of text.
    fn text_input(
        &mut self,
        node: &Node,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = self.line(node, window, cx);
        let mut input = gpui_kit::component::input::Input::new(&state);
        if let Some(prefix) = node.text("prefix") {
            input = input.prefix(lucide(Some(prefix)));
        }
        styled(node, input)
    }

    /// A number, stepped within its bounds.
    fn number_input(
        &mut self,
        node: &Node,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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

    /// Several lines of text.
    fn textarea(&mut self, node: &Node, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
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

    /// Code, with line numbers.
    fn code_editor(
        &mut self,
        node: &Node,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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

    /// A number picked by dragging.
    fn slider(&mut self, node: &Node, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (low, high) = (number(node, "min", 0.), number(node, "max", 100.));
        let high = high.max(low + 1.);
        let step = number(node, "step", 1.).abs().max(f32::EPSILON);
        let start = number(node, "value", low).clamp(low, high);
        let key = json!([low, high, step]);
        let state = self.control(
            node,
            key,
            window,
            cx,
            move |_, _| {
                SliderState::new()
                    .min(low)
                    .max(high)
                    .step(step)
                    .default_value(start)
            },
            |_, event: &SliderEvent| match event {
                SliderEvent::Change(SliderValue::Single(value)) => Some(json!(value)),
                _ => None,
            },
        );
        if let Some(value) = self.value_for(node, "value").and_then(|v| v.as_f64()) {
            let value = (value as f32).clamp(low, high);
            state.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        styled(node, Slider::new(&state))
    }

    /// A colour, picked or chosen from a list.
    fn color(&mut self, node: &Node, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let state = self.control(
            node,
            Value::Null,
            window,
            cx,
            ColorPickerState::new,
            |_, event: &ColorPickerEvent| {
                let ColorPickerEvent::Change(color) = event;
                color.map(|color| color.to_hex().into())
            },
        );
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

    /// A day, picked from a popover.
    fn date_picker(
        &mut self,
        node: &Node,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = self.control(
            node,
            Value::Null,
            window,
            cx,
            DatePickerState::new,
            |_, event: &DatePickerEvent| match event {
                DatePickerEvent::Change(DateTime::Single(Some(chosen))) => {
                    Some(chosen.date().to_string().into())
                }
                _ => None,
            },
        );
        if let Some(value) = self.value_for(node, "value")
            && let Some(day) = date(value.as_str())
        {
            state.update(cx, |state, cx| state.set_date(day, window, cx));
        }
        styled(node, DatePicker::new(&state))
    }

    /// A day, picked from a month on the page.
    fn calendar(&mut self, node: &Node, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let state = self.control(
            node,
            Value::Null,
            window,
            cx,
            CalendarState::new,
            |_, event: &CalendarEvent| match event {
                CalendarEvent::Selected(Date::Single(Some(day))) => Some(day.to_string().into()),
                _ => None,
            },
        );
        if let Some(value) = self.value_for(node, "value")
            && let Some(day) = date(value.as_str())
        {
            state.update(cx, |state, cx| state.set_date(day, window, cx));
        }
        styled(node, Calendar::new(&state))
    }

    /// A time of day.
    fn time_field(
        &mut self,
        node: &Node,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = self.control(
            node,
            Value::Null,
            window,
            cx,
            TimeFieldState::new,
            |_, event: &TimeFieldEvent| {
                let TimeFieldEvent::Change(time) = event;
                Some(time.to_string().into())
            },
        );
        if let Some(value) = self.value_for(node, "value")
            && let Some(time) = value.as_str().and_then(|t| t.parse().ok())
        {
            state.update(cx, |state, cx| state.set_time(time, window, cx));
        }
        styled(node, TimeField::new(&state))
    }

    /// A code typed a digit at a time.
    fn otp_input(
        &mut self,
        node: &Node,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let length = (number(node, "length", 6.) as usize).clamp(1, 32);
        let masked = node.flag("masked");
        let key = json!([length, masked]);
        let state = self.control(
            node,
            key,
            window,
            cx,
            move |window, cx| OtpState::new(length, window, cx).masked(masked),
            |state, event: &OtpEvent| {
                matches!(event, OtpEvent::Change).then(|| state.value().to_string().into())
            },
        );
        if let Some(value) = self.value_for(node, "value")
            && let Some(value) = value.as_str().map(str::to_owned)
            && state.read(cx).value().as_ref() != value
        {
            state.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        wrapped(node, OtpInput::new(&state))
    }

    /// Several of the options, found by typing.
    fn combobox(&mut self, node: &Node, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let options: Vec<SharedString> = strings(node, "options")
            .into_iter()
            .map(SharedString::from)
            .collect();
        let key = json!([node.props.get("options")]);
        let items = options.clone();
        self.carry_over(node, &key, |control: &Control<ComboboxState<Choices>>| {
            let chosen = control.state.read(cx).selected_values();
            json!(chosen.iter().map(ToString::to_string).collect::<Vec<_>>())
        });
        let state = self.control(
            node,
            key,
            window,
            cx,
            |window, cx| {
                ComboboxState::new(Choices::new(items), Vec::new(), window, cx)
                    .multiple(true)
                    .searchable(true)
            },
            |_, event: &ComboboxEvent<Choices>| match event {
                ComboboxEvent::Change(values) => {
                    let values: Vec<String> =
                        values.iter().map(|value| value.to_string()).collect();
                    Some(json!(values))
                }
                _ => None,
            },
        );
        if let Some(chosen) = self.value_for(node, "selected") {
            let chosen = chosen.as_array().cloned().unwrap_or_default();
            let rows: Vec<IndexPath> = options
                .iter()
                .enumerate()
                .filter(|(_, option)| chosen.iter().any(|c| c.as_str() == Some(option.as_ref())))
                .map(|(row, _)| IndexPath::default().row(row))
                .collect();
            state.update(cx, |state, cx| {
                state.set_selected_indices(rows, window, cx);
            });
        }
        styled(node, Combobox::new(&state))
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
        self.carry_over(node, &key, |control: &Control<InputBaseState<M>>| {
            control.state.read(cx).value().to_string().into()
        });
        let shown = self.control(node, key, window, cx, build, |state, event: &InputEvent| {
            matches!(event, InputEvent::Change).then(|| state.value().to_string().into())
        });
        if let Some(value) = self.value_for(node, "value")
            && let Some(value) = value.as_str().map(str::to_owned)
            && shown.read(cx).value() != value.as_str()
        {
            shown.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        shown
    }

    pub(super) fn line(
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
        let built: &mut Control<QuestionnaireState> =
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
                Control {
                    state,
                    _follows: events,
                }
            });
        let state = built.state.clone();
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
