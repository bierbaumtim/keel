use super::style::OffIf as _;
use crate::view::style::{Lucide, icon};
use std::ops::Range;
use std::time::SystemTime;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::resizable::{resizable_panel, v_resizable};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use keel_git::{Action, MIN_VERSION, Operation, Outcome, Prompt, PullMode, Skip};
use rust_i18n::t;

use super::style::RowHover as _;
use super::style::{Panes, Tone, panel, tone};
use super::{Keel, Setup};
use crate::model::{Column, Job, Line, Row};

const NAME_WIDTH: f32 = 260.;
const BRANCH_WIDTH: f32 = 220.;
const SYNC_WIDTH: f32 = 90.;
const CHANGES_WIDTH: f32 = 190.;
const FETCHED_WIDTH: f32 = 110.;
const ROW_HEIGHT: f32 = 30.;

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
        Action::Pull(_) => t!("pull").into(),
        Action::Switch(branch) => t!("switch_to", branch = branch).into(),
        Action::UpdateSubmodules => t!("update_submodules").into(),
    }
}

pub(super) fn outcome_name(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Done(_) => t!("done"),
        Outcome::Failed(_) => t!("failed"),
        Outcome::Conflict(_) => t!("conflict_aborted"),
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
            };
            t!("skipped", reason = reason)
        }
    }
    .into()
}

