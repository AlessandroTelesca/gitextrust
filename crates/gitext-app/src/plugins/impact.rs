//! "Impact Graph" (GE's `FormImpact`, `ImpactControl` and `ImpactLoader`): the lines every
//! author added and deleted, week by week, as ribbons of blocks. A window of its own, filled
//! while git reads the history, newest first.
//!
//! As GE: a week is a column, its authors are stacked with the most changed lines on top, a
//! block is `ln(lines)^1.5 * 4` high and the highest column fills 90 % of the window. A week
//! starts on Monday (GE takes the locale's first day).

use gitext_i18n::{tr, trf};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::epaint::Mesh;
use egui::{
    Align2, Context, FontId, Pos2, ProgressBar, Rect, ScrollArea, Sense, Shape, Stroke, Ui, pos2,
    vec2,
};
use gitext_git::{
    CancelToken, GitError, GitRunner, ImpactCommit, impact_commit_count, list_submodules,
    read_impact,
};
use gitext_ui::theme::palette;
use gitext_ui::widgets;

use super::grouped;
use super::job::{Job, Report};
use crate::GitExtApp;
use crate::branch_dialogs::error_line;
use crate::fmt;

const BLOCK: f32 = 60.0;
const TRANSITION: f32 = 50.0;
const COLUMN: f32 = BLOCK + TRANSITION;
/// Between the blocks of a column, before scaling.
const GAP: f32 = 2.0;
/// A block at least this high takes its number (GE's line font size times 1.5).
const LABELLED: f32 = 15.0;
/// How many straight pieces a curve between two weeks is drawn with.
const PIECES: u32 = 12;
/// How often the commits read are told, and the graph laid out again while they come.
const EVERY: Duration = Duration::from_millis(200);
const LAYOUT_EVERY: Duration = Duration::from_millis(700);

pub(super) fn run(app: &mut GitExtApp, ctx: &Context) {
    let Some(repo) = &app.repo else {
        return;
    };
    let info = repo.info.clone();
    let runner = app.plugin_target(ctx).runner;
    app.windows.open_impact(ctx, &info, runner);
}

