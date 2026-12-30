//! "Statistics" (GE's `FormGitStatistics`): commits per contributor, lines of code per
//! language and per type, and lines of test code, each with a pie chart. A window of its own;
//! the files of the commit HEAD points at are counted in the background.

use gitext_i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Context, ProgressBar, ScrollArea, Sense, Ui, vec2};
use gitext_git::{
    CancelToken, EntryKind, GitError, GitRunner, ObjectId, TreeEntry, commits_by_author,
    committed_files, read_blobs,
};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::widgets;

use super::job::{Job, Report};
use super::line_count::{Counts, Rules};
use super::pie::pie;
use super::{PluginSettings, grouped};
use crate::GitExtApp;
use crate::branch_dialogs::{error_line, group, labeled};
use crate::browse::display;
use crate::config::{Line, Prefs};
use crate::dialogs;

/// GE's defaults.
const CODE_FILES: &str = "*.c;*.cpp;*.cc;*.cxx;*.h;*.hpp;*.hxx;*.inl;*.idl;*.asm;*.inc;*.cs;\
                          *.xsd;*.wsdl;*.xml;*.htm;*.html;*.css;*.vbs;*.vb;*.fs;*.fsx;*.sql;\
                          *.aspx;*.asp;*.php;*.nav;*.pas;*.py;*.rb;*.js;*.jsm;*.ts;*.mk;*.java;\
                          *.os;*.bsl";
const IGNORED: &str = "/Debug;/Release;/obj;/bin;/lib";
/// Files read by one `cat-file`.
const BATCH: usize = 100;
/// How often the counts are told.
const EVERY: Duration = Duration::from_millis(150);
/// Height of a line of the legend.
const ROW: f32 = 18.0;
/// GE's width of the legend, `SplitterDistance`.
const LEGEND: f32 = 286.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StatisticsPrefs {
    pub(crate) code_files: String,
    /// Folders that end so are left out.
    pub(crate) ignored: String,
    pub(crate) ignore_submodules: bool,
}

impl Default for StatisticsPrefs {
    fn default() -> Self {
        Self {
            code_files: CODE_FILES.to_owned(),
            ignored: IGNORED.to_owned(),
            ignore_submodules: true,
        }
    }
}

impl Prefs for StatisticsPrefs {
    const FILE: &'static str = "plugin_statistics.txt";

    fn parse(text: &str) -> Self {
        let mut prefs = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key {
                "code_files" => value.clone_into(&mut prefs.code_files),
                "ignored" => value.clone_into(&mut prefs.ignored),
                "ignore_submodules" => prefs.ignore_submodules = value != "no",
                _ => {}
            }
        }
        prefs
    }

    fn lines(&self) -> Vec<Line> {
        let yes_no = if self.ignore_submodules { "yes" } else { "no" };
        vec![
            ("code_files", vec![self.code_files.clone()]),
            ("ignored", vec![self.ignored.clone()]),
            ("ignore_submodules", vec![yes_no.to_owned()]),
        ]
    }
}

pub(super) fn settings(ui: &mut Ui, settings: &mut PluginSettings) -> bool {
    let mut enter = false;
    let prefs = &mut settings.statistics;
    group(ui, tr("Statistics"), |ui| {
        for (caption, value) in [
            (tr("Code files"), &mut prefs.code_files),
            (tr("Directories to ignore (EndsWith)"), &mut prefs.ignored),
        ] {
            labeled(ui, caption, 190.0, |ui, label| {
                let width = ui.available_width().min(340.0);
                let size = vec2(width, metrics::TEXT_BOX_HEIGHT);
                let field = ui
                    .add_sized(size, widgets::text_box(value))
                    .labelled_by(label);
                enter |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            });
        }
        ui.checkbox(&mut prefs.ignore_submodules, tr("Ignore submodules"));
    });
    enter
}

pub(super) fn run(app: &mut GitExtApp, ctx: &Context) {
    let Some(repo) = &app.repo else {
        return;
    };
    let info = repo.info.clone();
    let prefs = app.plugins.settings.statistics.clone();
    let runner = app.plugin_target(ctx).runner;
    app.windows.open_statistics(ctx, &info, runner, prefs);
}

/// What is read for the window.
enum News {
    Commits(Vec<(String, u64)>),
    Lines {
        counts: Counts,
        done: usize,
        total: usize,
    },
    Failed(String),
}

/// The files to count: the path the rules see, the repository it is in and its blob.
struct Source {
    path: String,
    module: usize,
    id: ObjectId,
}

