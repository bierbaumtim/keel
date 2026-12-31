//! A plugin that shows what the SDK can do: a command, a page with a table, a
//! dialog that checks what was typed, stored data and progress from a thread.
//!
//! Build it with `cargo build -p keel-plugin-sdk --example demo` and add
//! `target/debug/examples/demo` under Settings, Plugins.

use std::thread;
use std::time::Duration;

use keel_plugin_sdk::*;

#[derive(Clone)]
enum Msg {
    Add,
    Name(String),
    Color(String),
    Save,
    Cancel,
    Select(Vec<String>),
    Remove,
    Work,
    /// The number of the run and the step it has done.
    Progress(usize, usize),
    Trash(String),
    Files(Vec<String>),
    /// From the gallery; what it reports is only logged.
    Changed(String),
    /// Keel draws what the plugin says, so the choice has to be kept.
    Radio(usize),
    Tab(usize),
    Open(Vec<usize>),
}

#[derive(Default)]
struct Draft {
    name: String,
    color: String,
    error: String,
}

#[derive(Default)]
struct Demo {
    /// Name and color.
    notes: Vec<(String, String)>,
    selected: Vec<String>,
    draft: Option<Draft>,
    log: Vec<String>,
    /// The run of work that counts; an earlier one is cancelled.
    run: usize,
    /// What is chosen on the gallery page.
    radio: usize,
    tab: usize,
    open: Vec<usize>,
}

/// What Keel lists while the demo works.
fn work(step: usize) -> Task {
    Task::new("work", "Working")
        .detail(format!("step {step} of 5"))
        .progress(step as f32 / 5.)
        .cancellable()
}

impl Demo {
    fn save(&self, cx: &mut Context<Msg>) {
        cx.save(json!(self.notes));
    }
}

impl Demo {
    /// One of each element written by hand, and some of the generated ones.
    fn gallery(&self) -> Element<Msg> {
        let text_of = Msg::Changed;
        v_flex()
            .gap(px(8.))
            .child(
                number_input("number")
                    .value("3")
                    .min(0.)
                    .max(10.)
                    .step(1.)
                    .on_change(text_of),
            )
            .child(
                textarea("textarea")
                    .value("lines")
                    .rows(3)
                    .on_change(text_of),
            )
            .child(
                editor("editor")
                    .value("fn main() {}")
                    .language("rust")
                    .on_change(text_of),
            )
            .child(
                slider("slider")
                    .value(20.)
                    .min(0.)
                    .max(100.)
                    .step(5.)
                    .on_change(|v| Msg::Changed(v.to_string())),
            )
            .child(color_picker("color").value("#336699").on_change(text_of))
            .child(date_picker("date").value("2026-12-20").on_change(text_of))
            .child(calendar("calendar").value("2026-12-20").on_change(text_of))
            .child(
                otp_input("otp")
                    .length(4)
                    .value("12")
                    .masked(true)
                    .on_change(text_of),
            )
            .child(
                combobox("combobox")
                    .options(["a", "b"])
                    .selected(["b"])
                    .on_change(|v| Msg::Changed(v.join(","))),
            )
            .child(
                list("list")
                    .items([("one", "One", "The first"), ("two", "Two", "")])
                    .searchable(true)
                    .on_select(text_of)
                    .on_open(text_of),
            )
            .child(
                tree("tree")
                    .items([Branch::new("src", "src")
                        .expanded()
                        .child(Branch::new("lib", "lib.rs"))])
                    .on_select(text_of),
            )
            .child(diff("diff", "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n"))
            .child(
                carousel("carousel")
                    .child(text("First"))
                    .child(text("Second")),
            )
            .child(
                dropdown_button("dropdown")
                    .label("Run")
                    .variant("primary")
                    .on_click(Msg::Changed("run".into()))
                    .menu([MenuEntry::new("again", "Run again")], text_of),
            )
            .child(popover("popover").label("More").child(text("Inside")))
            .child(description_list().columns(2).item("Name", "Keel"))
            .child(kbd("secondary-shift-u"))
            .child(
                color_select("select-color")
                    .value("#336699")
                    .on_change(text_of),
            )
            .child(time_field("time").value("09:30").on_change(text_of))
            .child(message_scroller("messages").child(text("Hello")))
            .child(
                questionnaire("questionnaire")
                    .questions([Question::new("why", "Why?").choice("a", "Because").text()])
                    .on_submit(|answers| Msg::Changed(format!("{answers:?}"))),
            )
            .child(
                radio_group("radios")
                    .child(radio("first").label("First"))
                    .child(radio("second").label("Second"))
                    .selected_index(self.radio)
                    .on_click(Msg::Radio),
            )
            .child(
                tab_bar("tabs")
                    .underline()
                    .child(tab().label("One"))
                    .child(tab().label("Two"))
                    .selected_index(self.tab)
                    .on_click(Msg::Tab),
            )
            .child(text(match self.tab {
                0 => "The first page",
                _ => "The second page",
            }))
            .child(
                accordion("accordion")
                    .child(
                        accordion_item()
                            .title("Title")
                            .open(self.open.contains(&0))
                            .child(text("Folded away until opened")),
                    )
                    .on_toggle_click(Msg::Open),
            )
            .child(icon("git-branch"))
            .child(alert("alert", "Careful").title("Note"))
    }
}

