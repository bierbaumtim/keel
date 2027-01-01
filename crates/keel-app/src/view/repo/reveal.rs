//! Secret values are masked in what the views are given until the file on
//! display is revealed.

use std::path::{Path, PathBuf};

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::diff::DiffFile;
use gpui_kit::*;
use rust_i18n::t;

use super::{Content, Rendered, RepoView, preview};
use crate::redact::{self, Rule};
use crate::view::style::{Lucide, toggle};

/// The files of a patch as the diff is to show them.
pub(super) fn diff_files(patch: &[u8], masked: Option<Rule>) -> Result<Vec<DiffFile>, String> {
    let patch = String::from_utf8_lossy(patch);
    let parsed = match masked {
        Some(rule) => DiffFile::parse(&redact::patch(rule, &patch)),
        None => DiffFile::parse(&patch),
    };
    parsed.map_err(|error| error.to_string())
}

impl RepoView {
    /// The file the viewer is showing.
    fn viewed_path(&self) -> Option<PathBuf> {
        if self.dialogs.merge.is_some() {
            return self.merge_path();
        }
        self.dialogs
            .inspect
            .as_ref()
            .map(|inspect| inspect.path.clone())
            .or_else(|| self.shown.selected.as_ref().map(|(path, _)| path.clone()))
            .or_else(|| self.history.shown_path())
            .or_else(|| self.file.clone())
    }

    /// The rule for what is shown, revealed or not. The patch also names the
    /// old path of a renamed file.
    fn rule(&self, patch: Option<&[u8]>) -> Option<Rule> {
        let path = self.viewed_path();
        path.and_then(|path| redact::rule(&path, &self.prefs.redact))
            .or_else(|| redact::patch_rule(patch?, &self.prefs.redact))
    }

    fn is_revealed(&self, path: &Path) -> bool {
        self.shown.revealed.as_deref() == Some(path)
    }

    /// How what is shown has to be masked now.
    pub(super) fn masked(&self, patch: Option<&[u8]>) -> Option<Rule> {
        let revealed = self
            .viewed_path()
            .is_some_and(|path| self.is_revealed(&path));
        self.rule(patch).filter(|_| !revealed)
    }

    /// The same for the diff or file already on screen.
    pub(super) fn hidden(&self) -> Option<Rule> {
        self.masked(self.shown.text.as_ref().map(|text| text.patch.as_slice()))
    }

    /// The same for the file chosen in the explorer.
    pub(super) fn hidden_file(&self, path: &Path) -> Option<Rule> {
        redact::rule(path, &self.prefs.redact).filter(|_| !self.is_revealed(path))
    }

    /// Both versions of a file that can be rendered, unless values are hidden.
    pub(super) fn preview(
        &self,
        masked: Option<Rule>,
        cx: &mut Context<Self>,
    ) -> Option<preview::Preview> {
        match &self.shown.content {
            Some(Content::Text(_, Some(Rendered::Markdown(sides)))) if masked.is_none() => {
                Some(preview::Preview::new(sides, cx))
            }
            _ => None,
        }
    }

    /// Ends revealing once another file is shown, and brings the diff on screen
    /// in line with it.
    pub(super) fn sync_redaction(&mut self, cx: &mut Context<Self>) {
        if self.shown.revealed.is_some() && self.shown.revealed != self.viewed_path() {
            self.shown.revealed = None;
        }
        self.sync_conflict_redaction(cx);
        let masked = self.hidden();
        let Some(patch) = self
            .shown
            .text
            .as_ref()
            .filter(|text| text.masked != masked)
            .map(|text| text.patch.clone())
        else {
            return;
        };
        let preview = self.preview(masked, cx);
        // It was parsed before, and masking changes no line.
        if let (Some(text), Ok(files)) = (&mut self.shown.text, diff_files(&patch, masked)) {
            text.state
                .update(cx, |state, cx| state.set_files(files, cx));
            text.masked = masked;
            text.preview = preview;
        }
    }

    /// The button that shows the hidden values, on files that have any.
    pub(super) fn reveal_toggle(&self, cx: &Context<Self>) -> Option<Button> {
        self.rule(self.shown.text.as_ref().map(|text| text.patch.as_slice()))?;
        let path = self.viewed_path()?;
        let on = self.is_revealed(&path);
        let button = toggle("reveal", Lucide::Eye, t!("reveal_values").into(), on);
        Some(button.xsmall().on_click(cx.listener(move |this, _, _, cx| {
            this.shown.revealed = (!on).then(|| path.clone());
            this.sync_redaction(cx);
            cx.notify();
        })))
    }
}
