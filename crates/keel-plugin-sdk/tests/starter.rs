//! The starter plugin of the skill, run as Keel runs it, so that it cannot go stale.

use std::io::{self, BufRead as _, BufReader, PipeReader, PipeWriter, Read as _, Write as _};
use std::thread::{self, JoinHandle};

use keel_plugin_sdk::{Value, json, run_on};

#[path = "../../keel-plugin-protocol/skills/writing-keel-plugins/starter/main.rs"]
#[allow(dead_code, reason = "its main is for the plugin's own repository")]
mod starter;

struct Keel {
    input: PipeWriter,
    output: BufReader<PipeReader>,
    plugin: JoinHandle<io::Result<()>>,
    /// The last `register` read, also while looking for something else.
    registered: Value,
}

#[allow(clippy::unwrap_used, reason = "helpers of the tests below")]
#[allow(clippy::indexing_slicing, reason = "a missing key of JSON is Null")]
impl Keel {
    fn start(data: Value) -> Self {
        Self::start_in("en", data)
    }

    fn start_in(language: &str, data: Value) -> Self {
        let (from_keel, input) = io::pipe().unwrap();
        let (output, to_keel) = io::pipe().unwrap();
        let plugin = thread::spawn(move || {
            run_on(
                starter::Starter::default(),
                BufReader::new(from_keel),
                to_keel,
            )
        });
        let mut keel = Self {
            input,
            output: BufReader::new(output),
            plugin,
            registered: Value::Null,
        };
        keel.send(json!({"type": "hello", "protocol": "0.1", "language": language}));
        let register = keel.next("register");
        assert_eq!(register["name"], "Starter");
        assert_eq!(register["pages"][0]["id"], "items");
        keel.send(json!({"type": "ready", "data": data}));
        keel.send(json!({"type": "show", "page": "items"}));
        keel
    }

    fn send(&mut self, message: Value) {
        writeln!(self.input, "{message}").unwrap();
    }

    fn event(&mut self, node: &str, name: &str, value: Value) {
        self.send(json!({
            "type": "event", "surface": "items", "node": node, "name": name, "value": value,
        }));
    }

    /// The next message of this kind.
    fn next(&mut self, kind: &str) -> Value {
        loop {
            let mut line = String::new();
            let read = self.output.read_line(&mut line).unwrap();
            assert_ne!(read, 0, "the plugin ended before sending {kind}");
            let message: Value = serde_json::from_str(&line).unwrap();
            if message["type"] == "register" {
                self.registered = message.clone();
            }
            if message["type"] == kind {
                return message;
            }
        }
    }

    fn quit(mut self) {
        drop(self.input);
        // What is left unread must not fill the pipe the plugin writes to.
        self.output.read_to_end(&mut Vec::new()).unwrap();
        self.plugin.join().unwrap().unwrap();
    }
}

#[test]
fn keeps_the_readable_names_and_refuses_blank_ones() {
    let mut keel = Keel::start(json!(["kept", 7]));
    let view = keel.next("view").to_string();
    assert!(view.contains("kept"), "{view}");

    keel.event("name", "on_change", json!("  "));
    keel.event("add", "on_click", Value::Null);
    keel.event("name", "on_change", json!(" new "));
    keel.event("add", "on_click", Value::Null);

    assert_eq!(keel.next("save")["data"], json!(["kept", "new"]));
    keel.quit();
}

#[test]
fn starts_with_data_of_another_shape() {
    let mut keel = Keel::start(json!({"names": "kept"}));
    keel.next("view");
    keel.quit();
}

#[test]
fn runs_the_work_once_at_a_time() {
    let mut keel = Keel::start(json!(["one", "two"]));
    keel.event("count", "on_click", Value::Null);
    keel.event("count", "on_click", Value::Null);

    assert_eq!(keel.next("busy")["count"], 1);
    assert_eq!(keel.next("busy")["count"], 0);
    keel.quit();
}

#[test]
fn shows_no_count_of_names_that_changed_since() {
    let mut keel = Keel::start(json!(["one", "two"]));
    keel.next("view");
    keel.event("count", "on_click", Value::Null);
    keel.event("name", "on_change", json!("three"));
    keel.event("add", "on_click", Value::Null);
    while keel.next("busy")["count"] != 0 {}

    keel.send(json!({"type": "show", "page": "items"}));
    let view = keel.next("view").to_string();
    assert!(
        !view.contains("6 letters") && !view.contains("11 letters"),
        "{view}"
    );
    keel.quit();
}

#[test]
fn speaks_the_language_of_keel() {
    let mut keel = Keel::start_in("de", json!([]));
    keel.event("count", "on_click", Value::Null);
    assert_eq!(keel.next("busy")["message"], "Buchstaben werden gezählt");
    assert_eq!(keel.registered["pages"][0]["title"], "Namen");
    keel.quit();
}