impl Plugin for Demo {
    type Msg = Msg;

    fn name(&self) -> String {
        "Demo".into()
    }

    fn commands(&self) -> Vec<Command> {
        vec![Command::new("count", "Demo: count the notes").shortcut("secondary-shift-u")]
    }

    fn pages(&self) -> Vec<Page> {
        vec![Page::new("notes", "Notes"), Page::new("gallery", "Gallery")]
    }

    fn load(&mut self, data: Value, _cx: &mut Context<Msg>) {
        let rows = data.as_array().into_iter().flatten();
        self.notes = rows
            .filter_map(|row| Some((row[0].as_str()?.into(), row[1].as_str()?.into())))
            .collect();
    }

    fn command(&mut self, _command: &str, cx: &mut Context<Msg>) {
        let count = format!("{} notes", self.notes.len());
        self.log.push(count.clone());
        cx.notify(Level::Info, count);
    }

    fn update(&mut self, msg: Msg, cx: &mut Context<Msg>) {
        match msg {
            Msg::Add => {
                self.draft = Some(Draft {
                    color: "blue".into(),
                    ..Draft::default()
                })
            }
            Msg::Name(name) => {
                if let Some(draft) = &mut self.draft {
                    draft.name = name;
                }
            }
            Msg::Color(color) => {
                if let Some(draft) = &mut self.draft {
                    draft.color = color;
                }
            }
            Msg::Save => {
                let Some(draft) = &mut self.draft else { return };
                if draft.name.trim().is_empty() {
                    draft.error = "A name is needed".into();
                    return;
                }
                let note = (draft.name.trim().to_owned(), draft.color.clone());
                self.notes.retain(|(name, _)| *name != note.0);
                self.notes.push(note);
                self.draft = None;
                self.save(cx);
            }
            Msg::Cancel => self.draft = None,
            Msg::Select(keys) => self.selected = keys,
            Msg::Remove => {
                self.notes.retain(|(name, _)| !self.selected.contains(name));
                self.selected.clear();
                self.save(cx);
            }
            Msg::Work => {
                self.log.clear();
                self.run += 1;
                cx.task(work(0));
                let (proxy, run) = (cx.proxy(), self.run);
                thread::spawn(move || {
                    for step in 1..=5 {
                        thread::sleep(Duration::from_millis(300));
                        proxy.send(Msg::Progress(run, step));
                    }
                });
            }
            Msg::Trash(key) => {
                self.notes.retain(|note| note.0 != key);
                self.save(cx);
            }
            Msg::Files(paths) => self.log.extend(paths),
            Msg::Changed(value) => self.log.push(value),
            Msg::Radio(index) => self.radio = index,
            Msg::Tab(index) => self.tab = index,
            Msg::Open(open) => self.open = open,
            Msg::Progress(run, step) if run == self.run => {
                self.log.push(format!("step {step} of 5 done"));
                if step < 5 {
                    cx.task(work(step));
                } else {
                    cx.task_done("work");
                }
            }
            Msg::Progress(..) => {}
        }
    }

    fn cancel_task(&mut self, id: &str, cx: &mut Context<Msg>) {
        self.run += 1;
        cx.task_done(id);
    }

    fn view(&self, page: &str) -> Element<Msg> {
        if page == "gallery" {
            return self.gallery();
        }
        let notes = self
            .notes
            .iter()
            .map(|(name, color)| (name.clone(), vec![name.clone(), color.clone()]));
        v_flex()
            .size_full()
            .gap(px(8.))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(button("add").label("Add…").primary().on_click(Msg::Add))
                    .child(
                        button("remove")
                            .label("Remove")
                            .danger()
                            .disabled(self.selected.is_empty())
                            .on_click(Msg::Remove),
                    )
                    .child(button("work").label("Work").on_click(Msg::Work)),
            )
            .child(
                div().flex_1().min_h_0().child(
                    table("notes")
                        .columns(["Name", "Color"])
                        .rows(notes)
                        .selectable()
                        .selected(self.selected.clone())
                        .on_select(Msg::Select)
                        .menu([MenuEntry::new("remove", "Remove")], |_, key| {
                            Msg::Trash(key)
                        })
                        .draggable(),
                ),
            )
            .child(
                text("Drag a note or files here")
                    .id("trash")
                    .p(px(8.))
                    .border(px(1.))
                    .on_drop(Msg::Trash)
                    .on_drop_files(Msg::Files),
            )
            .child(log("log", self.log.clone()).h(px(120.)))
    }

    fn dialog(&self) -> Option<Dialog<Msg>> {
        let draft = self.draft.as_ref()?;
        let body = v_flex()
            .gap(px(8.))
            .child(
                input("name")
                    .placeholder("Name")
                    .value(draft.name.clone())
                    .on_change(Msg::Name),
            )
            .child(
                select("color")
                    .options(["blue", "green", "red"])
                    .selected(draft.color.clone())
                    .on_change(Msg::Color),
            )
            .child(text(draft.error.clone()).text_color(rgb(0xd03030)));
        Some(Dialog::new("note", "New note", Msg::Cancel, body).ok("Save", Msg::Save))
    }
}

pub fn main() -> std::io::Result<()> {
    run(Demo::default())
}
