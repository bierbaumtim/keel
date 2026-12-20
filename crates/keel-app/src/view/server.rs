//! One server: its processes, its output and the tab that shows them. It
//! belongs to the app, so closing the tab stops nothing.

use crate::config::CONSOLE_LINES;
use crate::view::style::clickable;
use std::collections::{BTreeSet, HashSet, VecDeque};
use std::mem;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use keel_dotnet::{Dotnet, Group, Task};
use rust_i18n::t;

use super::ansi::{Line, parse};
use super::style::{Lucide, OffIf as _, Tone, icon, panel, tone};

/// How often new output is taken over.
const BATCH: Duration = Duration::from_millis(50);

/// A process without a port counts as running after this long.
const PATIENCE: Duration = Duration::from_secs(30);

/// Oldest .NET SDK that is supported.
const MIN_SDK: u32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Stopped,
    /// In line to be built; one build runs at a time.
    Waiting,
    Building,
    Starting,
    Running,
    Stopping,
    Failed(Option<i32>),
}

impl State {
    pub fn active(self) -> bool {
        matches!(
            self,
            State::Waiting | State::Building | State::Starting | State::Running | State::Stopping
        )
    }

    pub fn tone(self) -> Option<Tone> {
        match self {
            State::Stopped => None,
            State::Running => Some(Tone::Good),
            State::Failed(_) => Some(Tone::Bad),
            State::Waiting | State::Building | State::Starting | State::Stopping => {
                Some(Tone::Warn)
            }
        }
    }

    pub fn label(self) -> String {
        match self {
            State::Stopped => t!("state_stopped").into(),
            State::Waiting => t!("state_waiting").into(),
            State::Building => t!("state_building").into(),
            State::Starting => t!("state_starting").into(),
            State::Running => t!("state_running").into(),
            State::Stopping => t!("state_stopping").into(),
            State::Failed(Some(code)) => t!("state_failed_code", code = code).into(),
            State::Failed(None) => t!("state_failed").into(),
        }
    }
}

/// Stops what is in `slot`, or waits for whoever is doing that.
pub fn halt(slot: &Mutex<Option<Task>>) -> std::io::Result<()> {
    let mut task = slot.lock().unwrap();
    task.take().map_or(Ok(()), Task::stop)
}

pub struct Server {
    project: PathBuf,
    dotnet: Dotnet,
    state: State,
    task: Option<Task>,
    /// What is being stopped; locked for as long as that takes.
    stopping: Arc<Mutex<Option<Task>>>,
    output: Option<(Sender<String>, Receiver<String>)>,
    lines: VecDeque<Line>,
    /// Lines of output kept.
    pub max_lines: usize,
    ports: BTreeSet<u16>,
    /// Ports the output named with `https`.
    secure: BTreeSet<u16>,
    started: Instant,
    /// Errors and warnings in the output since the start.
    errors: usize,
    warnings: usize,
    /// Build messages counted, as the build repeats them in its summary.
    diagnostics: HashSet<String>,
    /// Tells the loops of an earlier start to end.
    generation: u64,
    restart: bool,
    /// The place in the line of builds.
    turn: u64,
    /// Only the console: the grid draws its own header.
    bare: bool,
    /// The search field of the tab, once it has been shown.
    filter: Option<(Entity<InputState>, Subscription)>,
    scroll: UniformListScrollHandle,
}

