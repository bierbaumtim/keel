//! Pages about all repositories at once: searching their files, and what was
//! committed lately.

use crate::worker;
use std::collections::{BTreeMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::pagination::Pagination;
use gpui_kit::component::tab::{Tab as TabItem, TabBar};
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::*;
use keel_git::{Commit, Git, MAX_MATCHES, MAX_RECENT, Match, run_pool};
use rust_i18n::t;

use super::Keel;
use super::bar::{ActionBar, Btn, click};
use super::cleanup::folder;
use super::repo::Reveal;
use super::shell::Tab;
use super::style::{Lucide, RowHover as _, clickable, icon, loading, nothing, panel};
use crate::redact;

const ROW: f32 = 24.;
const PERIODS: [u32; 3] = [1, 7, 30];
/// Rows on one page of the activity.
const PAGE: usize = 100;

/// `200+` where reading stopped at `most`.
fn counted(found: usize, most: usize) -> String {
    let more = if found >= most { "+" } else { "" };
    format!("{found}{more}")
}

type PerRepo<T> = Vec<(PathBuf, Result<Vec<T>, String>)>;

pub(super) struct Across {
    pub(super) query: Entity<InputState>,
    /// What was searched for.
    searched: Option<String>,
    pub(super) hits: PerRepo<Match>,
    search_left: usize,
    search_cancel: Arc<AtomicBool>,
    search_generation: u64,
    /// The hidden values among the matches are shown.
    revealed: bool,
    /// Which of [`PERIODS`].
    period: usize,
    pub(super) commits: Option<PerRepo<Commit>>,
    commits_left: usize,
    commits_generation: u64,
    /// Repositories whose commits are folded away.
    collapsed: HashSet<PathBuf>,
    /// The page of the activity on display, from 0.
    page: usize,
    scroll: UniformListScrollHandle,
}

impl Across {
    pub(super) fn new(query: Entity<InputState>) -> Self {
        Self {
            query,
            searched: None,
            hits: Vec::new(),
            search_left: 0,
            search_cancel: Default::default(),
            search_generation: 0,
            revealed: false,
            period: 1,
            commits: None,
            commits_left: 0,
            commits_generation: 0,
            collapsed: HashSet::new(),
            page: 0,
            scroll: UniformListScrollHandle::new(),
        }
    }
}

/// `3 alice, 1 bob`, the busiest first.
fn authors(commits: &[Commit]) -> String {
    let mut counts = BTreeMap::new();
    for commit in commits {
        *counts.entry(commit.author.as_str()).or_insert(0usize) += 1;
    }
    let mut counts: Vec<_> = counts.into_iter().collect();
    counts.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
    let named: Vec<String> = counts
        .iter()
        .map(|(author, count)| format!("{count} {author}"))
        .collect();
    named.join(", ")
}

/// The repository, and which of its entries; `None` for its heading.
type Place = (usize, Option<usize>);

fn places<T>(per_repo: &PerRepo<T>, collapsed: &HashSet<PathBuf>) -> Vec<Place> {
    per_repo
        .iter()
        .enumerate()
        .flat_map(|(repo, (path, entries))| {
            let count = match entries {
                Ok(entries) if !collapsed.contains(path) => entries.len(),
                _ => 0,
            };
            std::iter::once((repo, None)).chain((0..count).map(move |at| (repo, Some(at))))
        })
        .collect()
}

/// How many pages there are, which one `chosen` comes to, and its rows. A page
/// that begins inside a repository names it again.
fn page_of(places: &[Place], chosen: usize) -> (usize, usize, Vec<Place>) {
    let pages = places.len().div_ceil(PAGE).max(1);
    let page = chosen.min(pages - 1);
    let mut shown: Vec<Place> = places
        .iter()
        .skip(page * PAGE)
        .take(PAGE)
        .copied()
        .collect();
    if let Some(&(repo, Some(_))) = shown.first() {
        shown.insert(0, (repo, None));
    }
    (pages, page, shown)
}

fn line(id: (&'static str, usize)) -> Stateful<Div> {
    h_flex()
        .id(id)
        .w_full()
        .h(px(ROW))
        .px_2()
        .gap_2()
        .rounded_md()
        .whitespace_nowrap()
}

fn heading(
    position: usize,
    fold: Option<Icon>,
    path: &Path,
    note: String,
    cx: &App,
) -> Stateful<Div> {
    line(("heading", position))
        .font_weight(FontWeight::BOLD)
        .children(fold)
        .child(folder(path))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::NORMAL)
                .text_color(cx.theme().muted_foreground)
                .child(note),
        )
}

