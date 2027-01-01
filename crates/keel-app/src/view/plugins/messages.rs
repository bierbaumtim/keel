//! What a plugin says, and what Keel does about it.

use super::*;

fn draw(
    surface: &Entity<Surface>,
    version: u64,
    tree: Node,
    cx: &mut App,
) -> Result<(), TreeError> {
    surface.update(cx, |surface, cx| {
        surface.version = version;
        surface.set_tree(tree, cx)
    })
}

/// The first element of a tree with a style that cannot be read.
fn unreadable_style(node: &Node) -> Option<&str> {
    let readable = |map: &Map<String, Value>| {
        map.is_empty()
            || serde_json::from_value::<StyleRefinement>(Value::Object(map.clone())).is_ok()
    };
    if [&node.style, &node.hover, &node.active]
        .into_iter()
        .all(readable)
    {
        node.children.iter().find_map(unreadable_style)
    } else {
        Some(&node.id)
    }
}

/// The first element with a list that is longer than is shown.
fn cut_items(node: &Node) -> Option<&str> {
    fn long(list: &Value) -> bool {
        list.as_array().is_some_and(|list| {
            list.len() > MAX_ITEMS || list.iter().any(|item| long(&item["children"]))
        })
    }
    let lists = ["items", "questions"];
    if lists
        .iter()
        .any(|name| node.props.get(*name).is_some_and(long))
    {
        Some(&node.id)
    } else {
        node.children.iter().find_map(cut_items)
    }
}

fn too_many() -> String {
    format!("at most {MAX_LISTED} of each are kept")
}

fn too_wordy() -> String {
    format!("only the first {MAX_TEXT} characters of a text are shown")
}

impl Keel {
    /// Tells a plugin that what it asked for was not done, for its author.
    pub(super) fn reject(
        &mut self,
        id: &str,
        what: &str,
        reason: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(loaded) = self.host.loaded.get_mut(id) else {
            return;
        };
        if within(&mut loaded.rejected, REJECTIONS) {
            let message = ToPlugin::Rejected {
                what: what.to_owned(),
                reason: reason.into(),
            };
            self.plugin_send(id, message, cx);
        }
    }

    /// The parts of a tree that will not show as meant.
    /// A surface shows why it took no tree; the plugin is told too.
    pub(super) fn reject_tree(
        &mut self,
        id: &str,
        taken: Result<(), TreeError>,
        cx: &mut Context<Self>,
    ) {
        let reason = match taken {
            Ok(()) => return,
            Err(TreeError::TooDeep) => format!("more than {MAX_DEPTH} levels"),
            Err(_) => format!("more than {MAX_NODES} elements"),
        };
        self.reject(id, "view", reason, cx);
    }