/// The files of HEAD that the rules count, those of the submodules after the others.
fn sources(
    runner: &GitRunner,
    work_tree: Option<&Path>,
    rules: &Rules,
    submodules: bool,
    cancel: &CancelToken,
) -> Result<(Vec<GitRunner>, Vec<Source>), GitError> {
    let mut modules = vec![runner.clone()];
    let mut all = Vec::new();
    let mut add = |module: usize, prefix: &str, entry: TreeEntry| {
        let path = format!("{prefix}{}", display(&entry.name));
        if entry.kind == EntryKind::Blob && rules.counts(&path) {
            all.push(Source {
                path,
                module,
                id: entry.id,
            });
        }
    };
    let mut linked = Vec::new();
    for entry in committed_files(runner, cancel)? {
        if entry.kind == EntryKind::Commit {
            linked.push(entry.name);
        } else {
            add(0, "", entry);
        }
    }
    if submodules && let Some(work_tree) = work_tree {
        for path in linked {
            let dir: PathBuf = work_tree.join(&path);
            // One that was never checked out has nothing to count.
            if !dir.join(".git").exists() {
                continue;
            }
            let module = runner.in_dir(dir);
            let prefix = format!("{}/", display(&path));
            for entry in committed_files(&module, cancel)? {
                add(modules.len(), &prefix, entry);
            }
            modules.push(module);
        }
    }
    Ok((modules, all))
}

fn read(
    runner: &GitRunner,
    work_tree: Option<&Path>,
    prefs: &StatisticsPrefs,
    cancel: &CancelToken,
    tell: &mut dyn FnMut(News),
) -> Result<(), GitError> {
    tell(News::Commits(commits_by_author(runner, cancel)?));
    let rules = Rules::new(&prefs.code_files, &prefs.ignored);
    let submodules = !prefs.ignore_submodules;
    let (modules, files) = sources(runner, work_tree, &rules, submodules, cancel)?;
    let total = files.len();
    let mut counts = Counts::default();
    let mut done = 0;
    let mut told = Instant::now();
    // The files of one repository stand together.
    for module in files.chunk_by(|a, b| a.module == b.module) {
        for batch in module.chunks(BATCH) {
            if cancel.is_cancelled() {
                return Err(GitError::Cancelled);
            }
            let ids: Vec<ObjectId> = batch.iter().map(|f| f.id).collect();
            let blobs = read_blobs(&modules[batch[0].module], &ids)?;
            for (file, blob) in batch.iter().zip(blobs) {
                if let Some(data) = blob {
                    counts.add(&file.path, &data);
                }
            }
            done += batch.len();
            if told.elapsed() >= EVERY {
                told = Instant::now();
                tell(News::Lines {
                    counts: counts.clone(),
                    done,
                    total,
                });
            }
        }
    }
    tell(News::Lines {
        counts,
        done,
        total,
    });
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Contributors,
    Languages,
    Types,
    Tests,
}

/// One line of a legend and its slice of the pie.
struct Slice {
    value: u64,
    /// The line beside the pie.
    text: String,
    /// What the slice says under the pointer.
    tip: String,
}

pub(crate) struct StatisticsWindow {
    job: Option<Job<News>>,
    tab: Tab,
    commits: Option<Vec<(String, u64)>>,
    counts: Counts,
    /// Files counted, of `total`.
    done: usize,
    total: usize,
    /// The counting reached its end.
    finished: bool,
    stopped: bool,
    error: Option<String>,
    /// The repository it is about.
    work_tree: PathBuf,
}

/// .NET's `P1`: a share with one decimal.
fn percent(part: u64, of: u64) -> String {
    format!("{:.1}%", part as f64 * 100.0 / of.max(1) as f64)
}

impl StatisticsWindow {
    /// `root` is the work tree, or the repository if it is bare (`bare`).
    pub(crate) fn new(
        runner: GitRunner,
        root: &Path,
        bare: bool,
        prefs: StatisticsPrefs,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let work_tree = (!bare).then(|| root.to_owned());
        let job = Job::start("git-statistics", wake, move |cancel, tell| {
            if let Err(e) = read(&runner, work_tree.as_deref(), &prefs, cancel, tell)
                && !matches!(e, GitError::Cancelled)
            {
                tell(News::Failed(e.to_string()));
            }
        });
        let (job, error) = match job {
            Ok(job) => (Some(job), None),
            Err(error) => (None, Some(error)),
        };
        Self {
            job,
            tab: Tab::Contributors,
            commits: None,
            counts: Counts::default(),
            done: 0,
            total: 0,
            finished: false,
            stopped: false,
            error,
            work_tree: root.to_owned(),
        }
    }

    pub(crate) fn work_tree(&self) -> &Path {
        &self.work_tree
    }

    pub(crate) fn cancel(&self) {
        if let Some(job) = &self.job {
            job.cancel();
        }
    }

    pub(crate) fn is_counting(&self) -> bool {
        self.job.as_ref().is_some_and(Job::is_running)
    }

    pub(crate) fn poll(&mut self) {
        while let Some(job) = &mut self.job {
            match job.poll() {
                Report::News(News::Commits(commits)) => self.commits = Some(commits),
                Report::News(News::Lines {
                    counts,
                    done,
                    total,
                }) => {
                    (self.counts, self.done, self.total) = (counts, done, total);
                    self.finished = done == total;
                }
                Report::News(News::Failed(error)) => self.error = Some(error),
                Report::Running => break,
                Report::Over => self.job = None,
            }
        }
    }

