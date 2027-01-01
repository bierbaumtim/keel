use super::bar::{ActionBar, Btn, Look, MenuLine, SearchField, click};
use super::style::OffIf as _;
use super::style::nothing;
use crate::view::style::clickable;
use crate::view::style::{Lucide, icon};
use gpui_kit::component::Size;
use std::ops::Range;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::component::button::{Button, ButtonVariants as _, DropdownButton};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::resizable::{resizable_panel, v_resizable};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use keel_git::{Action, MIN_VERSION, Operation, Outcome, Prompt, Skip};
use rust_i18n::t;

use super::shell::Tab;
use super::style::RowHover as _;
use super::style::{Panes, Tone, kind_color, loading, open_folder, panel, tone, waiting};
use super::{Found, Keel, Setup};
use crate::model::{Column, Job, Line, Row};

const NAME_WIDTH: f32 = 260.;
const BRANCH_WIDTH: f32 = 220.;
const SYNC_WIDTH: f32 = 90.;
const CHANGES_WIDTH: f32 = 190.;
const FETCHED_WIDTH: f32 = 110.;
const ROW_HEIGHT: f32 = 30.;
/// Changed files listed in the detail panel.
const FILES: usize = 100;

fn cell(width: f32) -> Div {
    div()
        .w(px(width))
        .flex_shrink_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
}

pub(super) fn action_name(action: &Action) -> String {
    match action {
        Action::Fetch { .. } => t!("fetch").into(),
        Action::Pull(_) | Action::PullHere { .. } => t!("pull").into(),
        Action::Switch(branch) | Action::StashSwitch(branch) => {
            t!("switch_to", branch = branch).into()
        }
        Action::UpdateSubmodules => t!("update_submodules").into(),
    }
}

pub(super) fn outcome_name(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Done(_) => t!("done"),
        Outcome::Failed(_) => t!("failed"),
        Outcome::Conflict(_) => t!("conflict_aborted"),
        Outcome::Unresolved(_) => t!("pull_unresolved"),
        Outcome::NeedsStash(..) => t!("pull_needs_stash"),
        Outcome::TimedOut => t!("timed_out"),
        Outcome::Cancelled => t!("cancelled"),
        Outcome::Interrupted => t!("interrupted"),
        Outcome::Skipped(skip) => {
            let reason = match skip {
                Skip::LocalChanges => t!("skip_changes"),
                Skip::OperationRunning => t!("skip_operation"),
                Skip::Detached => t!("skip_detached"),
                Skip::NoUpstream => t!("skip_no_upstream"),
                Skip::AlreadyThere => t!("skip_already_there"),
                Skip::NoSuchBranch => t!("skip_no_branch"),
                Skip::AmbiguousBranch => t!("skip_ambiguous"),
                Skip::InvalidBranchName => t!("skip_invalid_name"),
                Skip::ReadOnly => t!("skip_read_only"),
            };
            t!("skipped", reason = reason)
        }
    }
    .into()
}

/// What to show below the outcome: a hint if a login was needed, then git's text.
pub(super) fn outcome_detail(outcome: &Outcome) -> String {
    let (Outcome::Done(text)
    | Outcome::Failed(text)
    | Outcome::Conflict(text)
    | Outcome::Unresolved(text)
    | Outcome::NeedsStash(text, _)) = outcome
    else {
        return String::new();
    };
    let hint = match outcome {
        Outcome::Failed(_) => Prompt::refused_in(text).map(|prompt| match prompt {
            Prompt::Passphrase => t!("prompt_passphrase"),
            Prompt::HostKey => t!("prompt_host_key"),
            Prompt::Password => t!("prompt_password"),
        }),
        _ => None,
    };
    match hint {
        Some(hint) => format!("{hint}\n\n{text}"),
        None => text.clone(),
    }
}

pub(super) fn age(time: SystemTime) -> String {
    let seconds = time.elapsed().map_or(0, |elapsed| elapsed.as_secs());
    match seconds {
        0..60 => t!("just_now"),
        60..3600 => t!("minutes_ago", n = seconds / 60),
        3600..86400 => t!("hours_ago", n = seconds / 3600),
        _ => t!("days_ago", n = seconds / 86400),
    }
    .into()
}