/// What to show below the outcome: a hint if a login was needed, then git's text.
pub(super) fn outcome_detail(outcome: &Outcome) -> String {
    let (Outcome::Done(text) | Outcome::Failed(text) | Outcome::Conflict(text)) = outcome else {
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

fn age(time: SystemTime) -> String {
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
    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let checked = self.rows.iter().filter(|row| row.checked).count();
        h_flex()
            .gap_2()
            .child(
                Button::new("add")
                    .cursor_pointer()
                    .icon(icon(Lucide::FolderPlus))
                    .primary()
                    .label(t!("add_folders").to_string())
                    .off_if(self.scanning || self.pending.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.pick_folders(cx))),
            )
            .child(
                Button::new("clone")
                    .cursor_pointer()
                    .icon(icon(Lucide::Download))
                    .label(t!("clone_action").to_string())
                    .off_if(self.git().is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.open_clone(window, cx))),
            )
            .child(
                Button::new("init")
                    .cursor_pointer()
                    .icon(icon(Lucide::FolderGit2))
                    .label(t!("init_action").to_string())
                    .off_if(self.git().is_none())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.pick_init_folder(window, cx);
                    })),
            )
            .child(
                Button::new("rescan")
                    .cursor_pointer()
                    .icon(icon(Lucide::FolderSync))
                    .label(t!("rescan").to_string())
                    .off_if(
                        self.scanning
                            || self.pending.is_some()
                            || self.config.scan_roots.is_empty(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.rescan(cx))),
            )
            .child(
                Button::new("remove")
                    .cursor_pointer()
                    .icon(icon(Lucide::Trash))
                    .label(t!("remove", n = checked).to_string())
                    .off_if(checked == 0 || self.running.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.remove_checked(window, cx))),
            )
            .child(
                Button::new("refresh")
                    .cursor_pointer()
                    .icon(icon(Lucide::RefreshCw))
                    .label(t!("refresh").to_string())
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_all(cx))),
            )
            .child(div().w(px(70.)).child(t!("filter").to_string()))
            .child(div().w(px(220.)).child(Input::new(&self.filter)))
            .child(
                Checkbox::new("group")
                    .cursor_pointer()
                    .label(t!("group_by_folder").to_string())
                    .checked(self.grouped)
                    .on_click(cx.listener(|this, checked, _, cx| {
                        this.grouped = *checked;
                        this.arrange(cx);
                    })),
            )
    }

    fn bulk_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.targets().len();
        let idle = self.running.is_none() && self.git().is_some() && count > 0;
        let branch = self.branch.read(cx).value();
        let mode = match self.config.pull_mode() {
            PullMode::FfOnly => t!("pull_ff_only"),
            PullMode::Merge => t!("pull_merge"),
            PullMode::Rebase => t!("pull_rebase"),
        };
        h_flex()
            .gap_2()
            .child(
                Button::new("fetch")
                    .cursor_pointer()
                    .icon(icon(Lucide::CloudDownload))
                    .label(format!("{} ({count})", t!("fetch")))
                    .off_if(!idle)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let prune = this.config.prune;
                        this.run(Action::Fetch { prune }, this.targets(), true, cx);
                    })),
            )
            .child(
                Checkbox::new("prune")
                    .cursor_pointer()
                    .label("--prune")
                    .checked(self.config.prune)
                    .on_click(cx.listener(|this, checked, _, cx| {
                        this.config.prune = *checked;
                        this.save();
                        cx.notify();
                    })),
            )
            .child(
                Button::new("pull")
                    .cursor_pointer()
                    .icon(icon(Lucide::ArrowDownToLine))
                    .label(format!("{} ({count})", t!("pull")))
                    .off_if(!idle)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let mode = this.config.pull_mode();
                        this.run(Action::Pull(mode), this.targets(), true, cx);
                    })),
            )
            .child(
                Button::new("pull-mode")
                    .cursor_pointer()
                    .ghost()
                    .label(mode.to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.config.pull = match this.config.pull_mode() {
                            PullMode::FfOnly => "merge",
                            PullMode::Merge => "rebase",
                            PullMode::Rebase => "ff-only",
                        }
                        .into();
                        this.save();
                        cx.notify();
                    })),
            )
            .child(div().w(px(220.)).child(Input::new(&self.branch)))
            .child(
                Button::new("switch")
                    .cursor_pointer()
                    .icon(icon(Lucide::GitBranch))
                    .label(format!("{} ({count})", t!("switch")))
                    .off_if(!idle || branch.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| {
                        let branch = this.branch.read(cx).value().trim().to_owned();
                        this.run(Action::Switch(branch), this.targets(), true, cx);
                    })),
            )
            .child(
                Button::new("submodules")
                    .cursor_pointer()
                    .icon(icon(Lucide::Package))
                    .label(format!("{} ({count})", t!("update_submodules")))
                    .off_if(!idle)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.run(Action::UpdateSubmodules, this.targets(), true, cx);
                    })),
            )
            .children(self.running.as_ref().map(|running| {
                h_flex()
                    .gap_2()
                    .child(format!("{}/{}", running.done, running.total))
                    .child(
                        Button::new("cancel")
                            .cursor_pointer()
                            .icon(icon(Lucide::X))
                            .label(t!("cancel").to_string())
                            .on_click(cx.listener(|this, _, _, _| this.cancel())),
                    )
            }))
    }

    /// Branches of any repository that match what is typed.
    fn suggestions(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let typed = self.branch.read(cx).value().to_lowercase();
        if typed.is_empty() {
            return None;
        }
        let mut names: Vec<&String> = self
            .rows
            .iter()
            .filter_map(Row::info)
            .flat_map(|info| &info.branches)
            .filter(|name| name.to_lowercase().contains(&typed))
            .collect();
        names.sort();
        names.dedup();
        if matches!(names.as_slice(), [only] if only.to_lowercase() == typed) {
            return None;
        }
        Some(
            h_flex()
                .gap_1()
                .flex_wrap()
                .children(names.into_iter().take(12).enumerate().map(|(index, name)| {
                    let name = name.clone();
                    Button::new(("branch", index))
                        .cursor_pointer()
                        .small()
                        .ghost()
                        .label(name.clone())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let name = name.clone();
                            this.branch
                                .update(cx, |input, cx| input.set_value(name, window, cx));
                            cx.notify();
                        }))
                })),
        )
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.targets_visible();
        let all = !shown.is_empty() && shown.iter().all(|&index| self.rows[index].checked);
        let column = |id: &'static str, label: String, column: Column, width: f32| {
            let arrow = match self.sort {
                (sorted, false) if sorted == column => " ▲",
                (sorted, true) if sorted == column => " ▼",
                _ => "",
            };
            cell(width)
                .id(id)
                .cursor_pointer()
                .child(format!("{label}{arrow}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let descending = this.sort.0 == column && !this.sort.1;
                    this.sort = (column, descending);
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
                                this.rows[index].checked = *checked;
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
        self.lines
            .iter()
            .filter_map(|line| match line {
                Line::Repo(index) => Some(*index),
                Line::Group(_) => None,
            })
            .collect()
    }

    fn line(&self, position: usize, cx: &mut Context<Self>) -> AnyElement {
        let index = match &self.lines[position] {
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
        let row = &self.rows[index];
        let path = row.entry.path.clone();
        let theme = cx.theme();

        let name = match row.entry.main {
            Some(_) => format!("↳ {}", row.entry.name()),
            None => row.entry.name(),
        };
        let branch = match &row.snapshot {
            None => "…".to_owned(),
            Some(Err(_)) => t!("unreadable").into(),
            Some(Ok(_)) => row.branch(),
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
                div().w(px(24.)).child(
                    Checkbox::new(("check", index))
                        .cursor_pointer()
                        .checked(row.checked)
                        .on_click(cx.listener(move |this, checked, _, cx| {
                            this.rows[index].checked = *checked;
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
                this.focused = Some(path.clone());
                cx.notify();
            }))
            .into_any_element()
    }

    fn detail(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let focused = self.focused.as_ref()?;
        let index = self
            .rows
            .iter()
            .position(|row| &row.entry.path == focused)?;
        let row = &self.rows[index];
        let mut text = String::new();
        if let Some(Err(error)) = &row.snapshot {
            text.push_str(error);
            text.push('\n');
        }
        let mut retry = None;
        if let Job::Finished(action, outcome) = &row.job {
            text.push_str(&format!(
                "{}: {}\n{}",
                action_name(action),
                outcome_name(outcome),
                outcome_detail(outcome)
            ));
            if !matches!(outcome, Outcome::Done(_)) {
                retry = Some(action.clone());
            }
        }
        Some(
            panel(cx)
                .size_full()
                .gap_1()
                .child(
                    h_flex()
                        .gap_2()
                        .child(row.entry.path.display().to_string())
                        .children(retry.map(|action| {
                            Button::new("retry")
                                .cursor_pointer()
                                .icon(icon(Lucide::RotateCw))
                                .small()
                                .label(t!("retry").to_string())
                                .off_if(self.running.is_some())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    // Alone, the credential manager may ask.
                                    this.run(action.clone(), vec![index], false, cx);
                                }))
                        })),
                )
                .child(
                    div()
                        .id("detail")
                        .flex_1()
                        .overflow_y_scroll()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(text),
                ),
        )
    }

    /// The repositories a scan found, waiting to be accepted.
    fn selection(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
                        Button::new("accept")
                            .cursor_pointer()
                            .icon(icon(Lucide::Check))
                            .primary()
                            .label(t!("add_selected", n = selected).to_string())
                            .off_if(selected == 0)
                            .on_click(cx.listener(|this, _, _, cx| this.accept_pending(cx))),
                    )
                    .child(
                        Button::new("discard")
                            .cursor_pointer()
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
                                        .label(candidate.entry.path.display().to_string())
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
    pub(super) fn overview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let body = if self.pending.is_some() {
            self.selection(cx).into_any_element()
        } else if self.rows.is_empty() {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_color(cx.theme().muted_foreground)
                .child(t!("empty").to_string())
                .into_any_element()
        } else {
            v_flex()
                .flex_1()
                .min_h_0()
                .child(self.header(cx))
                .child(
                    uniform_list(
                        "repos",
                        self.lines.len(),
                        cx.processor(|this, range: Range<usize>, _, cx| {
                            range
                                .filter(|&position| position < this.lines.len())
                                .map(|position| this.line(position, cx))
                                .collect()
                        }),
                    )
                    .track_scroll(&self.overview_scroll)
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
                    .unwrap_or(180.);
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
                    .child(self.bulk_bar(cx))
                    .children(self.suggestions(cx)),
            )
            .child(div().flex_1().min_h_0().child(below))
            .into_any_element()
    }
}
