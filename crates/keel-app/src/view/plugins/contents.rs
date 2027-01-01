//! What a plugin registered, filled with what its updates brought.

use std::collections::{BTreeMap, HashSet};

use gpui_kit::App;
use keel_plugin_protocol::{Command, Content, MAX_TEXT, Tone as Mark};

use super::{Loaded, menus};
use crate::view::style::Tone;

/// More of one kind than this is cut off: each is drawn, and looked up among
/// the others, on the thread of the window.
pub(super) const MAX_LISTED: usize = 1000;

/// How many ids taken twice are reported at once.
const MAX_CLASHES: usize = 8;

/// Whether something had to be cut off.
pub(super) fn cut<T>(list: &mut Vec<T>) -> bool {
    let long = list.len() > MAX_LISTED;
    list.truncate(MAX_LISTED);
    long
}

/// Cuts a text to what is shown; `true` if it was longer.
pub(super) fn shorten(text: &mut String) -> bool {
    let end = text.char_indices().nth(MAX_TEXT).map(|(at, _)| at);
    if let Some(end) = end {
        text.truncate(end);
        // Else what was sent stays in memory.
        text.shrink_to_fit();
    }
    end.is_some()
}

/// Cuts the texts of the entries and marks of an update.
pub(super) fn shorten_content(content: &mut Content) -> bool {
    let mut long = false;
    let entries = content.sections.values_mut().flat_map(|s| &mut s.entries);
    for entry in entries {
        long |= shorten(&mut entry.title);
        long |= entry.detail.as_mut().is_some_and(shorten);
    }
    for mark in content.marks.values_mut() {
        long |= mark.detail.as_mut().is_some_and(shorten);
    }
    long
}

/// The same for all of an update.
pub(super) fn cut_content(content: &mut Content) -> bool {
    fn cut_keys<T>(map: &mut BTreeMap<String, T>) -> bool {
        let long = map.len() > MAX_LISTED;
        if let Some(first_too_many) = map.keys().nth(MAX_LISTED).cloned() {
            map.split_off(&first_too_many);
        }
        long
    }
    let mut long = cut_keys(&mut content.sections);
    long |= cut_keys(&mut content.marks);
    long |= cut_keys(&mut content.settings);
    for section in content.sections.values_mut() {
        long |= cut(&mut section.entries);
    }
    if let Some(commands) = &mut content.commands {
        long |= cut(commands);
    }
    long
}

/// What an update leaves to do.
pub(super) struct Applied {
    /// The pages or commands the menus list have changed.
    pub menus: bool,
    /// Ids it updated without having registered them.
    pub undeclared: Vec<String>,
    /// Entries of the sidebar were cut off.
    pub cut: bool,
    /// Ids of entries left out: each is that of another page.
    pub clashing: Vec<String>,
}

impl Loaded {
    /// Keys Keel or a text field uses are not given away; each is reported once.
    pub(super) fn drop_unusable(&mut self, commands: &mut [Command], cx: &App) -> Vec<String> {
        let mut unusable = Vec::new();
        for command in commands {
            let Some(keys) = command.shortcut.clone() else {
                continue;
            };
            if let Some(text) = menus::unusable(&keys, cx) {
                command.shortcut = None;
                if self.refused.len() < 64 && !self.refused.contains(&keys) {
                    self.refused.push(keys);
                    unusable.push(text);
                }
            }
        }
        unusable
    }

    /// Keeps an update until it is shown; what is newer replaces what is older.
    pub(super) fn hold(&mut self, content: Content) {
        let Content {
            sections,
            marks,
            settings,
            commands,
        } = content;
        self.held.sections.extend(sections);
        self.held.marks.extend(marks);
        self.held.settings.extend(settings);
        self.held.commands = commands.or(self.held.commands.take());
    }

    pub(super) fn apply(&mut self, content: Content) -> Applied {
        let listed = |loaded: &Loaded| -> Vec<(String, String)> {
            let owned = |(id, title): (&str, &str)| (id.to_owned(), title.to_owned());
            loaded.titles().map(owned).collect()
        };
        let before = listed(self);
        let mut undeclared = Vec::new();
        let mut cut = false;
        let mut clashing = Vec::new();
        for (id, mut section) in content.sections {
            if self.sections.iter().any(|declared| declared.id == id) {
                // A fixed page or side keeps its id to itself.
                let mut taken: HashSet<String> = self
                    .content
                    .sections
                    .iter()
                    .filter(|(other, _)| **other != id)
                    .flat_map(|(_, content)| &content.entries)
                    .map(|entry| entry.id.clone())
                    .collect();
                section.entries.retain(|entry| {
                    let free = !self.is_fixed(&entry.id) && taken.insert(entry.id.clone());
                    // One report of each, and no more than can be shown.
                    if !free && clashing.len() < MAX_CLASHES && !clashing.contains(&entry.id) {
                        clashing.push(entry.id.clone());
                    }
                    free
                });
                // All sections share the room for entries.
                let others: usize = self
                    .content
                    .sections
                    .iter()
                    .filter(|(other, _)| **other != id)
                    .map(|(_, content)| content.entries.len())
                    .sum();
                let room = MAX_LISTED.saturating_sub(others);
                cut |= section.entries.len() > room;
                section.entries.truncate(room);
                self.content.sections.insert(id, section);
            } else {
                undeclared.push(id);
            }
        }
        for (id, mark) in content.marks {
            if self.is_fixed(&id) {
                self.content.marks.insert(id, mark);
            } else {
                undeclared.push(id);
            }
        }
        for (id, value) in content.settings {
            if self.settings.iter().any(|field| field.id == id) {
                self.content.settings.insert(id, value);
            } else {
                undeclared.push(id);
            }
        }
        let mut menus = false;
        if let Some(commands) = content.commands {
            menus = self.content.commands.as_ref() != Some(&commands);
            self.content.commands = Some(commands);
        }
        Applied {
            menus: menus || before != listed(self),
            undeclared,
            cut,
            clashing,
        }
    }

    fn is_fixed(&self, id: &str) -> bool {
        self.pages.iter().chain(&self.overview).any(|p| p.id == id)
    }

    /// The id and title of each page: the fixed ones, then the entries.
    pub(super) fn titles(&self) -> impl Iterator<Item = (&str, &str)> {
        let fixed = self.pages.iter().map(|page| (&*page.id, &*page.title));
        let entries = self
            .sections
            .iter()
            .filter_map(|section| self.content.sections.get(&section.id))
            .flat_map(|content| &content.entries)
            .map(|entry| (&*entry.id, &*entry.title));
        fixed.chain(entries)
    }

    pub(super) fn has_page(&self, page: &str) -> bool {
        self.titles().any(|(id, _)| id == page)
    }

    pub(super) fn all_commands(&self) -> impl Iterator<Item = &Command> {
        let changing = self.content.commands.iter().flatten();
        self.commands.iter().chain(changing)
    }

    pub(super) fn tone(&self, page: &str) -> Option<Tone> {
        let entry = self
            .content
            .sections
            .values()
            .flat_map(|section| &section.entries)
            .find(|entry| entry.id == page);
        let mark = match entry {
            Some(entry) => entry.tone,
            None => self.content.marks.get(page)?.tone,
        };
        Some(match mark? {
            Mark::Good => Tone::Good,
            Mark::Warn => Tone::Warn,
            Mark::Bad => Tone::Bad,
            Mark::Info => Tone::Info,
        })
    }
}