impl Keel {
    /// Reads something of each repository in the background; `take` gets the
    /// answers one by one.
    pub(super) fn gather<T: Send + 'static>(
        &mut self,
        paths: Vec<PathBuf>,
        cancel: Arc<AtomicBool>,
        read: impl Fn(&Git, &Path) -> T + Send + Sync + 'static,
        mut take: impl FnMut(&mut Self, PathBuf, T) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(git) = self.git().map(|git| git.cancellable(cancel.clone())) else {
            return;
        };
        let jobs = self.config.jobs();
        let (sender, receiver) = async_channel::unbounded();
        worker::spawn(move || {
            run_pool(paths, jobs, |path| {
                if !cancel.load(Ordering::Relaxed) {
                    let result = read(&git, &path);
                    let _ = sender.send_blocking((path, result));
                }
            });
        });
        cx.spawn(async move |this, cx| {
            while let Ok((path, result)) = receiver.recv().await {
                let taken = this.update(cx, |this, cx| {
                    take(this, path, result);
                    cx.notify();
                });
                if taken.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn all_repos(&self) -> Vec<PathBuf> {
        self.rows.iter().map(|row| row.entry.path.clone()).collect()
    }

    pub(super) fn search_all(&mut self, cx: &mut Context<Self>) {
        let text = self.across.query.read(cx).value().to_string();
        if text.trim().is_empty() || self.git().is_none() {
            return;
        }
        // Whatever is still running answers a question no longer asked.
        self.across.search_cancel.store(true, Ordering::Relaxed);
        self.across.search_cancel = Default::default();
        self.across.search_generation += 1;
        let generation = self.across.search_generation;
        let paths = self.all_repos();
        self.across.search_left = paths.len();
        self.across.hits.clear();
        self.across.revealed = false;
        self.across.searched = Some(text.clone());
        self.gather(
            paths,
            self.across.search_cancel.clone(),
            move |git, repo| git.grep(repo, &text),
            move |this, repo, result| {
                if this.across.search_generation != generation {
                    return;
                }
                this.across.search_left -= 1;
                if result.as_ref().is_ok_and(Vec::is_empty) {
                    return;
                }
                let at = this.across.hits.partition_point(|(other, _)| *other < repo);
                this.across.hits.insert(at, (repo, result));
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn read_activity(&mut self, cx: &mut Context<Self>) {
        if self.git().is_none() {
            return;
        }
        self.across.commits_generation += 1;
        let generation = self.across.commits_generation;
        #[allow(
            clippy::indexing_slicing,
            reason = "`period` is only set by the tabs made from `PERIODS`"
        )]
        let days = PERIODS[self.across.period];
        let paths = self.all_repos();
        self.across.commits_left = paths.len();
        self.across.commits = Some(Vec::new());
        self.across.page = 0;
        self.gather(
            paths,
            Default::default(),
            move |git, repo| git.recent(repo, days),
            move |this, repo, result| {
                if this.across.commits_generation != generation {
                    return;
                }
                this.across.commits_left -= 1;
                if result.as_ref().is_ok_and(Vec::is_empty) {
                    return;
                }
                if let Some(commits) = &mut this.across.commits {
                    let at = commits.partition_point(|(other, _)| *other < repo);
                    commits.insert(at, (repo, result));
                }
            },
            cx,
        );
        cx.notify();
    }

    fn reveal(&mut self, repo: PathBuf, what: Reveal, window: &mut Window, cx: &mut Context<Self>) {
        self.reveal = Some((repo.clone(), what));
        self.open_tab(Tab::Repo(repo), window, cx);
    }

    fn hit_row(&self, position: usize, place: Place, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (repo, hit) = place;
        let (path, hits) = self.across.hits.get(repo)?;
        let Some(at) = hit else {
            let note = match hits {
                Ok(hits) => t!("n_matches", n = counted(hits.len(), MAX_MATCHES)).to_string(),
                Err(error) => error.trim().to_owned(),
            };
            return Some(heading(position, None, path, note, cx).into_any_element());
        };
        let hit = hits.as_ref().ok()?.get(at)?;
        let (repo, file) = (path.clone(), hit.path.clone());
        let text = match redact::rule(&hit.path, &self.config.redact_patterns) {
            Some(rule) if !self.across.revealed => redact::line(rule, &hit.text),
            _ => hit.text.clone(),
        };
        Some(
            line(("hit", position))
                .cursor_pointer()
                .row_hover(false, cx)
                .child(
                    div()
                        .w(px(280.))
                        .flex_shrink_0()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{}:{}", hit.path.display(), hit.line)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_sm()
                        .child(text),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.reveal(repo.clone(), Reveal::File(file.clone()), window, cx);
                }))
                .into_any_element(),
        )
    }

    pub(super) fn search_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let places = places(&self.across.hits, &HashSet::new());
        let body = if places.is_empty() {
            match (&self.across.searched, self.across.search_left) {
                (None, _) => nothing(Lucide::Search, t!("search_hint")).into_any_element(),
                (Some(_), 0) => nothing(Lucide::Search, t!("no_matches")).into_any_element(),
                _ => div().into_any_element(),
            }
        } else {
            uniform_list(
                "hits",
                places.len(),
                cx.processor(move |this, range: Range<usize>, _, cx| {
                    range
                        .filter_map(|at| this.hit_row(at, *places.get(at)?, cx))
                        .collect()
                }),
            )
            .size_full()
            .into_any_element()
        };
        let secret = self.across.hits.iter().any(|(_, hits)| {
            hits.iter()
                .flatten()
                .any(|hit| redact::rule(&hit.path, &self.config.redact_patterns).is_some())
        });
        let revealed = self.across.revealed;
        let (found, repos) = self
            .across
            .hits
            .iter()
            .fold((0, 0), |(found, repos), (_, hits)| {
                let n = hits.as_ref().map_or(0, Vec::len);
                (found + n, repos + usize::from(n > 0))
            });
        let summary = if self.across.search_left > 0 {
            t!("repos_left", n = self.across.search_left).to_string()
        } else if self.across.searched.is_some() {
            t!(
                "search_summary",
                n = found,
                repos = repos,
                total = self.across.hits.len()
            )
            .to_string()
        } else {
            String::new()
        };
        let query = self.across.query.clone();
        let mut bar = ActionBar::new("search-actions")
            .custom(None, move |_, _| {
                div()
                    .w(px(360.))
                    .child(Input::new(&query))
                    .into_any_element()
            })
            .button(
                Btn::new("search-all", click(cx, |this, _, cx| this.search_all(cx)))
                    .icon(icon(Lucide::Search))
                    .text(t!("search_all").to_string())
                    .primary(),
            )
            .spacer()
            .custom(None, move |_, cx| {
                div()
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .text_color(cx.theme().muted_foreground)
                    .child(summary.clone())
                    .into_any_element()
            });
        if secret {
            bar = bar.button(
                Btn::new(
                    "reveal-hits",
                    click(cx, |this, _, cx| {
                        this.across.revealed = !this.across.revealed;
                        cx.notify();
                    }),
                )
                .icon(icon(Lucide::Eye))
                .text(t!("reveal_values").to_string())
                .selected(revealed),
            );
        }
        v_flex()
            .size_full()
            .gap_2()
            .child(panel(cx).child(bar))
            .child(panel(cx).flex_1().min_h_0().child(body))
            .into_any_element()
    }

    fn commit_line(
        &self,
        position: usize,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (repo, commit) = place;
        let (path, commits) = self.across.commits.as_ref()?.get(repo)?;
        let Some(at) = commit else {
            let note = match commits {
                Ok(commits) => format!(
                    "{} · {}",
                    t!("n_commits", n = counted(commits.len(), MAX_RECENT)),
                    authors(commits)
                ),
                Err(error) => error.trim().to_owned(),
            };
            let chevron = match self.across.collapsed.contains(path) {
                true => Lucide::ChevronRight,
                false => Lucide::ChevronDown,
            };
            let folded = path.clone();
            return Some(
                heading(position, Some(icon(chevron)), path, note, cx)
                    .cursor_pointer()
                    .row_hover(false, cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.across.collapsed.remove(&folded) {
                            this.across.collapsed.insert(folded.clone());
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        };
        let commit = commits.as_ref().ok()?.get(at)?;
        let muted = cx.theme().muted_foreground;
        let (repo, oid, subject) = (path.clone(), commit.oid.clone(), commit.subject.clone());
        Some(
            line(("commit", position))
                // Under its repository's name, past the chevron.
                .pl(px(32.))
                .cursor_pointer()
                .row_hover(false, cx)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(commit.subject.clone()),
                )
                .child(div().text_color(muted).child(commit.author.clone()))
                .child(
                    div()
                        .text_color(muted)
                        .child(super::repo::date(commit.time)),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    let what = Reveal::Commit(oid.clone(), subject.clone());
                    this.reveal(repo.clone(), what, window, cx);
                }))
                .into_any_element(),
        )
    }

    pub(super) fn activity_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        // On the first showing, also of a tab kept from the last start.
        if self.across.commits.is_none() {
            self.read_activity(cx);
        }
        let places = match &self.across.commits {
            Some(commits) => places(commits, &self.across.collapsed),
            None => Vec::new(),
        };
        let (pages, page, places) = page_of(&places, self.across.page);
        let view = cx.entity();
        let pager = (pages > 1).then(|| {
            Pagination::new("activity-pages")
                .total_pages(pages)
                .current_page(page + 1)
                .on_click(move |page, _, cx| {
                    view.update(cx, |this, cx| {
                        this.across.page = page - 1;
                        this.across.scroll.scroll_to_item(0, ScrollStrategy::Top);
                        cx.notify();
                    })
                })
        });
        let body = if places.is_empty() {
            match self.across.commits_left {
                0 => nothing(Lucide::GitCommitHorizontal, t!("no_activity")).into_any_element(),
                _ => div().into_any_element(),
            }
        } else {
            uniform_list(
                "activity",
                places.len(),
                cx.processor(move |this, range: Range<usize>, _, cx| {
                    range
                        .filter_map(|at| this.commit_line(at, *places.get(at)?, cx))
                        .collect()
                }),
            )
            .track_scroll(&self.across.scroll)
            .size_full()
            .into_any_element()
        };
        let labels = [t!("last_day"), t!("last_week"), t!("last_month")];
        let bar = h_flex()
            .gap_2()
            .child(
                TabBar::new("period")
                    .segmented()
                    .selected_index(self.across.period)
                    .on_click(cx.listener(|this, index: &usize, _, cx| {
                        this.across.period = *index;
                        this.read_activity(cx);
                    }))
                    .children(
                        labels
                            .map(|label| TabItem::new().cursor_pointer().label(label.to_string())),
                    ),
            )
            .child(
                clickable("reread-activity")
                    .icon(icon(Lucide::RotateCw))
                    .tooltip(t!("refresh").to_string())
                    .accessibility_label(t!("refresh").to_string())
                    .on_click(cx.listener(|this, _, _, cx| this.read_activity(cx))),
            )
            .child(
                clickable("collapse-all")
                    .icon(icon(Lucide::ChevronsDownUp))
                    .label(t!("collapse_all").to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(commits) = &this.across.commits {
                            let all = commits.iter().map(|(path, _)| path.clone());
                            this.across.collapsed.extend(all);
                        }
                        this.across.page = 0;
                        cx.notify();
                    })),
            )
            .child(
                clickable("expand-all")
                    .icon(icon(Lucide::ChevronsUpDown))
                    .label(t!("expand_all").to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.across.collapsed.clear();
                        this.across.page = 0;
                        cx.notify();
                    })),
            )
            .children(
                (self.across.commits_left > 0)
                    .then(|| loading(t!("repos_left", n = self.across.commits_left).to_string())),
            );
        v_flex()
            .size_full()
            .gap_2()
            .child(panel(cx).child(bar))
            .child(
                panel(cx)
                    .flex_1()
                    .min_h_0()
                    .child(div().flex_1().min_h_0().overflow_hidden().child(body))
                    .children(pager.map(|pager| h_flex().justify_center().pt_1().child(pager))),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui's `test` would shadow the standard one.
    use super::{Commit, PAGE, authors, page_of, places};

    #[test]
    fn counts_authors_and_places_rows_under_their_repository() {
        let by = |author: &str| Commit {
            oid: String::new(),
            parents: Vec::new(),
            author: author.into(),
            email: String::new(),
            time: 0,
            subject: String::new(),
        };
        assert_eq!(authors(&[by("b"), by("a"), by("a")]), "2 a, 1 b");
        let repos = vec![
            ("x".into(), Ok(vec![by("a")])),
            ("y".into(), Err("broken".to_owned())),
        ];
        let none = Default::default();
        assert_eq!(places(&repos, &none), [(0, None), (0, Some(0)), (1, None)]);
        let folded = ["x".into()].into();
        assert_eq!(places(&repos, &folded), [(0, None), (1, None)]);

        let long = vec![("x".into(), Ok(vec![by("a"); PAGE]))];
        let all = places(&long, &none);
        assert_eq!(page_of(&all, 0).0, 2);
        // Past the end is the last page, under its repository's name.
        assert_eq!(
            page_of(&all, 9),
            (2, 1, vec![(0, None), (0, Some(PAGE - 1))])
        );
        assert_eq!(page_of(&[], 0), (1, 0, Vec::new()));
    }
}