/// The days from 1970-01-01 to `YYYY-MM-DD` (Howard Hinnant's `days_from_civil`).
fn days(date: &str) -> Option<i64> {
    let mut parts = date.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let month = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * month + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// The Monday of the week of `day`; 1970-01-01 was a Thursday.
fn monday(day: i64) -> i64 {
    day - (day + 3).rem_euclid(7)
}

fn date(day: i64) -> String {
    fmt::format_civil(day * 86_400, 0)[..10].to_owned()
}

/// What GE's `AddIntermediateEmptyWeeks` and its stacking make of the commits.
#[derive(Default)]
struct Graph {
    /// In the order they are first met, newest commit first. Drawn from the last one on.
    authors: Vec<Author>,
    named: HashMap<String, usize>,
    /// Changed lines by week and author.
    weeks: BTreeMap<i64, HashMap<usize, u64>>,
}

struct Author {
    name: String,
    commits: u64,
    /// Added and deleted lines.
    changed: u64,
}

impl Graph {
    fn add(&mut self, commit: &ImpactCommit) {
        let Some(day) = days(&commit.day) else {
            return;
        };
        let author = match self.named.get(&commit.author) {
            Some(&at) => at,
            None => {
                let at = self.authors.len();
                self.named.insert(commit.author.clone(), at);
                self.authors.push(Author {
                    name: commit.author.clone(),
                    commits: 0,
                    changed: 0,
                });
                at
            }
        };
        let changed = commit.added + commit.deleted;
        self.authors[author].commits += 1;
        self.authors[author].changed += changed;
        let week = self.weeks.entry(monday(day)).or_default();
        *week.entry(author).or_default() += changed;
    }

    /// Where the blocks are, in unscaled heights.
    fn lay_out(&self) -> Layout {
        // The first and last week of each author: in between it has a block in every week.
        let mut spans: Vec<Option<(usize, usize)>> = vec![None; self.authors.len()];
        for (column, week) in self.weeks.values().enumerate() {
            for &author in week.keys() {
                let span = spans[author].get_or_insert((column, column));
                span.1 = column;
            }
        }
        let mut columns: Vec<Vec<(usize, u64)>> = vec![Vec::new(); self.weeks.len()];
        for (column, week) in self.weeks.values().enumerate() {
            columns[column] = week.iter().map(|(&a, &c)| (a, c)).collect();
        }
        for (author, span) in spans.iter().enumerate() {
            let Some((first, last)) = *span else {
                continue;
            };
            for (column, week) in self.weeks.values().enumerate().take(last).skip(first + 1) {
                if !week.contains_key(&author) {
                    columns[column].push((author, 0));
                }
            }
        }
        let mut ribbons: Vec<Ribbon> = spans
            .iter()
            .map(|span| Ribbon {
                first: span.map_or(0, |s| s.0),
                blocks: Vec::new(),
            })
            .collect();
        let mut heights = Vec::with_capacity(columns.len());
        for column in &mut columns {
            column.sort_by(|a, b| {
                b.1.cmp(&a.1)
                    .then_with(|| self.authors[a.0].name.cmp(&self.authors[b.0].name))
            });
            let mut y = 0.0;
            for &(author, changed) in column.iter() {
                let height = block_height(changed);
                ribbons[author].blocks.push(Block {
                    top: y,
                    height,
                    changed,
                });
                y += height + GAP;
            }
            heights.push(y);
        }
        Layout {
            weeks: self.weeks.keys().copied().collect(),
            highest: heights.iter().copied().fold(0.0, f32::max),
            heights,
            ribbons,
        }
    }
}

fn block_height(changed: u64) -> f32 {
    ((changed.max(1) as f64).ln().powf(1.5) * 4.0)
        .round()
        .max(1.0) as f32
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Block {
    top: f32,
    height: f32,
    changed: u64,
}

/// The blocks of one author, a week each from `first` on.
struct Ribbon {
    first: usize,
    blocks: Vec<Block>,
}

#[derive(Default)]
struct Layout {
    /// The Monday of each column.
    weeks: Vec<i64>,
    /// How high each column is.
    heights: Vec<f32>,
    highest: f32,
    /// By author.
    ribbons: Vec<Ribbon>,
}

/// A point of a ribbon: across, and its upper and lower edge.
type Edge = (f32, f32, f32);

/// GE's Bezier between two blocks, at `t`: both edges have the same control points across.
fn curve(t: f32, from: Edge, to: Edge) -> Edge {
    let half = from.0 + TRANSITION / 2.0;
    let u = 1.0 - t;
    let x = u * u * u * from.0 + 3.0 * t * u * half + t * t * t * to.0;
    let s = t * t * (3.0 - 2.0 * t);
    (
        x,
        from.1 + (to.1 - from.1) * s,
        from.2 + (to.2 - from.2) * s,
    )
}

impl Layout {
    fn width(&self) -> f32 {
        (self.weeks.len() as f32 * COLUMN - TRANSITION).max(0.0)
    }

    fn scale(&self, height: f32) -> f32 {
        if self.highest > 0.0 {
            0.9 * height / self.highest
        } else {
            1.0
        }
    }

    /// The outline of `ribbon` over the columns `shown`, scaled.
    fn edges(&self, ribbon: &Ribbon, shown: (usize, usize), scale: f32) -> Vec<Edge> {
        let end = ribbon.first + ribbon.blocks.len();
        let from = shown.0.saturating_sub(1).max(ribbon.first);
        let to = (shown.1 + 1).min(end);
        let edge = |column: usize, x: f32| {
            let block = ribbon.blocks[column - ribbon.first];
            let top = block.top * scale;
            (
                column as f32 * COLUMN + x,
                top,
                top + (block.height * scale).max(1.0),
            )
        };
        let mut edges = Vec::new();
        for column in from..to {
            edges.push(edge(column, 0.0));
            edges.push(edge(column, BLOCK));
            if column + 1 < to {
                let (a, b) = (edge(column, BLOCK), edge(column + 1, 0.0));
                for piece in 1..PIECES {
                    edges.push(curve(piece as f32 / PIECES as f32, a, b));
                }
            }
        }
        edges
    }

    /// The authors whose ribbon is at `at`, from the point (0, 0) of the graph.
    fn author_at(&self, at: Pos2, height: f32) -> Option<usize> {
        if at.x < 0.0 {
            return None;
        }
        let scale = self.scale(height);
        let column = (at.x / COLUMN) as usize;
        // Drawn from the last on: the first one met is on top.
        self.ribbons.iter().position(|ribbon| {
            let edges = self.edges(ribbon, (column, column + 1), scale);
            edges.windows(2).any(|pair| {
                let (a, b) = (pair[0], pair[1]);
                if at.x < a.0 || at.x > b.0 {
                    return false;
                }
                let part = if b.0 > a.0 {
                    (at.x - a.0) / (b.0 - a.0)
                } else {
                    0.0
                };
                let top = a.1 + (b.1 - a.1) * part;
                let bottom = a.2 + (b.2 - a.2) * part;
                at.y >= top && at.y <= bottom
            })
        })
    }
}

/// The colour of an author, the same every time.
fn hash(name: &str) -> u64 {
    // FNV-1a.
    name.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

enum News {
    Total(usize),
    Commits(Vec<ImpactCommit>),
    Failed(String),
    Done,
}

/// The commits of the repositories `runners`, in portions.
fn read(runners: &[GitRunner], cancel: &CancelToken, tell: &mut dyn FnMut(News)) {
    let mut all = || -> Result<(), GitError> {
        let mut total = 0;
        for runner in runners {
            total += impact_commit_count(runner, cancel)?;
        }
        tell(News::Total(total));
        for runner in runners {
            let mut portion = Vec::new();
            let mut told = Instant::now();
            read_impact(runner, cancel, &mut |commit| {
                portion.push(commit);
                if told.elapsed() >= EVERY {
                    told = Instant::now();
                    tell(News::Commits(std::mem::take(&mut portion)));
                }
            })?;
            tell(News::Commits(portion));
        }
        Ok(())
    };
    match all() {
        Ok(()) => tell(News::Done),
        Err(GitError::Cancelled) => {}
        Err(e) => tell(News::Failed(e.to_string())),
    }
}

/// The commits of a set of repositories: read once.
#[derive(Default)]
struct Source {
    job: Option<Job<News>>,
    commits: Vec<ImpactCommit>,
    total: usize,
    finished: bool,
    stopped: bool,
    started: bool,
}

impl Source {
    fn start(
        &mut self,
        runners: Vec<GitRunner>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<(), String> {
        self.started = true;
        self.job = Some(Job::start("git-impact", wake, move |cancel, tell| {
            read(&runners, cancel, tell);
        })?);
        Ok(())
    }

    fn is_reading(&self) -> bool {
        !self.stopped && self.job.as_ref().is_some_and(Job::is_running)
    }
}

pub(crate) struct ImpactWindow {
    work_tree: PathBuf,
    bare: bool,
    runner: GitRunner,
    wake: Arc<dyn Fn() + Send + Sync>,
    main: Source,
    submodules: Source,
    with_submodules: bool,
    graph: Graph,
    layout: Layout,
    /// The graph has commits the layout does not show yet, and when it was laid out.
    stale: bool,
    laid_out: Option<Instant>,
    selected: Option<String>,
    error: Option<String>,
}

impl ImpactWindow {
    pub(crate) fn new(
        runner: GitRunner,
        root: &Path,
        bare: bool,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let mut window = Self {
            work_tree: root.to_owned(),
            bare,
            runner,
            wake,
            main: Source::default(),
            submodules: Source::default(),
            with_submodules: false,
            graph: Graph::default(),
            layout: Layout::default(),
            stale: false,
            laid_out: None,
            selected: None,
            error: None,
        };
        let runners = vec![window.runner.clone()];
        let started = window.main.start(runners, Arc::clone(&window.wake));
        window.error = started.err();
        window
    }

    pub(crate) fn work_tree(&self) -> &Path {
        &self.work_tree
    }

    pub(crate) fn cancel(&self) {
        for source in [&self.main, &self.submodules] {
            if let Some(job) = &source.job {
                job.cancel();
            }
        }
    }

    pub(crate) fn is_reading(&self) -> bool {
        self.main.is_reading() || (self.with_submodules && self.submodules.is_reading())
    }

    /// The graph anew, of what was read so far.
    fn rebuild(&mut self) {
        self.graph = Graph::default();
        for commit in &self.main.commits {
            self.graph.add(commit);
        }
        if self.with_submodules {
            for commit in &self.submodules.commits {
                self.graph.add(commit);
            }
        }
        self.stale = true;
        self.laid_out = None;
    }

    fn include_submodules(&mut self) {
        if self.with_submodules && !self.submodules.started && !self.bare {
            // The initialised submodules of this repository, as GE.
            let listed = list_submodules(&self.runner).unwrap_or_default();
            let runners = listed
                .into_iter()
                .map(|s| self.work_tree.join(s.path))
                .filter(|dir| dir.join(".git").exists())
                .map(|dir| self.runner.in_dir(dir))
                .collect();
            let started = self.submodules.start(runners, Arc::clone(&self.wake));
            self.error = started.err();
        }
        self.selected = None;
        self.rebuild();
    }

    pub(crate) fn poll(&mut self) {
        for (source, shown) in [
            (&mut self.main, true),
            (&mut self.submodules, self.with_submodules),
        ] {
            while let Some(job) = &mut source.job {
                match job.poll() {
                    Report::News(News::Total(total)) => source.total = total,
                    Report::News(News::Commits(commits)) => {
                        if shown {
                            for commit in &commits {
                                self.graph.add(commit);
                            }
                            self.stale |= !commits.is_empty();
                        }
                        source.commits.extend(commits);
                    }
                    Report::News(News::Failed(error)) => self.error = Some(error),
                    Report::News(News::Done) => {
                        source.finished = true;
                        self.stale = true;
                        self.laid_out = None;
                    }
                    Report::Running => break,
                    Report::Over => source.job = None,
                }
            }
        }
        let due = self.laid_out.is_none_or(|at| at.elapsed() >= LAYOUT_EVERY);
        if self.stale && (due || !self.is_reading()) {
            self.layout = self.graph.lay_out();
            self.stale = false;
            self.laid_out = Some(Instant::now());
        }
    }

    /// The row above the graph: the author under the pointer, the progress, the submodules.
    fn header(&mut self, ui: &mut Ui) {
        let p = palette();
        ui.horizontal(|ui| {
            ui.set_height(24.0);
            let selected = self.selected.as_ref();
            let author = selected.and_then(|name| self.graph.named.get(name));
            if let Some(author) = author.map(|&at| &self.graph.authors[at]) {
                let (swatch, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                ui.painter()
                    .rect_filled(swatch, 0.0, p.author(hash(&author.name)));
                ui.painter().rect_stroke(
                    swatch,
                    0.0,
                    Stroke::new(1.0, p.border),
                    egui::StrokeKind::Inside,
                );
                ui.label(trf(
                    "{0} ({1} Commits, {2} Changed Lines)",
                    &[&author.name, &author.commits, &author.changed],
                ));
            }
            let right = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(right, |ui| {
                ui.add_space(8.0);
                let tick =
                    egui::Checkbox::new(&mut self.with_submodules, tr("Including submodules"));
                if ui.add_enabled(!self.bare, tick).changed() {
                    self.include_submodules();
                }
                if self.is_reading() {
                    if ui.button(tr("Cancel")).clicked() {
                        self.cancel();
                        self.main.stopped = true;
                        self.submodules.stopped = true;
                        self.laid_out = None;
                    }
                    let source = if self.main.is_reading() {
                        &self.main
                    } else {
                        &self.submodules
                    };
                    let (done, total) = (source.commits.len(), source.total);
                    let part = done as f32 / total.max(1) as f32;
                    ui.label(trf(
                        "Loading... {0} of {1} commits",
                        &[&grouped(done as u64), &grouped(total as u64)],
                    ));
                    ui.add(ProgressBar::new(part).desired_width(120.0));
                } else if self.main.stopped && !self.main.finished {
                    ui.label(trf(
                        "Cancelled: the newest {0} of {1} commits.",
                        &[
                            &grouped(self.main.commits.len() as u64),
                            &grouped(self.main.total as u64),
                        ],
                    ));
                }
            });
        });
    }

    fn graph(&mut self, ui: &mut Ui) {
        let height = (ui.available_height() - ui.spacing().scroll.allocated_width()).max(50.0);
        ui.style_mut().always_scroll_the_only_direction = true;
        let area = ScrollArea::horizontal()
            .id_salt("impact_graph")
            // As GE: the newest week is in sight, and stays while the older ones come in.
            .stick_to_right(true)
            .auto_shrink([false, false]);
        widgets::scroll_area(ui, area, |ui| {
            let layout = &self.layout;
            let width = layout.width().max(ui.available_width());
            let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            let summary = trf(
                "Impact graph: {0} authors, {1} weeks",
                &[&self.graph.authors.len(), &layout.weeks.len()],
            );
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Image, true, summary.clone())
            });
            if let Some(at) = response.hover_pos()
                && let Some(author) = layout.author_at((at - rect.min).to_pos2(), height)
                && let Some(author) = self.graph.authors.get(author)
                && self.selected.as_ref() != Some(&author.name)
            {
                self.selected = Some(author.name.clone());
                ui.ctx().request_repaint();
            }
            let selected = self
                .selected
                .as_ref()
                .and_then(|name| self.graph.named.get(name))
                .copied();
            paint(ui, rect, layout, &self.graph.authors, selected);
        });
    }

    pub(crate) fn show(&mut self, ui: &mut Ui) {
        self.header(ui);
        if let Some(error) = &self.error {
            error_line(ui, error);
        }
        if self.layout.weeks.is_empty() {
            ui.label(if self.is_reading() {
                tr("Loading...")
            } else {
                tr("No commits.")
            });
            return;
        }
        self.graph(ui);
    }
}

/// The graph in `rect`, what the clip rectangle shows of it.
fn paint(ui: &Ui, rect: Rect, layout: &Layout, authors: &[Author], selected: Option<usize>) {
    let p = palette();
    let painter = ui.painter_at(rect);
    let clip = painter.clip_rect();
    let column = |x: f32| ((x - rect.left()).max(0.0) / COLUMN) as usize;
    let shown = (
        column(clip.left()),
        (column(clip.right()) + 1).min(layout.weeks.len()),
    );
    let scale = layout.scale(rect.height());
    let at = |x: f32, y: f32| pos2(rect.left() + x, rect.top() + y);
    let visible = |ribbon: &Ribbon| {
        ribbon.first <= shown.1 && ribbon.first + ribbon.blocks.len() + 1 > shown.0
    };
    let ribbon = |index: usize| {
        let ribbon = &layout.ribbons[index];
        if !visible(ribbon) {
            return;
        }
        let Some(author) = authors.get(index) else {
            return;
        };
        let colour = p.author(hash(&author.name));
        let edges = layout.edges(ribbon, shown, scale);
        let mut mesh = Mesh::default();
        for (i, &(x, top, bottom)) in edges.iter().enumerate() {
            mesh.colored_vertex(at(x, top), colour);
            mesh.colored_vertex(at(x, bottom), colour);
            if i > 0 {
                let base = (i as u32 - 1) * 2;
                mesh.add_triangle(base, base + 1, base + 2);
                mesh.add_triangle(base + 1, base + 3, base + 2);
            }
        }
        painter.add(mesh);
        // The mesh is not anti-aliased, its edges are.
        let top: Vec<Pos2> = edges.iter().map(|&(x, top, _)| at(x, top)).collect();
        let bottom: Vec<Pos2> = edges.iter().map(|&(x, _, b)| at(x, b)).collect();
        if selected == Some(index) {
            let mut outline = top;
            outline.extend(bottom.into_iter().rev());
            painter.add(Shape::closed_line(outline, Stroke::new(2.0, p.text)));
        } else {
            painter.add(Shape::line(top, Stroke::new(1.0, colour)));
            painter.add(Shape::line(bottom, Stroke::new(1.0, colour)));
        }
    };
    for index in (0..layout.ribbons.len()).rev() {
        if selected != Some(index) {
            ribbon(index);
        }
    }
    if let Some(index) = selected.filter(|&i| i < layout.ribbons.len()) {
        ribbon(index);
    }
    let number = FontId::proportional(12.0);
    for ribbon in &layout.ribbons {
        if !visible(ribbon) {
            continue;
        }
        for (i, block) in ribbon.blocks.iter().enumerate() {
            let column = ribbon.first + i;
            let height = block.height * scale;
            if height <= LABELLED || column < shown.0 || column >= shown.1 {
                continue;
            }
            let centre = at(
                column as f32 * COLUMN + BLOCK / 2.0,
                block.top * scale + height / 2.0,
            );
            painter.text(
                centre,
                Align2::CENTER_CENTER,
                block.changed,
                number.clone(),
                p.author_text,
            );
        }
    }
    let week = FontId::proportional(10.0);
    for column in shown.0..shown.1 {
        let below = at(
            column as f32 * COLUMN + BLOCK / 2.0,
            layout.heights[column] * scale + 2.0,
        );
        painter.text(
            below,
            Align2::CENTER_TOP,
            date(layout.weeks[column]),
            week.clone(),
            p.text_muted,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(day: &str, author: &str, added: u64) -> ImpactCommit {
        ImpactCommit {
            day: day.to_owned(),
            author: author.to_owned(),
            added,
            deleted: 0,
        }
    }

    #[test]
    fn a_week_starts_on_monday() {
        assert_eq!(days("1970-01-01"), Some(0));
        assert_eq!(days("2000-03-01"), Some(11017));
        for (day, start) in [
            ("2026-12-20", "2026-12-14"),
            ("2026-12-21", "2026-12-21"),
            ("2026-12-27", "2026-12-21"),
            ("1969-12-31", "1969-12-29"),
            ("2024-03-01", "2024-02-26"),
        ] {
            assert_eq!(date(monday(days(day).unwrap())), start, "{day}");
        }
        assert_eq!(days("nonsense"), None);
    }

    #[test]
    fn weeks_stack_the_most_changed_on_top_and_bridge_the_gaps() {
        let mut graph = Graph::default();
        // Newest first, as git tells them.
        graph.add(&commit("2026-12-23", "Ann", 100));
        graph.add(&commit("2026-12-23", "Bo", 10));
        graph.add(&commit("2026-12-16", "Bo", 1));
        graph.add(&commit("2026-12-09", "Ann", 3));
        graph.add(&commit("2026-12-09", "Ann", 4));
        assert_eq!(graph.authors[0].name, "Ann");
        assert_eq!(
            (graph.authors[0].commits, graph.authors[0].changed),
            (3, 107)
        );
        assert_eq!(
            (graph.authors[1].commits, graph.authors[1].changed),
            (2, 11)
        );
        let layout = graph.lay_out();
        assert_eq!(layout.weeks.len(), 3);
        // Ann has a block in the middle week too, without a change, below Bo's.
        let ann = &layout.ribbons[0];
        assert_eq!(ann.first, 0);
        let changed: Vec<u64> = ann.blocks.iter().map(|b| b.changed).collect();
        assert_eq!(changed, [7, 0, 100]);
        assert_eq!(ann.blocks[1].height, 1.0);
        assert_eq!(ann.blocks[1].top, layout.ribbons[1].blocks[0].height + GAP);
        // ln(100)^1.5 * 4 = 39.5, ln(10)^1.5 * 4 = 13.98.
        assert_eq!(ann.blocks[2].height, 40.0);
        assert_eq!(layout.ribbons[1].first, 1);
        assert_eq!(layout.ribbons[1].blocks[1].top, 40.0 + GAP);
        assert_eq!(layout.highest, 40.0 + 14.0 + 2.0 * GAP);
        assert_eq!(layout.width(), 3.0 * BLOCK + 2.0 * TRANSITION);

        // The pointer finds them, also on the curve between two weeks.
        let height = layout.highest / 0.9;
        let at = |x, y| layout.author_at(pos2(x, y), height);
        assert_eq!(at(2.0 * COLUMN + 30.0, 10.0), Some(0));
        assert_eq!(at(2.0 * COLUMN + 30.0, 50.0), Some(1));
        assert_eq!(at(COLUMN + 30.0, 0.5), Some(1));
        assert_eq!(at(BLOCK + TRANSITION / 2.0, 3.0), Some(0));
        assert_eq!(at(10.0 * COLUMN, 10.0), None);
        assert_eq!(at(30.0, 200.0), None);
    }
}