    pub(super) fn check_trees<'a>(
        &mut self,
        id: &str,
        trees: impl Iterator<Item = &'a Node> + Clone,
        cx: &mut Context<Self>,
    ) {
        if let Some(node) = trees.clone().find_map(cut_items) {
            let reason = format!("only {MAX_ITEMS} items of \"{node}\" are shown");
            self.reject(id, "items", reason, cx);
        }
        let mut trees = trees;
        if let Some(node) = trees.find_map(unreadable_style) {
            let reason = format!("a style of \"{node}\" cannot be read");
            self.reject(id, "style", reason, cx);
        }
    }

    /// Draws what a plugin's updates brought, and holds back what follows for a
    /// while.
    pub(super) fn show_content(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(loaded) = self.host.loaded.get_mut(id) else {
            return;
        };
        let mut content = std::mem::take(&mut loaded.held);
        if content == Content::default() {
            loaded.showing = None;
            return;
        }
        let unusable = match &mut content.commands {
            Some(commands) => loaded.drop_unusable(commands, cx),
            None => Vec::new(),
        };
        let shown = loaded.apply(content);
        // Said once: a long list stays long with every update.
        let long = loaded.titles().count() > MAX_SIDEBAR
            && !std::mem::replace(&mut loaded.told_of_sidebar, true);
        let waited = id.to_owned();
        loaded.showing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SHOW_EVERY).await;
            this.update(cx, |this, cx| this.show_content(&waited, cx))
                .ok();
        }));
        if shown.cut {
            self.reject(id, "update", too_many(), cx);
        }
        if long {
            let reason = format!(
                "the sidebar shows {MAX_SIDEBAR} pages of a plugin; \
                 list the others on a page of it"
            );
            self.reject(id, "sidebar", reason, cx);
        }
        for entry in shown.clashing {
            let reason = format!("the id \"{entry}\" is taken");
            self.reject(id, "update", reason, cx);
        }
        for name in shown.undeclared {
            self.reject(id, "update", format!("\"{name}\" was not registered"), cx);
        }
        for text in unusable {
            self.plugin_error(id, text);
        }
        if shown.menus {
            self.set_menus(cx);
        }
        cx.notify();
    }

    pub(super) fn plugin_output(&mut self, id: &str, output: Output, cx: &mut Context<Self>) {
        let Some(loaded) = self.host.loaded.get_mut(id) else {
            return;
        };
        // Stopped by Keel, which has said why.
        if loaded.process.is_none() {
            return;
        }
        match output {
            Output::Unreadable => {
                loaded.error = Some(t!("plugin_unreadable").into());
            }
            Output::Broken => self.fail(id, t!("plugin_broken").into(), cx),
            Output::Exited(complaints) => {
                self.flush_save(id);
                self.fail(id, t!("plugin_exited", output = complaints).into(), cx);
            }
            Output::Message(message, _permit) => {
                // One bad line does not stay on a plugin that goes on working.
                if loaded.error.as_deref() == Some(&*t!("plugin_unreadable")) {
                    loaded.error = None;
                }
                self.plugin_message(id, message, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn plugin_message(&mut self, id: &str, message: FromPlugin, cx: &mut Context<Self>) {
        let Some(loaded) = self.host.loaded.get_mut(id) else {
            return;
        };
        let registered = matches!(message, FromPlugin::Register { .. });
        // One register, another after a change of language, and nothing before
        // the first.
        let wanted = loaded.name.is_empty() || loaded.may_register > 0;
        if (registered && !wanted) || (!registered && loaded.name.is_empty()) {
            return;
        }
        match &message {
            FromPlugin::View { tree, .. } => self.check_trees(id, std::iter::once(tree), cx),
            FromPlugin::Patch { patches, .. } => {
                let nodes = patches.iter().map(|patch| match patch {
                    Patch::Update { node } | Patch::Replace { node, .. } => node,
                });
                self.check_trees(id, nodes, cx);
            }
            _ => {}
        }
        let Some(loaded) = self.host.loaded.get_mut(id) else {
            return;
        };
        match message {
            register @ FromPlugin::Register { .. } => self.register_plugin(id, register, cx),
            FromPlugin::Update(mut content) => {
                let too_long = cut_content(&mut content);
                let wordy = shorten_content(&mut content);
                loaded.hold(content);
                if loaded.showing.is_none() {
                    self.show_content(id, cx);
                }
                if too_long {
                    self.reject(id, "update", too_many(), cx);
                }
                if wordy {
                    self.reject(id, "update", too_wordy(), cx);
                }
            }
            view @ FromPlugin::View { .. } => self.show_tree(id, view, cx),
            FromPlugin::Patch {
                surface,
                patches,
                version,
            } => self.patch_tree(id, surface, patches, version, cx),
            FromPlugin::Task(task) => self.list_task(id, task, cx),
            FromPlugin::TaskDone { id: done } => {
                loaded.tasks.done(&done);
            }
            FromPlugin::Secret {
                request,
                op,
                key,
                keys,
                value,
            } => {
                let asked = Asked {
                    request,
                    op,
                    key,
                    keys,
                    value,
                };
                self.plugin_secret(id, asked, cx);
            }
            FromPlugin::CloseDialog { id: closed } => {
                loaded.dialog.take_if(|dialog| dialog.id == closed);
            }
            FromPlugin::DialogAnswered { id: answered } => {
                if let Some(dialog) = &mut loaded.dialog
                    && dialog.id == answered
                {
                    dialog.waiting = false;
                }
            }
            // Ids are each surface's own, so the plugin names the surface.
            FromPlugin::SetValue {
                surface,
                node,
                value,
            } => {
                if let Some(shown) = loaded.surface(&surface) {
                    shown.update(cx, |shown, cx| shown.set_value(node, value, cx));
                }
            }
            FromPlugin::Save { data } => {
                // Only the newest is written, when the pause is over.
                loaded.pending_save = Some(data);
                if loaded.saver.is_none() {
                    let id = id.to_owned();
                    loaded.saver = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(SAVE_EVERY).await;
                        this.update(cx, |this, _| this.flush_save(&id)).ok();
                    }));
                }
            }
            FromPlugin::Notify { level, text } => self.toast(id, level, text, cx),
            FromPlugin::OpenPage { page } => self.open_plugin_page(id, page, cx),
            FromPlugin::Busy {
                count,
                paths,
                message,
            } => {
                loaded.busy = count;
                loaded.busy_message = message.filter(|text| !text.is_empty());
                loaded.busy_paths = paths.into_iter().map(PathBuf::from).collect();
                if let Some(process) = &mut loaded.process {
                    process.set_busy(count > 0);
                }
                cx.notify();
            }
            FromPlugin::OpenUrl { url } => self.open_plugin_url(id, url, cx),
            FromPlugin::Copy { text } => {
                if text.len() <= MAX_COPY {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                } else {
                    self.reject(id, "copy", format!("more than {MAX_COPY} bytes"), cx);
                }
            }
            FromPlugin::PickFolder { id: pick } => self.pick_plugin_folder(id, pick, cx),
            FromPlugin::OpenRepo { path } => self.open_plugin_repo(id, path, cx),
            FromPlugin::Unknown => {}
        }
    }

    /// Asks a plugin for the whole tree of a surface again, at once or when
    /// the last time is long enough ago.
    pub(super) fn resync(&mut self, id: &str, surface: String, cx: &mut Context<Self>) {
        let Some(loaded) = self.host.loaded.get_mut(id) else {
            return;
        };
        if loaded.resyncing.contains_key(&surface) {
            return;
        }
        let now = Instant::now();
        let wait = loaded
            .resynced
            .get(&surface)
            .map_or(Duration::ZERO, |last| {
                RESYNC_EVERY.saturating_sub(now.duration_since(*last))
            });
        if wait.is_zero() {
            loaded.resynced.insert(surface.clone(), now);
            return self.plugin_send(id, ToPlugin::Show { page: surface }, cx);
        }
        let (plugin, page) = (id.to_owned(), surface.clone());
        let later = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                let Some(loaded) = this.host.loaded.get_mut(&plugin) else {
                    return;
                };
                loaded.resyncing.remove(&page);
                // A page closed meanwhile is not to be drawn again.
                if loaded.surface(&page).is_some() {
                    loaded.resynced.insert(page.clone(), Instant::now());
                    this.plugin_send(&plugin, ToPlugin::Show { page }, cx);
                }
            })
            .ok();
        });
        loaded.resyncing.insert(surface, later);
    }

    /// Shows progress that came too soon once its time has come.
    pub(super) fn release_tasks_later(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(loaded) = self.host.loaded.get_mut(id) else {
            return;
        };
        if loaded.releasing.is_some() {
            return;
        }
        let plugin = id.to_owned();
        loaded.releasing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PROGRESS_EVERY).await;
            this.update(cx, |this, cx| {
                if let Some(loaded) = this.host.loaded.get_mut(&plugin) {
                    loaded.releasing = None;
                    loaded.tasks.release(Instant::now());
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    pub(super) fn register_plugin(
        &mut self,
        id: &str,
        message: FromPlugin,
        cx: &mut Context<Self>,
    ) {
        let FromPlugin::Register {
            protocol,
            name,
            mut sections,
            mut pages,
            mut overview,
            mut settings,
            mut commands,
            ..
        } = message
        else {
            return;
        };
        let Some(loaded) = self.host.loaded.get_mut(id) else {
            return;
        };
        if !compatible(&protocol) {
            let text = t!("plugin_version", theirs = protocol, ours = VERSION);
            return self.fail(id, text.into(), cx);
        }
        let too_long = [
            cut(&mut sections),
            cut(&mut pages),
            cut(&mut overview),
            cut(&mut settings),
            cut(&mut commands),
        ];
        let first = loaded.name.is_empty();
        if !first {
            loaded.may_register = loaded.may_register.saturating_sub(1);
        }
        loaded.name = if name.is_empty() { id.to_owned() } else { name };
        let unusable = loaded.drop_unusable(&mut commands, cx);
        loaded.commands = commands;
        // A side shares its id with no page: both are surfaces of the plugin.
        let offered = overview.len() + settings.len();
        loaded.overview = overview
            .into_iter()
            .filter(|side| !pages.iter().any(|page| page.id == side.id))
            .collect();
        loaded.sections = sections;
        loaded.pages = pages;
        loaded.settings = settings
            .into_iter()
            .filter(|field| field.kind != FieldKind::Unknown)
            .collect();
        let left_out = offered - loaded.overview.len() - loaded.settings.len();
        if !first {
            // Their placeholders are in the language left.
            self.host.inputs.retain(|(plugin, _), _| plugin != id);
        } else {
            let data = match &self.config_path {
                Some(config) => plugin::load_data(config, id),
                None => Ok(Value::Null),
            };
            match data {
                Ok(data) => {
                    if let Some(process) = &loaded.process {
                        process.send(ToPlugin::Ready { data });
                    }
                }
                // Going on would replace the data with none.
                Err(error) => {
                    let text = t!("plugin_data_failed", error = error);
                    self.fail(id, text.into(), cx);
                }
            }
        }
        if too_long.contains(&true) {
            self.reject(id, "register", too_many(), cx);
        }
        if left_out > 0 {
            let reason = format!(
                "{left_out} left out: a side with the id of a page, \
                 or a setting of an unknown kind"
            );
            self.reject(id, "register", reason, cx);
        }
        for text in unusable {
            self.plugin_error(id, text);
        }
        self.set_menus(cx);
    }

    pub(super) fn show_tree(&mut self, id: &str, message: FromPlugin, cx: &mut Context<Self>) {
        let FromPlugin::View {
            surface,
            title,
            ok,
            dialog,
            busy,
            version,
            tree,
        } = message
        else {
            return;
        };
        let Some(loaded) = self.host.loaded.get_mut(id) else {
            return;
        };
        if surface == DIALOG {
            // Another dialog starts with nothing typed into it.
            let before = loaded.dialog.take();
            let (shown, waiting) = match before {
                Some(before) if before.id == dialog => (before.surface, before.waiting),
                _ => (Self::new_surface(id, DIALOG, cx), false),
            };
            let taken = draw(&shown.0, version, tree, cx);
            if let Some(loaded) = self.host.loaded.get_mut(id) {
                loaded.resyncing.remove(DIALOG);
                loaded.dialog = Some(PluginDialog {
                    id: dialog,
                    title,
                    ok,
                    busy,
                    surface: shown,
                    waiting,
                });
            }
            self.reject_tree(id, taken, cx);
        } else if let Some((shown, _)) = loaded.surfaces.get(&surface) {
            loaded.resyncing.remove(&surface);
            let taken = draw(shown, version, tree, cx);
            self.reject_tree(id, taken, cx);
        }
    }

    pub(super) fn patch_tree(
        &mut self,
        id: &str,
        surface: String,
        patches: Vec<Patch>,
        version: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(loaded) = self.host.loaded.get_mut(id) else {
            return;
        };
        // A dialog the user closed, or a tab never shown: nothing to do.
        if let Some(shown) = loaded.surface(&surface) {
            let lost = shown.update(cx, |shown, cx| {
                shown.version = version;
                let missed = matches!(shown.patch(patches, cx), Err(TreeError::NoSuchNode(_)));
                // One over a limit may be back under it.
                missed || shown.is_refused()
            });
            if lost {
                self.resync(id, surface, cx);
            }
        }
    }

    pub(super) fn list_task(&mut self, id: &str, mut task: PluginTask, cx: &mut Context<Self>) {
        let Some(loaded) = self.host.loaded.get_mut(id) else {
            return;
        };
        // A cut id would name another task.
        if task.id.chars().count() > MAX_TEXT {
            let reason = format!("an id of more than {MAX_TEXT} characters");
            return self.reject(id, "task", reason, cx);
        }
        let wordy = shorten(&mut task.title) | task.detail.as_mut().is_some_and(shorten);
        match loaded.tasks.put(task, Instant::now()) {
            Taken::Changed => {}
            Taken::Held => self.release_tasks_later(id, cx),
            Taken::Refused => {
                let reason = format!("at most {OPEN_TASKS} at once");
                self.reject(id, "task", reason, cx);
            }
        }
        if wordy {
            self.reject(id, "task", too_wordy(), cx);
        }
    }

    pub(super) fn toast(
        &mut self,
        id: &str,
        level: Level,
        mut text: String,
        cx: &mut Context<Self>,
    ) {
        let Some(loaded) = self.host.loaded.get_mut(id) else {
            return;
        };
        if !loaded.may_toast() {
            let reason = format!("at most {TOASTS} toasts in {TOAST_SPAN:?}");
            return self.reject(id, "notify", reason, cx);
        }
        let wordy = shorten(&mut text);
        let toast = match level {
            Level::Success => Notification::success(text),
            Level::Error => Notification::error(text),
            Level::Info => Notification::info(text),
        };
        let name = self.plugin_name(id);
        self.toasts.push(toast.title(name));
        if wordy {
            self.reject(id, "notify", too_wordy(), cx);
        }
    }

    pub(super) fn open_plugin_page(&mut self, id: &str, page: String, cx: &mut Context<Self>) {
        let Some(loaded) = self.host.loaded.get_mut(id) else {
            return;
        };
        if !loaded.has_page(&page) {
            self.reject(id, "open_page", format!("there is no page \"{page}\""), cx);
        } else if !due(&mut loaded.opened_page, OPEN_EVERY) {
            self.reject(id, "open_page", "one page or repository a second", cx);
        } else {
            self.host.opens.push(Tab::Plugin {
                plugin: id.to_owned(),
                page,
            });
        }
    }

    pub(super) fn open_plugin_url(&mut self, id: &str, url: String, cx: &mut Context<Self>) {
        let Some(loaded) = self.host.loaded.get_mut(id) else {
            return;
        };
        // Only web addresses: a plugin does not get to start other programs.
        if !url.starts_with("http://") && !url.starts_with("https://") {
            self.reject(id, "open_url", "only http and https are opened", cx);
        } else if !due(&mut loaded.opened_url, URL_EVERY) {
            self.reject(id, "open_url", "one address a second", cx);
        } else {
            cx.open_url(&url);
        }
    }

    pub(super) fn pick_plugin_folder(&mut self, id: &str, pick: String, cx: &mut Context<Self>) {
        let Some(loaded) = self.host.loaded.get_mut(id) else {
            return;
        };
        if std::mem::replace(&mut loaded.picking, true) {
            return self.reject(id, "pick_folder", "a picker is open already", cx);
        }
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: None,
        });
        let plugin = id.to_owned();
        cx.spawn(async move |this, cx| {
            let chosen = paths.await;
            this.update(cx, |this, cx| {
                if let Some(loaded) = this.host.loaded.get_mut(&plugin) {
                    loaded.picking = false;
                }
                let Ok(Ok(Some(paths))) = chosen else {
                    return;
                };
                for path in paths {
                    let path = path.to_string_lossy().into_owned();
                    let message = ToPlugin::Folder {
                        id: pick.clone(),
                        path,
                    };
                    this.plugin_send(&plugin, message, cx);
                }
            })
        })
        .detach();
    }

    pub(super) fn open_plugin_repo(&mut self, id: &str, path: String, cx: &mut Context<Self>) {
        let Some(loaded) = self.host.loaded.get_mut(id) else {
            return;
        };
        let path = PathBuf::from(path);
        if !self.rows.iter().any(|row| row.entry.path == path) {
            let reason = format!("Keel lists no repository {}", path.display());
            self.reject(id, "open_repo", reason, cx);
        } else if !due(&mut loaded.opened_page, OPEN_EVERY) {
            self.reject(id, "open_repo", "one page or repository a second", cx);
        } else {
            self.host.opens.push(Tab::Repo(path));
        }
    }
}