    /// The bold line of a page and what its pie shows.
    fn page(&self) -> (String, Vec<Slice>) {
        let c = &self.counts;
        let line = |value: u64, text: String| Slice {
            value,
            tip: text.clone(),
            text,
        };
        match self.tab {
            Tab::Contributors => {
                let commits = self.commits.as_deref().unwrap_or_default();
                let total = commits.iter().map(|(_, n)| n).sum();
                let slices = commits
                    .iter()
                    .map(|(name, count)| Slice {
                        value: *count,
                        text: format!("{} {name}", grouped(*count)),
                        tip: trf("{0} Commits by {1}", &[&grouped(*count), &name]),
                    })
                    .collect();
                let title = match self.commits {
                    Some(_) => format!("{} {}", grouped(total), tr("Commits")),
                    None => tr("Total commits").to_owned(),
                };
                (title, slices)
            }
            Tab::Languages => {
                let mut all: Vec<(&String, &u64)> = c.per_extension.iter().collect();
                all.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
                let slices = all
                    .into_iter()
                    .map(|(extension, &lines)| {
                        let text = trf(
                            "{0} Lines of code in {1} files ({2})",
                            &[&grouped(lines), &extension, &percent(lines, c.code)],
                        );
                        line(lines, text)
                    })
                    .collect();
                (trf("{0} Lines of code", &[&grouped(c.code)]), slices)
            }
            Tab::Types => {
                let slices = [
                    (c.blank, tr("Blank lines")),
                    (c.comment, tr("Comment lines")),
                    (c.code, tr("Lines of code")),
                    (c.designer, tr("Lines in designer files")),
                ]
                .into_iter()
                .map(|(value, what)| {
                    let share = percent(value, c.total);
                    line(value, format!("{} {what} ({share})", grouped(value)))
                })
                .collect();
                (trf("{0} Lines of code", &[&grouped(c.code)]), slices)
            }
            Tab::Tests => {
                let slices = [
                    (c.test, tr("Lines of test code")),
                    (c.code - c.test, tr("Lines of production code")),
                ]
                .into_iter()
                .map(|(value, what)| {
                    let share = percent(value, c.code);
                    line(value, format!("{} {what} ({share})", grouped(value)))
                })
                .collect();
                (
                    format!("{} {}", grouped(c.test), tr("Lines of test code")),
                    slices,
                )
            }
        }
    }

    pub(crate) fn show(&mut self, ui: &mut Ui) {
        let tabs = [
            (Some(Tab::Contributors), tr("Commits per contributor"), ""),
            (Some(Tab::Languages), tr("Lines of code per language"), ""),
            (Some(Tab::Types), tr("Lines of code per type"), ""),
            (Some(Tab::Tests), tr("Lines of test code"), ""),
        ];
        let counting = self.is_counting();
        dialogs::tab_bar(ui, &tabs, &mut self.tab, false, true);
        ui.add_space(4.0);
        if let Some(error) = &self.error {
            error_line(ui, error);
        }
        let (title, slices) = self.page();
        ui.horizontal(|ui| {
            ui.strong(title);
            ui.add_space(12.0);
            if counting && !self.stopped {
                let part = self.done as f32 / self.total.max(1) as f32;
                ui.add(ProgressBar::new(part).desired_width(160.0));
                ui.label(if self.total == 0 {
                    tr("Loading...").to_owned()
                } else {
                    trf("Loading... {0} of {1} files", &[&self.done, &self.total])
                });
                if ui.button(tr("Cancel")).clicked() {
                    self.stopped = true;
                    self.cancel();
                }
            } else if !self.finished && self.error.is_none() {
                ui.label(trf(
                    "Cancelled: {0} of {1} files were counted.",
                    &[&self.done, &self.total],
                ));
            }
        });
        ui.add_space(4.0);
        let height = ui.available_height();
        ui.horizontal_top(|ui| {
            let width = LEGEND.min(ui.available_width() * 0.6);
            ui.allocate_ui(vec2(width, height), |ui| {
                ui.set_width(width);
                legend(ui, &slices);
            });
            ui.separator();
            let values: Vec<u64> = slices.iter().map(|s| s.value).collect();
            ui.vertical(|ui| pie(ui, &values, |i| slices[i].tip.clone()));
        });
    }
}

/// The lines beside the pie, each with the colour of its slice.
fn legend(ui: &mut Ui, slices: &[Slice]) {
    let area = ScrollArea::both()
        .id_salt("statistics_legend")
        .auto_shrink([false, false]);
    widgets::scroll_area_rows(ui, area, ROW, slices.len(), |ui, range| {
        let p = palette();
        for index in range {
            ui.horizontal(|ui| {
                ui.set_height(ROW);
                let (swatch, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                let colour = p.chart[index % p.chart.len()];
                ui.painter().rect_filled(swatch, 0.0, colour);
                let border = egui::Stroke::new(1.0, p.text_muted);
                ui.painter()
                    .rect_stroke(swatch, 0.0, border, egui::StrokeKind::Inside);
                ui.add(egui::Label::new(&slices[index].text).extend());
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_share_has_one_decimal() {
        assert_eq!(percent(1, 3), "33.3%");
        assert_eq!(percent(2, 2), "100.0%");
        assert_eq!(percent(0, 0), "0.0%");
    }
}
