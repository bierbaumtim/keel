//! Messages as plugins and Keel of earlier versions sent them. Add the pair of
//! files of a version when it is released; never change one. Below 1.0 each
//! minor version stands alone, so those of an older one are removed.

use keel_plugin_protocol::{FromPlugin, ToPlugin};

#[test]
fn earlier_versions_are_still_read() {
    for line in include_str!("0.2-from-plugin.jsonl").lines() {
        let message: FromPlugin = serde_json::from_str(line).expect(line);
        assert_ne!(message, FromPlugin::Unknown, "{line}");
    }
    for line in include_str!("0.2-to-plugin.jsonl").lines() {
        let message: ToPlugin = serde_json::from_str(line).expect(line);
        assert_ne!(message, ToPlugin::Unknown, "{line}");
    }
}
