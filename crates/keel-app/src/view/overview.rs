//! The overview tab: Git, and a side for each one a plugin adds, with a switch.

use gpui_kit::component::tab::{Tab as TabItem, TabBar};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use rust_i18n::t;

use super::Keel;
use crate::config::OverviewSide;

impl Keel {
    /// The index of the side shown among those there are, where 0 is Git. A
    /// choice whose plugin is not running shows Git and stays stored.
    pub(super) fn overview_selected(
        &self,
        sides: &[(String, keel_plugin_protocol::Item, String)],
    ) -> usize {
        let Some(chosen) = &self.config.overview_side else {
            return 0;
        };
        sides
            .iter()
            .position(|(plugin, side, _)| *plugin == chosen.plugin && side.id == chosen.id)
            .map_or(0, |at| at + 1)
    }

    /// Whether the repositories are what the overview shows, which is what its
    /// keys are for.
    pub(super) fn overview_shows_git(&self) -> bool {
        self.overview_selected(&self.plugin_sides()) == 0
    }

    fn show_side(&mut self, side: Option<OverviewSide>, cx: &mut Context<Self>) {
        if self.config.overview_side != side {
            self.config.overview_side = side;
            self.save();
            cx.notify();
        }
    }

    pub(super) fn overview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let sides = self.plugin_sides();
        if sides.is_empty() {
            return self.git_overview(cx);
        }
        let selected = self.overview_selected(&sides);
        let changed = self
            .rows
            .iter()
            .filter_map(|row| row.info())
            .filter(|info| {
                let status = &info.status;
                status.changed + status.untracked + status.conflicted > 0
            })
            .count();
        let choices: Vec<Option<OverviewSide>> = std::iter::once(None)
            .chain(sides.iter().map(|(plugin, side, _)| {
                Some(OverviewSide {
                    plugin: plugin.clone(),
                    id: side.id.clone(),
                })
            }))
            .collect();
        let mut switch = TabBar::new("overview-side")
            .segmented()
            .selected_index(selected)
            .on_click(cx.listener(move |this, index: &usize, _, cx| {
                this.show_side(choices.get(*index).cloned().flatten(), cx)
            }))
            .child(
                TabItem::new()
                    .cursor_pointer()
                    .label(t!("side_git", n = changed).to_string()),
            );
        for (_, _, label) in &sides {
            switch = switch.child(TabItem::new().cursor_pointer().label(label.clone()));
        }
        let body = match selected.checked_sub(1).and_then(|at| sides.get(at)) {
            Some((plugin, side, _)) => self.plugin_side(plugin, &side.id, cx),
            None => self.git_overview(cx),
        };
        v_flex()
            .size_full()
            .gap_2()
            .child(h_flex().child(switch))
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }
}
