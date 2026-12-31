//! Writing a plugin for Keel: keep state, describe it as a tree of elements,
//! and change it when a message of yours comes back.
//!
//! Everything on stdout belongs to the protocol; write logs to stderr.

mod element;
mod runtime;
mod style;

pub use element::*;
pub use keel_plugin_protocol::{
    Command, Content, Entry, Field, FieldKind, ItemAction, Level, Mark, MenuEntry, Page, Section,
    SectionContent, Task, Tone,
};
pub use runtime::{Context, Dialog, Plugin, Proxy, run, run_on};
pub use serde_json::{Value, json};
pub use style::{Color, Length, StyleOf, Styled, px, relative, rems, rgb, rgba};
