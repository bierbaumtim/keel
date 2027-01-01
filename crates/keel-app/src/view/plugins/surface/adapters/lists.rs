//! Lists and trees.

use super::*;

/// The items of a tree; deeper ones than anyone would open are left out.
/// A folder is as the user left it, unless the plugin now says otherwise than
/// it did.
fn branches<'a>(
    items: impl Iterator<Item = &'a Value>,
    depth: usize,
    was: &Branches,
    now: &mut Branches,
) -> Vec<TreeItem> {
    items
        .map(|item| {
            let children = item.get("children").and_then(Value::as_array);
            let children = children.into_iter().flatten().take(MAX_ITEMS);
            let key = word(item, "key");
            let said = item.get("expanded") == Some(&Value::Bool(true));
            let open = match was.get(&key) {
                Some((before, shown)) if *before == said => shown.is_expanded(),
                _ => said,
            };
            let mut branch = TreeItem::new(key.clone(), word(item, "title")).expanded(open);
            // A clone shares whether it is open. Made before the children are
            // there, so that none of them is copied.
            now.insert(key, (said, branch.clone()));
            if depth < 32 {
                branch = branch.children(branches(children, depth + 1, was, now));
            }
            branch
        })
        .collect()
}

impl Surface {
    /// `None` for an element that is no list or tree.
    pub(super) fn list(
        &mut self,
        node: &Node,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let id = SharedString::from(node.id.clone());
        let element = match node.kind.as_str() {
            "list" => {
                let owner = node.id.clone();
                let key = json!([node.props.get("searchable")]);
                let searchable = node.flag("searchable");
                let control: &mut Control<ListState<Entries>> =
                    self.held(node, key, window, cx, |window, cx| {
                        let state = cx.new(|cx| {
                            ListState::new(Entries::default(), window, cx).searchable(searchable)
                        });
                        let events =
                            cx.subscribe(&state, move |_, state, event: &ListEvent, cx| {
                                let (name, row) = match event {
                                    ListEvent::Select(row) => ("on_select", row),
                                    ListEvent::Confirm(row) => ("on_open", row),
                                    ListEvent::Cancel => return,
                                };
                                if let Some(key) = state.read(cx).delegate().key(row.row) {
                                    emit(cx, &owner, name, key.to_string().into());
                                }
                            });
                        Control {
                            state,
                            _follows: events,
                        }
                    });
                let state = control.state.clone();
                if self.changed(node, "items").is_some() {
                    let items = objects(node, "items")
                        .map(|item| (word(item, "key"), word(item, "title"), word(item, "detail")))
                        .collect();
                    state.update(cx, |list, cx| {
                        // What is chosen is known by its key, not by its row.
                        let chosen = list
                            .selected_index()
                            .and_then(|at| list.delegate().key(at.row).cloned());
                        list.delegate_mut().take(items);
                        if let Some(key) = chosen {
                            let row = list.delegate().row(Some(key.as_ref()));
                            list.set_selected_index(row, window, cx);
                        }
                        cx.notify();
                    });
                }
                if let Some(key) = self.pending.remove(&node.id) {
                    state.update(cx, |list, cx| {
                        let row = list.delegate().row(key.as_str());
                        list.set_selected_index(row, window, cx);
                    });
                }
                let element = div()
                    .id(id)
                    .w_full()
                    .h(px(120.))
                    .flex_shrink_0()
                    .child(List::new(&state));
                styled(node, element)
            }
            "tree" => {
                let view: &mut TreeView = self.held(node, Value::Null, window, cx, |_, cx| {
                    let state = cx.new(|cx| TreeState::new(cx));
                    let redraw = cx.observe(&state, |_, _, cx| cx.notify());
                    TreeView {
                        state,
                        branches: Branches::new(),
                        _redraw: redraw,
                    }
                });
                let state = view.state.clone();
                if self.changed(node, "items").is_some()
                    && let Some(view) = self.kept::<TreeView>(&node.id)
                {
                    let was = std::mem::take(&mut view.branches);
                    let items = branches(objects(node, "items"), 0, &was, &mut view.branches);
                    state.update(cx, |tree, cx| {
                        let chosen = tree.selected_item().map(|item| item.id.clone());
                        tree.set_items(items, cx);
                        // Not by opening folders: the user may have closed its own.
                        let row = chosen.and_then(|key| tree.index_of(&key));
                        tree.set_selected_index(row, cx);
                    });
                }
                let (surface, owner) = (cx.weak_entity(), node.id.clone());
                let tree = Tree::new(&state, move |row, entry, _, _, _| {
                    let (surface, owner) = (surface.clone(), owner.clone());
                    let item = entry.item();
                    let (key, folder) = (item.id.clone(), entry.is_folder());
                    let open = match (folder, entry.is_expanded()) {
                        (false, _) => "  ",
                        (true, true) => "▾ ",
                        (true, false) => "▸ ",
                    };
                    ListItem::new(row)
                        .pl(px(8. + 16. * entry.depth() as f32))
                        .child(format!("{open}{}", item.label))
                        .on_click(move |_, _, cx| {
                            let key = key.to_string();
                            let _ = surface
                                .update(cx, |_, cx| emit(cx, &owner, "on_select", key.into()));
                        })
                });
                let element = div()
                    .id(id)
                    .w_full()
                    .h(px(120.))
                    .flex_shrink_0()
                    .child(tree);
                styled(node, element)
            }
            _ => return None,
        };
        Some(element)
    }
}

/// The rows of a list, filtered by what is searched for.
#[derive(Default)]
pub(in super::super) struct Entries {
    /// Key, title and the line below it.
    all: Vec<(SharedString, SharedString, SharedString)>,
    shown: Vec<usize>,
    query: String,
    selected: Option<usize>,
}

impl Entries {
    fn take(&mut self, items: Vec<(SharedString, SharedString, SharedString)>) {
        self.all = items;
        self.filter();
    }

    fn filter(&mut self) {
        let query = self.query.to_lowercase();
        self.shown = (0..self.all.len())
            .filter(|&at| {
                self.all.get(at).is_some_and(|(_, title, detail)| {
                    title.to_lowercase().contains(&query) || detail.to_lowercase().contains(&query)
                })
            })
            .collect();
    }

    fn row(&self, key: Option<&str>) -> Option<IndexPath> {
        let row = (0..self.shown.len()).find(|&row| self.key(row).map(|k| &**k) == key);
        row.map(|row| IndexPath::default().row(row))
    }

    pub(in super::super) fn key(&self, row: usize) -> Option<&SharedString> {
        Some(&self.all.get(*self.shown.get(row)?)?.0)
    }
}

impl ListDelegate for Entries {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.shown.len()
    }

    fn render_item(
        &mut self,
        row: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let (key, title, detail) = self.all.get(*self.shown.get(row.row)?)?;
        let detail = (!detail.is_empty()).then(|| {
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(detail.clone())
        });
        Some(
            ListItem::new(SharedString::from(format!("item {key}")))
                .selected(self.selected == Some(row.row))
                .child(v_flex().child(title.clone()).children(detail)),
        )
    }

    fn set_selected_index(
        &mut self,
        row: Option<IndexPath>,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) {
        self.selected = row.map(|row| row.row);
        cx.notify();
    }

    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        self.query = query.to_owned();
        self.filter();
        cx.notify();
        Task::ready(())
    }
}
