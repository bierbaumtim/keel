//! The plugins the user added: adding, removing and their page in the settings.

use super::*;

impl Keel {
    /// Adds a plugin that Keel built, in place of its older version if there is
    /// one: that keeps the id, and with it the data and the open tabs.
    pub(in crate::view) fn add_built_plugin(
        &mut self,
        program: PathBuf,
        source: PluginSource,
        cx: &mut Context<Self>,
    ) {
        let Some((entry, same_source)) = self.config.replaced_by(&program, &source) else {
            return self.add_plugins(vec![program], Some(source), cx);
        };
        let id = entry.id.clone();
        if same_source || entry.secrets.is_empty() {
            return self.replace_plugin(&id, program, source, cx);
        }
        // Another program of the same name does not inherit the secrets.
        let replaced = id.clone();
        self.forget_secrets(&id, cx, move |this, cx| {
            if let Some(entry) = this.config.plugins.iter_mut().find(|p| p.id == replaced) {
                entry.secrets.clear();
            }
            this.replace_plugin(&replaced, program, source, cx);
        });
    }

    pub(super) fn replace_plugin(
        &mut self,
        id: &str,
        program: PathBuf,
        source: PluginSource,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.config.plugins.iter_mut().find(|p| p.id == id) else {
            return;
        };
        entry.program = program;
        entry.source = Some(source);
        let enabled = entry.enabled;
        self.host.updates.remove(id);
        self.save();
        if enabled {
            self.start_plugin(id, cx);
        }
    }

    pub(super) fn add_plugins(
        &mut self,
        programs: Vec<PathBuf>,
        source: Option<PluginSource>,
        cx: &mut Context<Self>,
    ) {
        for program in programs {
            if self.config.plugins.iter().any(|p| p.program == program) {
                continue;
            }
            // A program added again gets its old id, and with it its data.
            let id = plugin::new_id(&program, |id| {
                self.config.plugins.iter().any(|p| p.id == id)
            });
            self.config.plugins.push(PluginEntry {
                id: id.clone(),
                program,
                enabled: true,
                secrets: Vec::new(),
                source: source.clone(),
            });
            self.save();
            self.start_plugin(&id, cx);
        }
    }

    pub(super) fn pick_plugin(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return Ok(());
            };
            this.update(cx, |this, cx| this.add_plugins(paths, None, cx))
        })
        .detach();
    }

    pub(super) fn enable_plugin(&mut self, id: &str, enabled: bool, cx: &mut Context<Self>) {
        if let Some(entry) = self.config.plugins.iter_mut().find(|p| p.id == id) {
            entry.enabled = enabled;
        }
        self.save();
        if enabled {
            self.start_plugin(id, cx);
        } else {
            self.stop_plugin(id, cx);
        }
    }

    /// Takes it out of the list and deletes its secrets; neither the program nor
    /// its data is deleted. It stays listed while that runs.
    pub(super) fn remove_plugin(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(at) = self
            .tabs
            .iter()
            .position(|tab| matches!(tab, Tab::Plugin { plugin, .. } if plugin == id))
        {
            self.close_tab(at, window, cx);
        }
        let removed = id.to_owned();
        self.forget_secrets(id, cx, move |this, _| {
            this.config.plugins.retain(|p| p.id != removed);
            this.save();
        });
        cx.notify();
    }

    pub(super) fn plugin_item(
        entry: &PluginEntry,
        status: String,
        update: Option<&String>,
        cx: &mut Context<Self>,
    ) -> SettingItem {
        let keel = cx.weak_entity();
        let (id, enabled) = (entry.id.clone(), entry.enabled);
        let control = SettingField::render(move |_, _, _| {
            let button = |name: &'static str, label: String| {
                Button::new(SharedString::from(format!("{name} {id}")))
                    .small()
                    .label(label)
            };
            let (toggle, restart, remove) = (keel.clone(), keel.clone(), keel.clone());
            let (of_toggle, of_restart, of_remove) = (id.clone(), id.clone(), id.clone());
            h_flex()
                .gap_2()
                .child(
                    Switch::new(SharedString::from(format!("enabled {id}")))
                        .checked(enabled)
                        .on_click(move |on: &bool, _, cx| {
                            let on = *on;
                            let _ = toggle
                                .update(cx, |this, cx| this.enable_plugin(&of_toggle, on, cx));
                        }),
                )
                .child(
                    button("restart", t!("restart_plugin").into())
                        .disabled(!enabled)
                        .on_click(move |_, _, cx| {
                            let _ =
                                restart.update(cx, |this, cx| this.start_plugin(&of_restart, cx));
                        }),
                )
                .child(
                    button("remove", t!("remove").into()).on_click(move |_, window, cx| {
                        let _ = remove
                            .update(cx, |this, cx| this.remove_plugin(&of_remove, window, cx));
                    }),
                )
        });
        let title = Path::new(&entry.program)
            .file_name()
            .map_or_else(|| entry.id.clone(), |n| n.to_string_lossy().into_owned());
        let from = entry.source.as_ref().map_or_else(String::new, |source| {
            let name = source
                .name
                .as_deref()
                .map_or_else(String::new, |n| format!("{n} "));
            let update = update.map_or_else(String::new, |tag| {
                format!(
                    "{}\n",
                    t!("plugin_update", plugin = entry.id.clone(), tag = tag)
                )
            });
            format!("{update}{name}{} @ {}\n", source.url, source.tag)
        });
        SettingItem::new(title, control)
            .description(format!("{from}{}\n{status}", entry.program.display()))
    }

    pub(in crate::view) fn plugin_settings(&self, cx: &mut Context<Self>) -> SettingPage {
        let entries = self.config.plugins.clone();
        let mut items: Vec<SettingItem> = entries
            .iter()
            .map(|entry| {
                let status = match self.host.loaded.get(&entry.id) {
                    Some(Loaded {
                        error: Some(error), ..
                    }) => error.clone(),
                    Some(loaded) if !loaded.name.is_empty() => {
                        t!("plugin_running", name = loaded.name).into()
                    }
                    Some(_) => t!("plugin_starting").into(),
                    None => t!("plugin_stopped").into(),
                };
                Self::plugin_item(entry, status, self.host.updates.get(&entry.id), cx)
            })
            .collect();
        let keel = cx.weak_entity();
        let add = SettingField::render(move |_, _, _| {
            let keel = keel.clone();
            Button::new("add-plugin")
                .small()
                .label(t!("add_plugin").to_string())
                .on_click(move |_, _, cx| {
                    let _ = keel.update(cx, |this, cx| this.pick_plugin(cx));
                })
        });
        let keel = cx.weak_entity();
        let from_git = SettingField::render(move |_, _, _| {
            let keel = keel.clone();
            Button::new("add-plugin-git")
                .small()
                .label(t!("add_plugin_git").to_string())
                .on_click(move |_, window, cx| {
                    let _ = keel.update(cx, |this, cx| this.open_plugin_install(window, cx));
                })
        });
        items.push(SettingItem::new(t!("add_plugin_git").to_string(), from_git));
        items.push(
            SettingItem::new(t!("plugins").to_string(), add)
                .description(t!("plugin_trust").to_string()),
        );
        SettingPage::new(t!("plugins").to_string()).group(SettingGroup::new().items(items))
    }
}