fn changes(row: &Row) -> Vec<(String, Tone)> {
    let Some(info) = row.info() else {
        return Vec::new();
    };
    let status = &info.status;
    let mut parts = Vec::new();
    if let Some(operation) = info.operation {
        let name = match operation {
            Operation::Merge => "MERGE",
            Operation::Rebase => "REBASE",
            Operation::CherryPick => "CHERRY-PICK",
            Operation::Revert => "REVERT",
        };
        parts.push((name.to_owned(), Tone::Bad));
    }
    if status.conflicted > 0 {
        parts.push((t!("conflicted", n = status.conflicted).into(), Tone::Bad));
    }
    if status.changed > 0 {
        parts.push((t!("changed", n = status.changed).into(), Tone::Warn));
    }
    if status.untracked > 0 {
        parts.push((t!("untracked", n = status.untracked).into(), Tone::Good));
    }
    if info.submodules_missing > 0 {
        let text = t!("submodules_missing", n = info.submodules_missing);
        parts.push((text.into(), Tone::Bad));
    }
    if info.submodules_changed > 0 {
        let text = t!("submodules_changed", n = info.submodules_changed);
        parts.push((text.into(), Tone::Warn));
    }
    parts
}

impl Keel {
    /// The list on the left (add, view, refresh); on the right what is done to
    /// the repositories the label names: the focused one, the checked ones or
    /// all shown.
    fn toolbar(&self, cx: &mut Context<Self>) -> ActionBar {
        let count = self.targets().len();
        let picked = self.picked().len();
        let scope = match self.focused_row().and_then(|index| self.rows.get(index)) {
            Some(row) => row.entry.name(),
            None if picked > 0 => t!("scope_checked", n = picked).into(),
            None => t!("scope_shown", n = count).into(),
        };
        let idle = self.running.is_none() && self.git().is_some() && count > 0;
        let no_git = self.git().is_none();
        let scanning = self.scanning || self.pending.is_some();
        let no_roots = self.config.scan_roots.is_empty();
        let view = cx.entity();

        let add = {
            let view = view.clone();
            move |text: bool, _: &mut Window, _: &mut App| {
                let (main, menu) = (view.clone(), view.clone());
                DropdownButton::new("add-menu")
                    .with_size(Size::Medium)
                    .disabled(scanning)
                    .button(
                        clickable("add")
                            .primary()
                            .icon(icon(Lucide::FolderPlus))
                            .tooltip(t!("add").to_string())
                            .accessibility_label(t!("add").to_string())
                            .when(text, |button| button.label(t!("add").to_string()))
                            .on_click(move |_, _, cx| main.update(cx, |this, cx| this.pick_folders(cx))),
                    )
                    .dropdown_menu(move |menu_, _, _| {
                        let item = |title: String, what: fn(&mut Keel, &mut Window, &mut Context<Keel>)| {
                            let view = menu.clone();
                            PopupMenuItem::new(title)
                                .disabled(no_git)
                                .on_click(move |_, window, cx| {
                                    view.update(cx, |this, cx| what(this, window, cx))
                                })
                        };
                        menu_
                            .item(item(t!("add_folders").to_string(), |this, _, cx| {
                                this.pick_folders(cx)
                            }))
                            .item(item(t!("clone_action").to_string(), Keel::open_clone))
                            .item(item(t!("add_remote_action").to_string(), Keel::open_remote))
                            .item(item(t!("init_action").to_string(), Keel::pick_init_folder))
                    })
                    .into_any_element()
            }
        };
        let refresh = {
            let view = view.clone();
            move |_: &mut Window, _: &mut App| {
                let (main, menu) = (view.clone(), view.clone());
                DropdownButton::new("refresh-menu")
                    .with_size(Size::Medium)
                    .button(
                        clickable("refresh")
                            .icon(icon(Lucide::RefreshCw))
                            .tooltip(t!("refresh").to_string())
                            .accessibility_label(t!("refresh").to_string())
                            .on_click(move |_, _, cx| {
                                main.update(cx, |this, cx| this.refresh_all(cx))
                            }),
                    )
                    .dropdown_menu(move |menu_, _, _| {
                        let view = menu.clone();
                        menu_.item(
                            PopupMenuItem::new(t!("rescan").to_string())
                                .disabled(scanning || no_roots)
                                .on_click(move |_, _, cx| {
                                    view.update(cx, |this, cx| this.rescan(cx))
                                }),
                        )
                    })
                    .into_any_element()
            }
        };
        let fetch = {
            let (view, prune) = (view.clone(), self.config.prune);
            move |text: bool, _: &mut Window, _: &mut App| {
                let (main, menu) = (view.clone(), view.clone());
                DropdownButton::new("fetch-menu")
                    .with_size(Size::Medium)
                    .disabled(!idle)
                    .button(
                        clickable("fetch")
                            .icon(icon(Lucide::CloudDownload))
                            .tooltip(t!("fetch").to_string())
                            .accessibility_label(t!("fetch").to_string())
                            .when(text, |button| button.label(t!("fetch").to_string()))
                            .on_click(move |_, _, cx| {
                                main.update(cx, |this, cx| {
                                    let prune = this.config.prune;
                                    this.run(Action::Fetch { prune }, this.targets(), true, cx);
                                })
                            }),
                    )
                    .dropdown_menu(move |menu_, _, _| {
                        let view = menu.clone();
                        menu_.item(
                            PopupMenuItem::new(t!("fetch_prune").to_string())
                                .checked(prune)
                                .on_click(move |_, _, cx| {
                                    view.update(cx, |this, cx| {
                                        this.config.prune = !this.config.prune;
                                        this.save();
                                        cx.notify();
                                    })
                                }),
                        )
                    })
                    .into_any_element()
            }
        };
        let more = {
            let view = view.clone();
            move |_: &mut Window, _: &mut App| {
                let menu = view.clone();
                DropdownButton::new("more-menu")
                    .with_size(Size::Medium)
                    .disabled(!idle)
                    .button(
                        clickable("more")
                            .icon(Icon::empty().path("icons/ellipsis.svg"))
                            .tooltip(t!("more_actions").to_string())
                            .accessibility_label(t!("more_actions").to_string()),
                    )
                    .dropdown_menu(move |menu_, _, _| {
                        let (a, b) = (menu.clone(), menu.clone());
                        menu_
                            .item(
                                PopupMenuItem::new(t!("update_submodules").to_string()).on_click(
                                    move |_, _, cx| {
                                        a.update(cx, |this, cx| {
                                            this.run(
                                                Action::UpdateSubmodules,
                                                this.targets(),
                                                true,
                                                cx,
                                            )
                                        })
                                    },
                                ),
                            )
                            .item(
                                PopupMenuItem::new(t!("cleanup_branches").to_string()).on_click(
                                    move |_, _, cx| b.update(cx, |this, cx| this.open_cleanup(cx)),
                                ),
                            )
                    })
                    .into_any_element()
            }
        };
        let lines = vec![
            MenuLine {
                title: t!("update_submodules").to_string(),
                disabled: !idle,
                click: click(cx, |this, _, cx| {
                    this.run(Action::UpdateSubmodules, this.targets(), true, cx);
                }),
            },
            MenuLine {
                title: t!("cleanup_branches").to_string(),
                disabled: !idle,
                click: click(cx, |this, _, cx| this.open_cleanup(cx)),
            },
        ];

        let mut bar = ActionBar::new("repo-actions")
            .size(Size::Medium)
            .custom_short(
                MenuLine {
                    title: t!("add_folders").to_string(),
                    disabled: scanning,
                    click: click(cx, |this, _, cx| this.pick_folders(cx)),
                },
                add,
            )
            .button(
                Btn::new(
                    "group",
                    click(cx, |this, _, cx| {
                        this.list.grouped = !this.list.grouped;
                        this.arrange(cx);
                    }),
                )
                .icon(icon(Lucide::Folder))
                .text(t!("folders").to_string())
                .tip(t!("group_by_folder").to_string())
                .selected(self.list.grouped),
            )
            .button(
                Btn::new(
                    "attention",
                    click(cx, |this, _, cx| {
                        this.list.attention = !this.list.attention;
                        this.arrange(cx);
                    }),
                )
                .icon(icon(Lucide::TriangleAlert))
                .text(t!("needs_attention").to_string())
                .tip(t!("needs_attention_hint").to_string())
                // A selected plain button hardly differs from the others.
                .look(if self.list.attention {
                    Look::Primary
                } else {
                    Look::Plain
                })
                .selected(self.list.attention),
            )
            .custom(
                Some(MenuLine {
                    title: t!("refresh").to_string(),
                    disabled: false,
                    click: click(cx, |this, _, cx| this.refresh_all(cx)),
                }),
                refresh,
            )
            .spacer()
            .custom(None, move |_, cx| {
                let tinted = picked > 0;
                div()
                    .flex_shrink_0()
                    .max_w(px(NAME_WIDTH))
                    .truncate()
                    .text_color(if tinted {
                        cx.theme().foreground
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(scope.clone())
                    .into_any_element()
            })
            .custom_short(
                MenuLine {
                    title: t!("fetch").to_string(),
                    disabled: !idle,
                    click: click(cx, |this, _, cx| {
                        let prune = this.config.prune;
                        this.run(Action::Fetch { prune }, this.targets(), true, cx);
                    }),
                },
                fetch,
            )
            .button(
                Btn::new(
                    "pull",
                    click(cx, |this, _, cx| {
                        let mode = this.config.pull_mode();
                        this.run_checked(Action::Pull(mode), this.targets(), cx);
                    }),
                )
                .icon(icon(Lucide::ArrowDownToLine))
                .text(t!("pull").to_string())
                .disabled(!idle),
            )
            .button(
                Btn::new(
                    "switch",
                    click(cx, |this, window, cx| {
                        if this.switcher.open {
                            this.switcher.open = false;
                            cx.notify();
                        } else {
                            this.open_switch(window, cx);
                        }
                    }),
                )
                .icon(icon(Lucide::GitBranch))
                .text(t!("switch_branch").to_string())
                .selected(self.switcher.open)
                .disabled(!idle),
            )
            .custom_menu(lines, more);
        if picked > 0 {
            bar = bar.button(
                Btn::new(
                    "remove",
                    click(cx, |this, window, cx| this.remove_picked(window, cx)),
                )
                .icon(icon(Lucide::Trash))
                .text(t!("remove").to_string())
                .danger()
                .disabled(self.running.is_some()),
            );
        }
        if let Some(running) = &self.running {
            let progress = format!("{}/{}", running.done, running.total);
            let view = cx.entity();
            let cancel = t!("cancel").to_string();
            bar = bar.custom(None, move |_, _| {
                let view = view.clone();
                h_flex()
                    .gap_2()
                    .child(progress.clone())
                    .child(
                        clickable("cancel")
                            .icon(icon(Lucide::X))
                            .tooltip(cancel.clone())
                            .accessibility_label(cancel.clone())
                            .on_click(move |_, _, cx| view.update(cx, |this, _| this.cancel())),
                    )
                    .into_any_element()
            });
        }
        bar.search(SearchField {
            state: self.list.filter.clone(),
            icon: icon(Lucide::Search),
            label: t!("filter").to_string(),
        })
    }

    /// Which branch to switch to, shown once Switch branch is clicked.
    fn switch_row(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.switcher.open {
            return None;
        }
        let count = self.targets().len();
        let idle = self.running.is_none() && self.git().is_some() && count > 0;
        let empty = self.switcher.input.read(cx).value().trim().is_empty();
        let go = Btn::new(
            "switch-go",
            click(cx, |this, _, cx| {
                let branch = this.switcher.input.read(cx).value().trim().to_owned();
                this.switcher.open = false;
                this.run_checked(Action::Switch(branch), this.targets(), cx);
            }),
        )
        .text(t!("switch_n", n = count).to_string())
        .primary()
        .disabled(!idle || empty)
        .build("switch-go".into(), Size::Medium);
        Some(
            v_flex()
                .gap_2()
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().w(px(260.)).child(Input::new(&self.switcher.input)))
                        .child(go)
                        .child(
                            clickable("switch-close")
                                .ghost()
                                .icon(icon(Lucide::X))
                                .tooltip(t!("cancel").to_string())
                                .accessibility_label(t!("cancel").to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.switcher.open = false;
                                    cx.notify();
                                })),
                        ),
                )
                .children(self.suggestions(cx))
                .into_any_element(),
        )
    }

    /// Branches of any repository that match what is typed.
    fn suggestions(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let typed = self.switcher.input.read(cx).value().to_lowercase();
        if typed.is_empty() {
            return None;
        }
        let names: Vec<&String> = self
            .switcher
            .names
            .iter()
            .filter(|name| name.to_lowercase().contains(&typed))
            .collect();
        if matches!(names.as_slice(), [only] if only.to_lowercase() == typed) {
            return None;
        }
        Some(
            h_flex()
                .gap_1()
                .flex_wrap()
                .children(names.into_iter().take(12).enumerate().map(|(index, name)| {
                    let name = name.clone();
                    clickable(("branch", index))
                        .small()
                        .ghost()
                        .label(name.clone())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let name = name.clone();
                            this.switcher
                                .input
                                .update(cx, |input, cx| input.set_value(name, window, cx));
                            cx.notify();
                        }))
                })),
        )
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.targets_visible();
        let all = !shown.is_empty()
            && shown
                .iter()
                .all(|&index| self.rows.get(index).is_some_and(|row| row.checked));
        let column = |id: &'static str, label: String, column: Column, width: f32| {
            let arrow = match self.list.sort {
                (sorted, false) if sorted == column => " ▲",
                (sorted, true) if sorted == column => " ▼",
                _ => "",
            };
            cell(width)
                .id(id)
                .cursor_pointer()
                .child(format!("{label}{arrow}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let descending = this.list.sort.0 == column && !this.list.sort.1;
                    this.list.sort = (column, descending);
                    this.arrange(cx);
                }))
        };
        h_flex()
            .gap_2()
            .px_2()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div().w(px(24.)).child(
                    Checkbox::new("all")
                        .cursor_pointer()
                        .checked(all)
                        .on_click(cx.listener(move |this, checked, _, cx| {
                            for index in this.targets_visible() {
                                if let Some(row) = this.rows.get_mut(index) {
                                    row.checked = *checked;
                                }
                            }
                            cx.notify();
                        })),
                ),
            )
            .child(column(
                "by-name",
                t!("repository").into(),
                Column::Name,
                NAME_WIDTH,
            ))
            .child(column(
                "by-branch",
                t!("branch").into(),
                Column::Branch,
                BRANCH_WIDTH,
            ))
            .child(column("by-sync", "↑ ↓".into(), Column::Sync, SYNC_WIDTH))
            .child(column(
                "by-changes",
                t!("changes").into(),
                Column::Changes,
                CHANGES_WIDTH,
            ))
            .child(column(
                "by-fetched",
                t!("last_fetch").into(),
                Column::Fetched,
                FETCHED_WIDTH,
            ))
            .child(div().flex_1().child(t!("result").to_string()))
    }

    pub(super) fn targets_visible(&self) -> Vec<usize> {
        self.list
            .lines
            .iter()
            .filter_map(|line| match line {
                Line::Repo(index) => Some(*index),
                Line::Group(_) => None,
            })
            .collect()
    }

    fn line(&self, position: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(line) = self.list.lines.get(position) else {
            return div().into_any_element();
        };
        let index = match line {
            Line::Group(name) => {
                let name = if name.is_empty() {
                    t!("added_individually").into()
                } else {
                    name.clone()
                };
                return div()
                    .h(px(ROW_HEIGHT))
                    .px_2()
                    .flex()
                    .items_center()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(name)
                    .into_any_element();
            }
            Line::Repo(index) => *index,
        };
        let Some(row) = self.rows.get(index) else {
            return div().into_any_element();
        };
        let path = row.entry.path.clone();
        let theme = cx.theme();

        let name = match row.entry.main {
            Some(_) => format!("↳ {}", row.entry.name()),
            None => row.entry.name(),
        };
        let branch = match &row.snapshot {
            None => loading(t!("loading_branch")),
            Some(Err(_)) => div().child(t!("unreadable").to_string()),
            Some(Ok(_)) => div().child(row.branch()),
        };
        let sync = match row.info().and_then(|info| info.status.ahead_behind) {
            Some((ahead, behind)) => {
                let count = |n: u32, arrow: &str, shade: Tone| {
                    let color = if n > 0 {
                        tone(shade, cx)
                    } else {
                        theme.muted_foreground
                    };
                    div().text_color(color).child(format!("{arrow}{n}"))
                };
                h_flex()
                    .gap_1()
                    .child(count(ahead, "↑", Tone::Good))
                    .child(count(behind, "↓", Tone::Bad))
            }
            None => h_flex().child("–"),
        };
        let fetched = row
            .info()
            .and_then(|info| info.last_fetch)
            .map(age)
            .unwrap_or_default();
        let (result, color) = match &row.job {
            Job::Idle => (String::new(), theme.muted_foreground),
            Job::Queued => (t!("queued").into(), theme.muted_foreground),
            Job::Running => (t!("running").into(), theme.foreground),
            Job::Finished(action, outcome) => {
                let color = match outcome {
                    Outcome::Done(_) => theme.success,
                    Outcome::Skipped(_) | Outcome::Cancelled => theme.warning,
                    _ => theme.danger,
                };
                let text = format!("{}: {}", action_name(action), outcome_name(outcome));
                (text, color)
            }
        };

        h_flex()
            .id(("repo", index))
            .cursor_pointer()
            .rounded_md()
            .row_hover(self.focused.as_ref() == Some(&path), cx)
            .w_full()
            .h(px(ROW_HEIGHT))
            .gap_2()
            .px_2()
            .when(self.focused.as_ref() == Some(&path), |row| {
                row.bg(theme.accent)
            })
            .child(
                div()
                    .id(("check-cell", index))
                    .w(px(24.))
                    // Ticking must not also choose the row.
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        Checkbox::new(("check", index))
                            .cursor_pointer()
                            .checked(row.checked)
                            .on_click(cx.listener(move |this, checked, _, cx| {
                                if let Some(row) = this.rows.get_mut(index) {
                                    row.checked = *checked;
                                }
                                cx.notify();
                            })),
                    ),
            )
            .child(cell(NAME_WIDTH).child(name))
            .child(cell(BRANCH_WIDTH).child(branch))
            .child(cell(SYNC_WIDTH).child(sync))
            .child(
                cell(CHANGES_WIDTH).child(
                    h_flex().gap_2().children(
                        changes(row)
                            .into_iter()
                            .map(|(text, shade)| div().text_color(tone(shade, cx)).child(text)),
                    ),
                ),
            )
            .child(cell(FETCHED_WIDTH).child(fetched))
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(color)
                    .child(result),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.focused.as_ref() == Some(&path) {
                    this.focused = None;
                    cx.notify();
                } else {
                    this.focus_repo(path.clone(), cx);
                }
            }))
            .into_any_element()
    }

    /// A button of the detail panel that runs `action` on its repository alone.
    fn repo_button(
        &self,
        id: &'static str,
        glyph: Lucide,
        label: String,
        action: Action,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Button {
        Button::new(id)
            .small()
            .icon(icon(glyph))
            .label(label)
            .off_if(self.running.is_some() || self.git().is_none())
            .on_click(cx.listener(move |this, _, _, cx| {
                // Alone, the credential manager may ask.
                this.run(action.clone(), vec![index], false, cx);
            }))
    }

    fn detail(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let focused = self.focused.as_ref()?;
        let (index, row) = self
            .rows
            .iter()
            .enumerate()
            .find(|(_, row)| &row.entry.path == focused)?;
        let path = row.entry.path.clone();
        let prune = self.config.prune;
        let mode = self.config.pull_mode();
        let mut actions = h_flex()
            .gap_2()
            .child(
                clickable("open")
                    .small()
                    .primary()
                    .icon(icon(Lucide::FolderGit2))
                    .label(t!("open").to_string())
                    .on_click(cx.listener({
                        let path = path.clone();
                        move |this, _, window, cx| {
                            this.open_tab(Tab::Repo(path.clone()), window, cx);
                        }
                    })),
            )
            .child(self.repo_button(
                "repo-fetch",
                Lucide::CloudDownload,
                t!("fetch").into(),
                Action::Fetch { prune },
                index,
                cx,
            ))
            .child(self.repo_button(
                "repo-pull",
                Lucide::ArrowDownToLine,
                t!("pull").into(),
                Action::Pull(mode),
                index,
                cx,
            ));
        actions = actions.child(open_folder("open-folder", path.clone()));
        let info = row.info();
        if info.is_some_and(|info| info.submodules_missing + info.submodules_changed > 0) {
            actions = actions.child(self.repo_button(
                "repo-submodules",
                Lucide::Package,
                t!("update_submodules").into(),
                Action::UpdateSubmodules,
                index,
                cx,
            ));
        }

        let muted = cx.theme().muted_foreground;
        let mut facts = h_flex().gap_3().flex_wrap().text_sm();
        if let Some(info) = info {
            let upstream = info.status.upstream.clone();
            let upstream = upstream.unwrap_or_else(|| t!("skip_no_upstream").into());
            facts = facts.child(format!("{} → {upstream}", row.branch()));
            if let Some((ahead, behind)) = info.status.ahead_behind {
                facts = facts.child(format!("↑{ahead} ↓{behind}"));
            }
            facts = facts.children(
                changes(row)
                    .into_iter()
                    .map(|(text, shade)| div().text_color(tone(shade, cx)).child(text)),
            );
            if let Some(fetched) = info.last_fetch {
                let text = format!("{}: {}", t!("last_fetch"), age(fetched));
                facts = facts.child(div().text_color(muted).child(text));
            }
        }

        // What went wrong, or what the last action said.
        let mut report = String::new();
        let mut failed = false;
        if let Some(Err(error)) = &row.snapshot {
            report = format!("{error}\n");
            failed = true;
        }
        if let Job::Finished(action, outcome) = &row.job {
            report.push_str(&format!(
                "{}: {}\n{}",
                action_name(action),
                outcome_name(outcome),
                outcome_detail(outcome)
            ));
            if !matches!(outcome, Outcome::Done(_)) {
                failed = true;
                actions = actions.child(self.repo_button(
                    "retry",
                    Lucide::RotateCw,
                    t!("retry").into(),
                    super::stash::again(action),
                    index,
                    cx,
                ));
            }
        }

        let details = self.details.as_ref().filter(|details| details.path == path);
        let section = |id: &'static str, title: String, lines: Vec<Div>| {
            v_flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .gap_1()
                .child(div().text_color(muted).child(title))
                .child(
                    v_flex()
                        .id(id)
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .children(lines),
                )
        };
        let line = || h_flex().gap_2().flex_shrink_0();
        let cut = || {
            div()
                .min_w_0()
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
        };
        let lists = details.map(|details| {
            let mut files: Vec<Div> = details
                .changes
                .iter()
                .take(FILES)
                .map(|change| {
                    let kind = change.unstaged.or(change.staged);
                    line().child(
                        cut()
                            .text_color(kind_color(kind, cx))
                            .child(change.path.display().to_string()),
                    )
                })
                .collect();
            if details.changes.len() > FILES {
                let more = t!("more", n = details.changes.len() - FILES);
                files.push(line().text_color(muted).child(more.to_string()));
            }
            if details.changes.is_empty() {
                files.push(line().text_color(muted).child(t!("clean").to_string()));
            }
            let commits = details
                .commits
                .iter()
                .map(|commit| {
                    let when = UNIX_EPOCH + Duration::from_secs(commit.time.max(0) as u64);
                    line()
                        .child(cut().flex_1().child(commit.subject.clone()))
                        .child(div().flex_shrink_0().text_color(muted).child(format!(
                            "{} · {}",
                            commit.author,
                            age(when)
                        )))
                })
                .collect();
            h_flex()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .gap_4()
                .text_sm()
                .child(section("detail-files", t!("changes").into(), files))
                .child(section(
                    "detail-commits",
                    t!("recent_commits").into(),
                    commits,
                ))
        });

        Some(
            panel(cx)
                .size_full()
                .gap_2()
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(row.entry.name()),
                        )
                        .child(
                            cut()
                                .flex_1()
                                .text_sm()
                                .text_color(muted)
                                .child(path.display().to_string()),
                        )
                        .child(actions),
                )
                .child(facts)
                .children((!report.is_empty()).then(|| {
                    let color = if failed { cx.theme().danger } else { muted };
                    div()
                        .id("detail")
                        .flex_shrink_0()
                        .max_h(px(80.))
                        .overflow_y_scroll()
                        .text_sm()
                        .text_color(color)
                        .child(report)
                }))
                .children(lists),
        )
    }

    /// The repositories a scan found, waiting to be accepted.
    pub(super) fn selection(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let candidates = self.pending.as_deref().unwrap_or_default();
        let selected = candidates.iter().filter(|c| c.checked).count();
        v_flex()
            .flex_1()
            .min_h_0()
            .gap_2()
            .child(t!("found", n = candidates.len()).to_string())
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        clickable("accept")
                            .icon(icon(Lucide::Check))
                            .primary()
                            .label(t!("add_selected", n = selected).to_string())
                            .off_if(selected == 0)
                            .on_click(cx.listener(|this, _, _, cx| this.accept_pending(cx))),
                    )
                    .child(
                        clickable("discard")
                            .label(t!("cancel").to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pending = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                uniform_list(
                    "candidates",
                    candidates.len(),
                    cx.processor(|this, range: Range<usize>, _, cx| {
                        let candidates = this.pending.as_deref().unwrap_or_default();
                        range
                            .filter_map(|index| Some((index, candidates.get(index)?)))
                            .map(|(index, candidate)| {
                                div().h(px(ROW_HEIGHT)).child(
                                    Checkbox::new(("candidate", index))
                                        .cursor_pointer()
                                        .label(candidate.found.path().display().to_string())
                                        .checked(candidate.checked)
                                        .on_click(cx.listener(move |this, checked, _, cx| {
                                            if let Some(c) = this
                                                .pending
                                                .as_mut()
                                                .and_then(|all| all.get_mut(index))
                                            {
                                                c.checked = *checked;
                                            }
                                            cx.notify();
                                        })),
                                )
                            })
                            .collect()
                    }),
                )
                .flex_1(),
            )
    }

    pub(super) fn footer(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if self.scanning {
            lines.push(t!("scanning").into());
        }
        let Some(setup) = &self.setup else {
            lines.push(t!("loading_env").into());
            return lines;
        };
        let number = |(major, minor): (u32, u32)| format!("{major}.{minor}");
        lines.push(
            match &setup.version {
                Ok(Some(version)) if Setup::usable(setup) => {
                    t!("git_ready", version = number(*version))
                }
                Ok(Some(version)) => t!(
                    "git_too_old",
                    version = number(*version),
                    min = number(MIN_VERSION)
                ),
                Ok(None) => t!("git_missing", error = "git --version"),
                Err(error) => t!("git_missing", error = error.to_string()),
            }
            .into(),
        );
        if !setup.env_read {
            lines.push(t!("env_failed").into());
        }
        lines
    }
}