impl Server {
    pub fn new(project: PathBuf, dotnet: Dotnet) -> Self {
        Self {
            project,
            dotnet,
            state: State::Stopped,
            task: None,
            stopping: Arc::default(),
            output: None,
            lines: VecDeque::new(),
            max_lines: CONSOLE_LINES,
            ports: BTreeSet::new(),
            secure: BTreeSet::new(),
            started: Instant::now(),
            errors: 0,
            warnings: 0,
            diagnostics: HashSet::new(),
            generation: 0,
            restart: false,
            turn: 0,
            bare: false,
            filter: None,
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub fn set_dotnet(&mut self, dotnet: Dotnet) {
        self.dotnet = dotnet;
    }

    /// The lines that contain `needle`, whatever its case; all for an empty one.
    pub fn matching(&self, needle: &str) -> Vec<usize> {
        let needle = needle.to_lowercase();
        (0..self.lines.len())
            .filter(|&index| {
                needle.is_empty() || self.lines[index].text.to_lowercase().contains(&needle)
            })
            .collect()
    }

    fn filter_field(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some((input, _)) = &self.filter {
            return input.clone();
        }
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t!("filter_output").to_string()));
        let changed = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.scroll.scroll_to_bottom();
                cx.notify();
            }
        });
        self.filter = Some((input.clone(), changed));
        input
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn ports(&self) -> &BTreeSet<u16> {
        &self.ports
    }

    /// Since `dotnet run`, while it is running.
    pub fn uptime(&self) -> Option<Duration> {
        matches!(self.state, State::Starting | State::Running).then(|| self.started.elapsed())
    }

    /// Errors and warnings. A hint only: it goes by how lines begin.
    pub fn issues(&self) -> (usize, usize) {
        (self.errors, self.warnings)
    }

    /// What to ask the system for ports, while there can be any.
    pub fn group(&self) -> Option<Group> {
        matches!(self.state, State::Starting | State::Running)
            .then(|| self.task.as_ref().map(Task::group))
            .flatten()
    }

    pub fn url(&self, port: u16) -> String {
        let scheme = if self.secure.contains(&port) {
            "https"
        } else {
            "http"
        };
        format!("{scheme}://localhost:{port}")
    }

    pub fn set_ports(&mut self, ports: BTreeSet<u16>, cx: &mut Context<Self>) {
        if !matches!(self.state, State::Starting | State::Running) {
            return;
        }
        if self.state == State::Starting && !ports.is_empty() {
            self.state = State::Running;
        } else if ports == self.ports {
            return;
        }
        self.ports = ports;
        cx.notify();
    }

    /// The place in the line of builds, while waiting for it.
    pub fn turn(&self) -> Option<u64> {
        (self.state == State::Waiting).then_some(self.turn)
    }

    /// Gets in line; the app calls [`Server::begin`] when it is this one's turn.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        if self.state.active() {
            return;
        }
        static TURNS: AtomicU64 = AtomicU64::new(0);
        self.turn = TURNS.fetch_add(1, Ordering::Relaxed);
        self.generation += 1;
        self.lines.clear();
        self.ports.clear();
        self.secure.clear();
        (self.errors, self.warnings) = (0, 0);
        self.diagnostics.clear();
        self.output = Some(channel());
        self.state = State::Waiting;
        cx.notify();
    }

    /// Checks the SDK, builds and runs.
    pub fn begin(&mut self, cx: &mut Context<Self>) {
        if self.state != State::Waiting {
            return;
        }
        let generation = self.generation;
        self.state = State::Building;
        cx.notify();

        let (dotnet, project) = (self.dotnet.clone(), self.project.clone());
        cx.spawn(async move |this, cx| {
            let version = cx
                .background_spawn(async move { dotnet.version(&project) })
                .await;
            this.update(cx, |this, cx| this.build(generation, version, cx))?;
            let mut quiet = 0;
            loop {
                cx.background_executor().timer(BATCH).await;
                if !this.update(cx, |this, cx| this.tick(generation, &mut quiet, cx))? {
                    return gpui_kit::private::anyhow::Ok(());
                }
            }
        })
        .detach();
    }

    fn build(&mut self, generation: u64, version: std::io::Result<u32>, cx: &mut Context<Self>) {
        if self.generation != generation || self.state != State::Building {
            return;
        }
        match version {
            Ok(version) if version >= MIN_SDK => self.spawn(Dotnet::build),
            Ok(version) => self.fail(t!("sdk_too_old", version = version, min = MIN_SDK).into()),
            Err(error) => self.fail(t!("sdk_missing", error = error.to_string()).into()),
        }
        cx.notify();
    }

    fn spawn(
        &mut self,
        step: fn(&Dotnet, &std::path::Path, Sender<String>) -> std::io::Result<Task>,
    ) {
        let Some((sender, _)) = &self.output else {
            return;
        };
        match step(&self.dotnet, &self.project, sender.clone()) {
            Ok(task) => self.task = Some(task),
            Err(error) => self.fail(t!("sdk_missing", error = error.to_string()).into()),
        }
    }

    fn fail(&mut self, message: String) {
        self.append(&message);
        self.state = State::Failed(None);
    }

    /// Takes over new output and follows the process. `false` once there is
    /// nothing left to wait for.
    fn tick(&mut self, generation: u64, quiet: &mut u32, cx: &mut Context<Self>) -> bool {
        if self.generation != generation {
            return false;
        }
        let new: Vec<String> = self
            .output
            .iter()
            .flat_map(|(_, receiver)| receiver.try_iter())
            .collect();
        if !new.is_empty() {
            // Only a view at the end moves along.
            let follow = self.scroll.is_scrolled_to_end().unwrap_or(true);
            for line in &new {
                self.append(line);
            }
            if follow {
                self.scroll.scroll_to_bottom();
            }
            cx.notify();
        }

        let ended = self
            .task
            .as_mut()
            .and_then(|task| task.try_wait().ok().flatten());
        if let Some(status) = ended {
            self.task = None;
            if !status.success() {
                self.ports.clear();
                self.state = State::Failed(status.code());
            } else if self.state == State::Building {
                self.append("──── dotnet run ────");
                self.state = State::Starting;
                self.started = Instant::now();
                self.spawn(Dotnet::run);
            } else {
                self.ports.clear();
                self.state = State::Stopped;
            }
            cx.notify();
        }
        if self.state == State::Starting && self.started.elapsed() >= PATIENCE {
            self.state = State::Running;
            cx.notify();
        }

        // Output may still arrive a moment after the process has ended.
        if self.task.is_some() || matches!(self.state, State::Building | State::Stopping) {
            *quiet = 0;
        } else {
            *quiet += 1;
        }
        *quiet < 10
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        let Some(task) = self.task.take() else {
            // In line, still looking for the SDK, or a failure to put away.
            if matches!(
                self.state,
                State::Waiting | State::Building | State::Failed(_)
            ) {
                self.generation += 1;
                self.state = State::Stopped;
                cx.notify();
            }
            return;
        };
        self.state = State::Stopping;
        cx.notify();
        *self.stopping.lock().unwrap() = Some(task);
        let stopping = self.stopping.clone();
        cx.spawn(async move |this, cx| {
            let stopped = cx.background_spawn(async move { halt(&stopping) }).await;
            this.update(cx, |this, cx| {
                this.ports.clear();
                this.state = State::Stopped;
                if let Err(error) = stopped {
                    this.fail(error.to_string());
                }
                if mem::take(&mut this.restart) {
                    this.start(cx);
                }
                cx.notify();
            })
        })
        .detach();
    }

    pub fn restart(&mut self, cx: &mut Context<Self>) {
        // A bulk restart reaches stopped servers too; they stay stopped.
        if !self.state.active() {
            return;
        }
        if self.task.is_some() {
            self.restart = true;
            self.stop(cx);
        } else {
            self.stop(cx);
            self.start(cx);
        }
    }

    /// For quitting, when nothing can be waited for later: what to [`halt`],
    /// also if it is being stopped already.
    pub fn take_down(&mut self) -> Arc<Mutex<Option<Task>>> {
        if let Some(task) = self.task.take() {
            *self.stopping.lock().unwrap() = Some(task);
        }
        self.stopping.clone()
    }

    fn append(&mut self, raw: &str) {
        let line = parse(raw);
        self.secure.extend(secure_ports(&line.text));
        if let Some((error, build)) = issue(&line.text)
            && !(build && self.repeated(line.text.trim()))
        {
            if error {
                self.errors += 1;
            } else {
                self.warnings += 1;
            }
        }
        // shortcut: once full, a view scrolled up drifts as lines drop off the
        // top; move the offset along if that gets in the way.
        while self.lines.len() >= self.max_lines {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }

    /// Whether the build reported `message` before. Only the build's messages
    /// are remembered, or a running app would grow the set without end.
    fn repeated(&mut self, message: &str) -> bool {
        if self.state == State::Building {
            !self.diagnostics.insert(message.to_owned())
        } else {
            self.diagnostics.contains(message)
        }
    }

    /// The same server is shown with a header in its tab and without in a grid.
    pub fn set_bare(&mut self, bare: bool, cx: &mut Context<Self>) {
        if self.bare != bare {
            self.bare = bare;
            cx.notify();
        }
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.lines.clear();
        cx.notify();
    }

    pub fn text(&self) -> String {
        let lines: Vec<&str> = self.lines.iter().map(|line| line.text.as_str()).collect();
        lines.join("\n")
    }

    fn row(&self, index: usize, cx: &App) -> Option<Div> {
        let line = self.lines.get(index)?;
        let theme = cx.theme();
        let palette = [
            theme.muted_foreground,
            theme.red,
            theme.green,
            theme.yellow,
            theme.blue,
            theme.magenta,
            theme.cyan,
            theme.foreground,
        ];
        let marks = line.spans.iter().map(|(range, style)| {
            let highlight = HighlightStyle {
                // The bright ones look like the others: the theme has one of each.
                color: style.color.map(|color| palette[usize::from(color % 8)]),
                font_weight: style.bold.then_some(FontWeight::BOLD),
                ..Default::default()
            };
            (range.clone(), highlight)
        });
        Some(
            div()
                .whitespace_nowrap()
                .child(StyledText::new(line.text.clone()).with_highlights(marks)),
        )
    }
}

