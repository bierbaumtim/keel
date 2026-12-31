//! A Keel plugin to start from: one page that keeps a list of names and counts
//! their letters on a thread. Replace the names with your own domain.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

use keel_plugin_sdk::*;

#[derive(Clone)]
pub enum Msg {
    Name(String),
    Add,
    Count,
    Counted(usize),
}

#[derive(Default)]
pub struct Starter {
    names: Vec<String>,
    /// What is typed; Keel reports it and draws what the view says.
    draft: String,
    letters: Option<usize>,
    worker: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
}

impl Starter {
    fn add(&mut self, cx: &mut Context<Msg>) {
        let name = self.draft.trim();
        // A name is also the key of its table row, so it is there once.
        if name.is_empty() || self.names.iter().any(|known| known == name) {
            return;
        }
        self.names.push(name.to_owned());
        self.draft.clear();
        cx.save(json!(self.names));
    }

    /// Work that may take long runs on a thread, so that the page stays usable.
    fn count(&mut self, cx: &mut Context<Msg>) {
        if self.worker.is_some() {
            return;
        }
        let (names, stop, proxy) = (self.names.clone(), self.stop.clone(), cx.proxy());
        self.worker = Some(thread::spawn(move || {
            let letters = names
                .iter()
                .take_while(|_| !stop.load(Ordering::Relaxed))
                .map(|name| name.chars().count())
                .sum();
            proxy.send(Msg::Counted(letters));
        }));
        cx.busy(1, Vec::new(), Some("Counting letters".into()));
    }
}

impl Plugin for Starter {
    type Msg = Msg;

    fn name(&self) -> String {
        "Starter".into()
    }

    fn pages(&self) -> Vec<Item> {
        vec![Item::new("items", "Names")]
    }

    /// The data may be from an older version or damaged: keep what can be read.
    fn load(&mut self, data: Value, _cx: &mut Context<Msg>) {
        self.names = data
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|name| name.as_str().map(str::to_owned))
            .collect();
    }

    fn update(&mut self, msg: Msg, cx: &mut Context<Msg>) {
        match msg {
            Msg::Name(name) => self.draft = name,
            Msg::Add => self.add(cx),
            Msg::Count => self.count(cx),
            Msg::Counted(letters) => {
                self.letters = Some(letters);
                self.worker = None;
                cx.busy(0, Vec::new(), None);
            }
        }
    }

    fn view(&self, _page: &str) -> Element<Msg> {
        let rows = self
            .names
            .iter()
            .map(|name| (name.clone(), vec![name.clone()]));
        v_flex()
            .size_full()
            .gap(px(8.))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        input("name")
                            .placeholder("Name")
                            .value(self.draft.clone())
                            .on_change(Msg::Name),
                    )
                    .child(button("add").label("Add").primary().on_click(Msg::Add))
                    .child(
                        button("count")
                            .label("Count letters")
                            .disabled(self.worker.is_some())
                            .on_click(Msg::Count),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(table("list").columns(["Name"]).rows(rows)),
            )
            .children(
                self.letters
                    .map(|letters| text(format!("{letters} letters"))),
            )
    }

    /// Keel is gone: stop the thread before the process ends.
    fn closed(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            // A panic of the worker has been printed to stderr already.
            let _ = worker.join();
        }
    }
}

fn main() -> std::io::Result<()> {
    run(Starter::default())
}