impl Keel {
    pub(super) fn git_overview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        // Projects waiting to be accepted are shown on the other side.
        let scanned = matches!(
            self.pending.as_ref().and_then(|all| all.first()),
            Some(first) if matches!(first.found, Found::Repo(_))
        );
        let body = if scanned {
            self.selection(cx).into_any_element()
        } else if self.rows.is_empty() && self.scanning {
            waiting(t!("scanning"), cx).into_any_element()
        } else if self.rows.is_empty() {
            nothing(Lucide::FolderGit2, t!("empty")).into_any_element()
        } else {
            v_flex()
                .flex_1()
                .min_h_0()
                .child(self.header(cx))
                .child(
                    uniform_list(
                        "repos",
                        self.list.lines.len(),
                        cx.processor(|this, range: Range<usize>, _, cx| {
                            range
                                .filter(|&position| position < this.list.lines.len())
                                .map(|position| this.line(position, cx))
                                .collect()
                        }),
                    )
                    .track_scroll(&self.list.scroll)
                    .flex_1(),
                )
                .into_any_element()
        };
        let list = panel(cx).size_full().child(body);
        let below = match self.detail(cx) {
            None => list.into_any_element(),
            Some(detail) => {
                let height = cx
                    .try_global::<Panes>()
                    .and_then(|panes| panes.0.get("overview").copied())
                    .unwrap_or(260.);
                v_resizable("overview")
                    .child(resizable_panel().child(v_flex().size_full().pb_1().child(list)))
                    .child(
                        resizable_panel()
                            .size(px(height))
                            .size_range(px(80.)..px(600.))
                            .fixed()
                            .child(v_flex().size_full().pt_1().child(detail)),
                    )
                    .on_resize(|state, _, cx| {
                        if let Some(size) = state.read(cx).sizes().last() {
                            let size = f32::from(*size);
                            cx.default_global::<Panes>()
                                .0
                                .insert("overview".into(), size);
                        }
                    })
                    .into_any_element()
            }
        };
        v_flex()
            .size_full()
            .gap_2()
            .child(
                panel(cx)
                    .gap_2()
                    .child(self.toolbar(cx))
                    .children(self.switch_row(cx)),
            )
            .child(div().flex_1().min_h_0().child(below))
            .into_any_element()
    }
}