/// Whether a line reports an error or a warning, and whether the build said it.
fn issue(text: &str) -> Option<(bool, bool)> {
    let start = text.trim_start();
    if start.starts_with("fail:") || start.starts_with("crit:") {
        Some((true, false))
    } else if start.starts_with("warn:") {
        Some((false, false))
    } else if text.contains(": error ") {
        Some((true, true))
    } else if text.contains(": warning ") {
        Some((false, true))
    } else {
        None
    }
}

/// The ports of the `https://host:port` addresses in a line.
fn secure_ports(text: &str) -> impl Iterator<Item = u16> {
    text.split("https://").skip(1).filter_map(|rest| {
        let end = rest.find(|c: char| c == '/' || c == '"' || c == '\'' || c.is_whitespace());
        let address = &rest[..end.unwrap_or(rest.len())];
        let port = address.rsplit_once(':')?.1;
        port.trim_end_matches(|c: char| !c.is_ascii_digit())
            .parse()
            .ok()
    })
}

impl Render for Server {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A grid shows everything: it has no field to clear a filter with.
        let field = (!self.bare).then(|| self.filter_field(window, cx));
        let needle = field
            .as_ref()
            .map_or_else(String::new, |input| input.read(cx).value().to_string());
        // Found again each time, as old lines drop off the top.
        // shortcut: refilters every line per redraw; cache the matches in `tick` if
        // typing in a busy console lags.
        let shown = Rc::new(self.matching(&needle));
        let state = self.state;
        let button = |id: &'static str, glyph: Lucide, label: String| {
            Button::new(id).small().icon(icon(glyph)).label(label)
        };
        let ports = self.ports.iter().map(|&port| {
            let url = self.url(port);
            clickable(("port", usize::from(port)))
                .link()
                .small()
                .label(format!(":{port}"))
                .tooltip(url.clone())
                .on_click(move |_, _, cx| cx.open_url(&url))
        });
        let header = panel(cx).gap_2().child(
            h_flex()
                .gap_2()
                .child(
                    div()
                        .when_some(state.tone(), |label, shade| {
                            label.text_color(tone(shade, cx))
                        })
                        .child(state.label()),
                )
                .children(ports)
                .child(div().flex_1())
                .children(field.map(|input| div().w(px(200.)).child(Input::new(&input).small())))
                .child(
                    button("start", Lucide::Play, t!("start").into())
                        .primary()
                        .off_if(state.active())
                        .on_click(cx.listener(|this, _, _, cx| this.start(cx))),
                )
                .child(
                    button("stop", Lucide::Square, t!("stop").into())
                        .off_if(!state.active() || state == State::Stopping)
                        .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                )
                .child(
                    button("restart", Lucide::RotateCw, t!("restart").into())
                        .off_if(!state.active() || state == State::Stopping)
                        .on_click(cx.listener(|this, _, _, cx| this.restart(cx))),
                )
                .child(
                    button("copy", Lucide::Copy, t!("copy_output").into())
                        .off_if(self.lines.is_empty())
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(this.text()));
                        })),
                )
                .child(
                    button("clear", Lucide::Trash, t!("clear").into())
                        .off_if(self.lines.is_empty())
                        .on_click(cx.listener(|this, _, _, cx| this.clear(cx))),
                ),
        );
        // The width of the list is taken from one row.
        let widest = (0..shown.len()).max_by_key(|&at| self.lines[shown[at]].text.len());
        let console = uniform_list(
            "console",
            shown.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .filter_map(|at| this.row(*shown.get(at)?, cx))
                    .collect()
            }),
        )
        .with_width_from_item(widest)
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .track_scroll(&self.scroll)
        .flex_1()
        .font_family(cx.theme().mono_font_family.clone())
        .text_sm();
        if self.bare {
            return v_flex().size_full().child(console).into_any_element();
        }
        v_flex()
            .size_full()
            .gap_2()
            .child(
                header.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(self.project.display().to_string()),
                ),
            )
            .child(panel(cx).flex_1().min_h_0().child(console))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui's `test` would shadow the standard one.
    use super::issue;

    #[test]
    fn counts_log_levels_and_build_messages() {
        assert_eq!(issue("fail: Microsoft.X[0]"), Some((true, false)));
        assert_eq!(issue("warn: Microsoft.X[0]"), Some((false, false)));
        assert_eq!(
            issue("a.cs(1,2): error CS1002: ; expected"),
            Some((true, true))
        );
        assert_eq!(
            issue("a.cs(1,2): warning CS8600: null"),
            Some((false, true))
        );
        assert_eq!(issue("    0 Warning(s)"), None);
        assert_eq!(issue("info: failed: no"), None);
    }
}
