//! The pages, sides and dialog a plugin has in the window.

use super::*;

/// OK and cancel belong to the dialog, not to one tree of it.
fn dialog_event(name: &str, dialog: String) -> ToPlugin {
    ToPlugin::Event {
        surface: DIALOG.into(),
        node: String::new(),
        name: name.into(),
        value: Value::Null,
        dialog,
        version: 0,
    }
}

impl Keel {
    pub(super) fn new_surface(id: &str, name: &str, cx: &mut Context<Self>) -> Shown {
        let surface = cx.new(|_| Surface::new(id.to_owned()));
        let (id, name) = (id.to_owned(), name.to_owned());
        let events = cx.subscribe(&surface, move |this, surface, event: &SurfaceEvent, cx| {
            let version = surface.read(cx).version;
            let dialog = if name == DIALOG {
                this.dialog_id(&id)
            } else {
                String::new()
            };
            this.plugin_send(
                &id,
                ToPlugin::Event {
                    surface: name.clone(),
                    node: event.node.clone(),
                    name: event.name.into(),
                    value: event.value.clone(),
                    dialog,
                    version,
                },
                cx,
            );
        });
        (surface, events)
    }

    /// The tab of a page was closed: the plugin stops drawing it.
    pub(in crate::view) fn hide_plugin_page(
        &mut self,
        id: &str,
        page: &str,
        cx: &mut Context<Self>,
    ) {
        let loaded = self.host.loaded.get_mut(id);
        if loaded.is_some_and(|loaded| loaded.surfaces.remove(page).is_some()) {
            self.plugin_send(id, ToPlugin::Hide { page: page.into() }, cx);
        }
    }

    /// The content of a plugin's tab.
    pub(in crate::view) fn plugin_page(
        &mut self,
        id: &str,
        page: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.plugin_surface(id, page, |loaded| loaded.has_page(page), cx) {
            Ok(surface) => div()
                .id("plugin-page")
                .size_full()
                .overflow_y_scroll()
                .p_2()
                .child(surface)
                .into_any_element(),
            Err(shown) => shown,
        }
    }

    /// A side the plugin adds to the overview, in the content panel.
    pub(in crate::view) fn plugin_side(
        &mut self,
        id: &str,
        side: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.plugin_surface(
            id,
            side,
            |loaded| loaded.overview.iter().any(|s| s.id == side),
            cx,
        ) {
            Ok(surface) => panel(cx)
                .size_full()
                .child(
                    div()
                        .id("plugin-side")
                        .size_full()
                        .overflow_y_scroll()
                        .child(surface),
                )
                .into_any_element(),
            Err(shown) => panel(cx).size_full().child(shown).into_any_element(),
        }
    }

    /// The surface of a page or side of a plugin, shown to it when it is new; or
    /// what to draw in its place while the plugin cannot draw it.
    pub(super) fn plugin_surface(
        &mut self,
        id: &str,
        page: &str,
        known: impl Fn(&Loaded) -> bool,
        cx: &mut Context<Self>,
    ) -> Result<Entity<Surface>, AnyElement> {
        let Some(loaded) = self.host.loaded.get_mut(id) else {
            return Err(match self.setup {
                Some(_) => nothing(Lucide::Plug, t!("plugin_off")).into_any_element(),
                None => waiting(t!("loading_env"), cx).into_any_element(),
            });
        };
        if loaded.process.is_none() {
            let error = loaded.error.clone().unwrap_or_default();
            let id = id.to_owned();
            return Err(v_flex()
                .size_full()
                .gap_2()
                .items_center()
                .justify_center()
                .child(error)
                .child(
                    Button::new("restart-plugin")
                        .label(t!("restart_plugin").to_string())
                        .on_click(cx.listener(move |this, _, _, cx| this.start_plugin(&id, cx))),
                )
                .into_any_element());
        }
        if !known(loaded) {
            // One that was shown is gone; another may still come.
            return Err(if loaded.surfaces.contains_key(page) {
                nothing(Lucide::Plug, t!("plugin_page_gone")).into_any_element()
            } else {
                waiting(t!("plugin_starting"), cx).into_any_element()
            });
        }
        if !loaded.surfaces.contains_key(page) {
            let shown = Self::new_surface(id, page, cx);
            if let Some(loaded) = self.host.loaded.get_mut(id) {
                loaded.surfaces.insert(page.to_owned(), shown);
            }
            self.plugin_send(id, ToPlugin::Show { page: page.into() }, cx);
        }
        self.host
            .loaded
            .get(id)
            .and_then(|loaded| loaded.surfaces.get(page))
            .map(|shown| shown.0.clone())
            .ok_or_else(|| waiting(t!("plugin_starting"), cx).into_any_element())
    }

    pub(in crate::view) fn plugin_dialogs(&self) -> impl Iterator<Item = &String> {
        self.host
            .loaded
            .iter()
            .filter(|(_, loaded)| loaded.dialog.is_some())
            .map(|(id, _)| id)
    }

    pub(in crate::view) fn plugin_dialog(
        &mut self,
        id: &str,
        dialog: Dialog,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let Some(shown) = self.host.loaded.get(id).and_then(|l| l.dialog.as_ref()) else {
            return dialog;
        };
        let (title, ok) = (shown.title.clone(), shown.ok.clone());
        let waiting = shown.waiting || shown.busy;
        let body = shown.surface.0.clone();
        let cancel = {
            let id = id.to_owned();
            move |this: &mut Self, cx: &mut Context<Self>| this.cancel_plugin_dialog(&id, cx)
        };
        let dismiss = cancel.clone();
        let mut actions = vec![action(
            dialog_button("plugin-cancel", t!("cancel").into(), false),
            false,
            move |this: &mut Self, _, cx| dismiss(this, cx),
            cx,
        )];
        if let Some(label) = ok {
            let id = id.to_owned();
            actions.push(action(
                dialog_button("plugin-ok", label, true).loading(waiting),
                waiting,
                move |this: &mut Self, _, cx| this.confirm_plugin_dialog(&id, cx),
                cx,
            ));
        }
        let body = div()
            .id("plugin-dialog")
            .max_h(px(480.))
            .overflow_y_scroll()
            .child(body);
        frame(dialog, title, body, actions, cancel, cx)
    }

    /// Closed here at once, so that a plugin that hangs cannot hold it open.
    pub(super) fn cancel_plugin_dialog(&mut self, id: &str, cx: &mut Context<Self>) {
        let dialog = self.dialog_id(id);
        if let Some(loaded) = self.host.loaded.get_mut(id) {
            loaded.dialog = None;
        }
        self.plugin_send(id, dialog_event("cancel", dialog), cx);
        cx.notify();
    }

    pub(super) fn confirm_plugin_dialog(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(dialog) = self.host.loaded.get_mut(id).and_then(|l| l.dialog.as_mut()) {
            dialog.waiting = true;
        }
        let shown = self.dialog_id(id);
        self.plugin_send(id, dialog_event("ok", shown), cx);
        cx.notify();
    }

    pub(super) fn dialog_id(&self, plugin: &str) -> String {
        let dialog = self.host.loaded.get(plugin).and_then(|l| l.dialog.as_ref());
        dialog.map_or_else(String::new, |dialog| dialog.id.clone())
    }
}
