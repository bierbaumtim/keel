//! Messages as plugins and Keel of earlier versions sent them. Add the file of a
//! version when it is released; never change one. 1.0 to 1.2 are the numbers from
//! before the first release, which is 0.1 and has the messages of 1.2.

use keel_plugin_protocol::{FromPlugin, ToPlugin};

#[test]
fn earlier_versions_are_still_read() {
    let from_plugins = [
        include_str!("1.0-from-plugin.jsonl"),
        include_str!("1.1-from-plugin.jsonl"),
        include_str!("1.2-from-plugin.jsonl"),
    ];
    for line in from_plugins.into_iter().flat_map(str::lines) {
        let message: FromPlugin = serde_json::from_str(line).expect(line);
        assert_ne!(message, FromPlugin::Unknown, "{line}");
    }
    let to_plugin = [
        include_str!("1.0-to-plugin.jsonl"),
        include_str!("1.2-to-plugin.jsonl"),
    ];
    for line in to_plugin.into_iter().flat_map(str::lines) {
        let message: ToPlugin = serde_json::from_str(line).expect(line);
        assert_ne!(message, ToPlugin::Unknown, "{line}");
    }
}
