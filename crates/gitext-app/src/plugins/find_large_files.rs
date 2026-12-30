//! "Find large files" (GE's `FindLargeFilesForm`): the files of at least a size that a commit
//! of HEAD's history holds, filled in while the history is read.
//!
//! GE's "Delete" rewrites the history of all refs with `filter-branch`, then drops the old refs,
//! every reflog and the unreachable objects. This program does not run that: it **copies the
//! commands**, for the user to read and run. What GE's commands lack is in them: they stop where
//! work would be lost (changes, stashes, something in progress, linked worktrees, a shallow
//! clone), save all refs to a bundle first, move the tags too, and take each path literally.

use gitext_i18n::{tr, trf};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use egui::{Align, Context, Layout, ProgressBar, ScrollArea, Sense, Ui, vec2};
use gitext_git::{LargeFile, LargeFilesProgress, find_large_files};
use gitext_ui::theme::metrics;
use gitext_ui::{Icon, widgets};

use super::job::{Job, Report};
use super::{Outcome, PluginCommand, PluginId, PluginSettings, PluginTarget, PluginWindow};
use crate::GitExtApp;
use crate::branch_dialogs::{error_line, group, labeled};
use crate::browse::display;
use crate::config::{Line, Prefs};
use crate::{dialogs, fmt};

const CAPTION: &str = "Find large files bigger than (Mb)";

/// The plugin's setting, under GE's default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LargeFilesPrefs {
    /// As typed: a number of megabytes.
    pub(crate) megabytes: String,
}

impl Default for LargeFilesPrefs {
    fn default() -> Self {
        Self {
            megabytes: "1".to_owned(),
        }
    }
}

impl LargeFilesPrefs {
    /// The smallest size listed; 1 Mb for what is no number.
    fn bytes(&self) -> u64 {
        let text = self.megabytes.trim().replace(',', ".");
        let megabytes: f64 = text.parse().unwrap_or(1.0);
        // A negative or unreadable number must not list every file.
        let megabytes = if megabytes.is_finite() && megabytes >= 0.0 {
            megabytes
        } else {
            1.0
        };
        (megabytes * 1024.0 * 1024.0) as u64
    }
}

impl Prefs for LargeFilesPrefs {
    const FILE: &'static str = "plugin_large_files.txt";

    fn parse(text: &str) -> Self {
        let mut prefs = Self::default();
        for line in text.lines() {
            if let Some(("megabytes", value)) = line.split_once('=') {
                value.trim().clone_into(&mut prefs.megabytes);
            }
        }
        prefs
    }

    fn lines(&self) -> Vec<Line> {
        vec![("megabytes", vec![self.megabytes.clone()])]
    }
}

pub(super) fn settings(ui: &mut Ui, settings: &mut PluginSettings) -> bool {
    let mut enter = false;
    group(ui, tr("Find large files"), |ui| {
        labeled(ui, tr(CAPTION), 230.0, |ui, label| {
            let size = vec2(90.0, metrics::TEXT_BOX_HEIGHT);
            let field = ui
                .add_sized(size, widgets::text_box(&mut settings.large_files.megabytes))
                .labelled_by(label);
            enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        });
    });
    enter
}

pub(super) fn run(app: &mut GitExtApp, ctx: &Context) {
    let Some(repo) = &app.repo else {
        return;
    };
    let (root, bare) = (repo.info.root().to_owned(), repo.is_bare());
    let min_size = app.plugins.settings.large_files.bytes();
    let target = app.plugin_target(ctx);
    let mut window = LargeWindow {
        target,
        root,
        bare,
        min_size,
        job: None,
        done: 0,
        total: 0,
        rows: Vec::new(),
        sort: (Column::Size, false),
        stopped: false,
        error: None,
        report: None,
        report_seen: true,
    };
    window.scan();
    app.open_plugin_window(ctx, Box::new(window));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Column {
    Id,
    Path,
    Size,
    DiskSize,
    Commits,
    Date,
    Delete,
}

/// The columns with their headers and widths.
const COLUMNS: [(Column, &str, f32); 7] = [
    (Column::Id, "SHA", 64.0),
    (Column::Path, "Path", 230.0),
    (Column::Size, "Size", 72.0),
    (Column::DiskSize, "Compressed size", 104.0),
    (Column::Commits, "Commit count", 88.0),
    (Column::Date, "Last commit date", 122.0),
    (Column::Delete, "Delete", 46.0),
];

struct Row {
    file: LargeFile,
    ticked: bool,
}

impl Row {
    fn path(&self) -> String {
        self.file.paths.first().map_or_else(String::new, display)
    }
}

enum Scan {
    Progress(LargeFilesProgress),
    Done(Result<Vec<LargeFile>, String>),
}

struct LargeWindow {
    target: PluginTarget,
    /// The work tree, or the repository itself if it is bare.
    root: PathBuf,
    bare: bool,
    min_size: u64,
    job: Option<Job<Scan>>,
    /// Commits looked at, of `total`.
    done: usize,
    total: usize,
    rows: Vec<Row>,
    /// The column sorted by, and whether upwards.
    sort: (Column, bool),
    /// The user stopped the scan: what is listed is of a part of the history.
    stopped: bool,
    error: Option<String>,
    /// What "Copy command" copied, told about.
    report: Option<String>,
    report_seen: bool,
}

/// `Size`, as GE writes it.
fn megabytes(bytes: u64) -> String {
    trf(
        "{0} Mb",
        &[&format!("{:.2}", bytes as f64 / (1024.0 * 1024.0))],
    )
}

/// `text` as one word of a POSIX shell.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Where the backup of the command goes: beside the repository, named after it and the time.
fn backup_path(root: &Path, now: i64) -> PathBuf {
    // `2026-12-24 15:04:05` to `20261224-150405`.
    let stamp: String = fmt::full_date(now)
        .chars()
        .filter(|&c| c.is_ascii_digit() || c == ' ')
        .map(|c| if c == ' ' { '-' } else { c })
        .collect();
    let mut name = root.file_name().unwrap_or_default().to_os_string();
    name.push(format!("-before-rewrite-{stamp}.bundle"));
    root.parent().unwrap_or(root).join(name)
}

/// The commands that take `paths` out of every commit of the repository at `root`: a script for
/// a POSIX shell that stops at the first thing that fails.
fn rewrite_command(root: &str, bare: bool, paths: &[String], backup: &str) -> String {
    let files: Vec<String> = paths.iter().map(|p| quoted(p)).collect();
    // Removes the one entry of the index with exactly that name: no patterns, no folders.
    let filter = format!("git update-index --force-remove -- {}", files.join(" "));
    let (root, bundle) = (quoted(root), quoted(backup));
    let count = paths.len();
    let plural = if count == 1 { "" } else { "s" };
    let mut lines = vec![
        format!("# Removes {count} path{plural} from every commit of every branch and tag."),
        "# All commit ids change from the first commit that had them on: what was pushed must be"
            .to_owned(),
        "# force-pushed, and every other clone must be made anew. Reflogs are dropped.".to_owned(),
        "# All refs are saved first. To get the old history back:".to_owned(),
        format!("#   git clone --mirror {bundle} restored.git"),
        format!("cd {root} &&"),
    ];
    let mut require = |test: &str, why: &str| {
        let why = quoted(&format!("Stopped: {why}"));
        lines.push(format!("{{ {test} || ! echo {why} >&2; }} &&"));
    };
    if !bare {
        require(
            r#"[ -z "$(git status --porcelain --untracked-files=no)" ]"#,
            "commit or reset the local changes first.",
        );
    }
    require(
        r#"[ -z "$(git stash list)" ]"#,
        "apply or drop the stashes first, they would be lost.",
    );
    require(
        r#"[ -z "$(cd "$(git rev-parse --git-dir)" && ls -d MERGE_HEAD CHERRY_PICK_HEAD REVERT_HEAD BISECT_LOG rebase-merge rebase-apply sequencer 2>/dev/null)" ]"#,
        "finish or abort the operation in progress first.",
    );
    require(
        r#"[ "$(git worktree list | wc -l)" -le 1 ]"#,
        "remove the linked worktrees first (git worktree list).",
    );
    require(
        r#"[ "$(git rev-parse --is-shallow-repository)" = false ]"#,
        "a shallow clone cannot be saved completely (git fetch --unshallow).",
    );
    require(
        &format!("[ ! -e {bundle} ]"),
        "the backup exists already: these commands ran before. Copy them anew.",
    );
    lines.extend([
        format!("git bundle create {bundle} --all &&"),
        format!("git bundle verify -q {bundle} &&"),
        format!(
            "git filter-branch --force --index-filter {} --prune-empty --tag-name-filter cat -- \
             --all &&",
            quoted(&filter)
        ),
        "git for-each-ref --format='delete %(refname)' refs/original/ | git update-ref --stdin &&"
            .to_owned(),
        "git reflog expire --expire=now --all &&".to_owned(),
        "git gc --aggressive --prune=now".to_owned(),
    ]);
    lines.join("\n") + "\n"
}

fn compare(a: &Row, b: &Row, column: Column) -> Ordering {
    match column {
        Column::Id => a.file.id.cmp(&b.file.id),
        Column::Path => a.path().cmp(&b.path()),
        Column::Size => a.file.size.cmp(&b.file.size),
        Column::DiskSize => a.file.disk_size.cmp(&b.file.disk_size),
        Column::Commits => a.file.commits.cmp(&b.file.commits),
        Column::Date => a.file.last_commit.cmp(&b.file.last_commit),
        Column::Delete => a.ticked.cmp(&b.ticked),
    }
}

/// A cell of the table: `width` wide, its content at the left.
fn cell(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(
        vec2(width, metrics::TEXT_BOX_HEIGHT),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_width(width);
            ui.set_max_width(width);
            add(ui);
        },
    );
}

impl LargeWindow {
    fn scan(&mut self) {
        let runner = self.target.runner.clone();
        let min_size = self.min_size;
        let job = Job::start(
            "git-large-files",
            self.target.wake.clone(),
            move |cancel, tell| {
                let found = find_large_files(&runner, min_size, cancel, &mut |progress| {
                    tell(Scan::Progress(progress));
                });
                tell(Scan::Done(found.map_err(|e| e.to_string())));
            },
        );
        match job {
            Ok(job) => self.job = Some(job),
            Err(error) => self.error = Some(error),
        }
    }

    fn is_scanning(&self) -> bool {
        self.job.as_ref().is_some_and(Job::is_running)
    }

    fn take(&mut self, files: Vec<LargeFile>) {
        // Nothing can be ticked while the scan runs, so no tick is lost.
        self.rows = files
            .into_iter()
            .map(|file| Row {
                file,
                ticked: false,
            })
            .collect();
        self.resort();
    }

    fn resort(&mut self) {
        let (column, up) = self.sort;
        self.rows.sort_by(|a, b| {
            let order = compare(a, b, column);
            let order = if up { order } else { order.reverse() };
            order.then_with(|| a.path().cmp(&b.path()))
        });
    }

    fn table(&mut self, ui: &mut Ui, height: f32, ready: bool) {
        let mut clicked = None;
        // A translated header may be longer than GE's column.
        let mut columns = COLUMNS.map(|(column, name, width)| {
            let header = format!("{} ^", tr(name));
            let font = egui::FontId::proportional(metrics::UI_FONT_SIZE);
            let galley = ui
                .painter()
                .layout_no_wrap(header, font, egui::Color32::PLACEHOLDER);
            (column, name, width.max(galley.size().x.ceil()))
        });
        // What they grew by, the path gives up.
        let width_of = |all: &[(Column, &str, f32)]| all.iter().map(|c| c.2).sum::<f32>();
        let grown = width_of(&columns) - width_of(&COLUMNS);
        columns[1].2 = (columns[1].2 - grown).max(120.0);
        ui.horizontal(|ui| {
            for (column, name, width) in columns {
                cell(ui, width, |ui| {
                    let mut text = tr(name).to_owned();
                    if self.sort.0 == column {
                        text += if self.sort.1 { " ^" } else { " v" };
                    }
                    let header = egui::Label::new(egui::RichText::new(text).strong())
                        .truncate()
                        .sense(Sense::click());
                    if ui.add(header).clicked() {
                        clicked = Some(column);
                    }
                });
            }
        });
        if let Some(column) = clicked {
            let up = if self.sort.0 == column {
                !self.sort.1
            } else {
                // Names upwards, numbers from the largest on.
                matches!(column, Column::Id | Column::Path)
            };
            self.sort = (column, up);
            self.resort();
        }
        ui.separator();
        let area = ScrollArea::vertical()
            .id_salt("large_files_list")
            .max_height(height)
            .min_scrolled_height(height)
            .auto_shrink([false, false]);
        let count = self.rows.len();
        widgets::scroll_area_rows(ui, area, metrics::TEXT_BOX_HEIGHT, count, |ui, range| {
            for row in &mut self.rows[range] {
                ui.horizontal(|ui| {
                    for (column, _, width) in columns {
                        cell(ui, width, |ui| draw(ui, row, column, ready));
                    }
                });
            }
        });
    }

    /// The paths of the ticked files, each once; and whether one cannot be written as text.
    fn ticked_paths(&self) -> (Vec<String>, bool) {
        let mut paths = Vec::new();
        let mut unreadable = false;
        for row in self.rows.iter().filter(|r| r.ticked) {
            for path in &row.file.paths {
                match path.to_str() {
                    Some(path) => paths.push(path.to_owned()),
                    None => unreadable = true,
                }
            }
        }
        paths.sort_unstable();
        paths.dedup();
        (paths, unreadable)
    }

    fn copy_command(&mut self, ctx: &Context) {
        let (paths, unreadable) = self.ticked_paths();
        let backup = backup_path(&self.root, fmt::now_unix());
        let (Some(root), Some(backup), false) = (self.root.to_str(), backup.to_str(), unreadable)
        else {
            self.error = Some(
                tr(
                    "A path is not valid UTF-8 and cannot be written into a command. Nothing was \
                 copied.",
                )
                .to_owned(),
            );
            return;
        };
        ctx.copy_text(rewrite_command(root, self.bare, &paths, backup));
        let count = paths.len();
        self.report = Some(trf(
            "Copied the commands that remove {0} {0:path|paths}, every version of them, from \
             the whole history. Nothing was changed. Read them before you run them in a \
             terminal.\n\nAll commit ids change from the first commit that had these files. What \
             was pushed must be force-pushed, and every other clone must be made anew.\n\nAll \
             refs are saved first, to:\n{1}\nThis gets the old history back:\ngit clone \
             --mirror {2} restored.git",
            &[&count, &backup, &quoted(backup)],
        ));
        self.report_seen = false;
    }
}

fn draw(ui: &mut Ui, row: &mut Row, column: Column, ready: bool) {
    let text = match column {
        Column::Id => row.file.id.short(8),
        Column::Path => row.path(),
        Column::Size => megabytes(row.file.size),
        Column::DiskSize => megabytes(row.file.disk_size),
        Column::Commits => row.file.commits.to_string(),
        Column::Date => fmt::full_date(row.file.last_commit),
        Column::Delete => {
            let tick = egui::Checkbox::without_text(&mut row.ticked);
            let response = ui.add_enabled(ready, tick);
            let label = trf("Delete {0}", &[&row.path()]);
            ui.ctx()
                .accesskit_node_builder(response.id, |node| node.set_label(label));
            return;
        }
    };
    let label = ui.add(egui::Label::new(text).truncate());
    match column {
        Column::Id => {
            label.on_hover_text(row.file.id.to_hex());
        }
        Column::Path => {
            let paths: Vec<String> = row.file.paths.iter().map(display).collect();
            label.on_hover_text(paths.join("\n"));
        }
        _ => {}
    }
}

impl PluginWindow for LargeWindow {
    fn poll(&mut self) -> Outcome {
        while let Some(job) = &mut self.job {
            match job.poll() {
                Report::News(Scan::Progress(progress)) => {
                    if !self.stopped {
                        (self.done, self.total) = (progress.done, progress.total);
                        self.take(progress.files);
                    }
                }
                Report::News(Scan::Done(Ok(files))) => {
                    self.stopped = false;
                    self.done = self.total;
                    self.take(files);
                }
                Report::News(Scan::Done(Err(error))) => {
                    if !self.stopped {
                        self.error = Some(error);
                    }
                }
                Report::Running => break,
                Report::Over => self.job = None,
            }
        }
        Outcome::default()
    }

    fn is_busy(&self) -> bool {
        self.is_scanning()
    }

    fn report(&self) -> Option<&str> {
        self.report.as_deref()
    }

    fn show(&mut self, ctx: &Context, _keep_open: bool) -> Outcome {
        let mut outcome = Outcome::default();
        let title = tr(PluginId::FindLargeFiles.plugin().name);
        let width = (ctx.content_rect().width() - 40.0).min(800.0);
        let height = (ctx.content_rect().height() - 290.0).clamp(80.0, 320.0);
        let scanning = self.is_scanning();
        let mut copy = false;
        let ((), close) = dialogs::dialog(ctx, "find_large_files", title, width, |ui| {
            ui.label(trf(
                "Files of at least {0} in the history of HEAD. Tick files and press 'Copy \
                 command' to get the commands that remove them. This program does not run them: \
                 they rewrite the history, so all commit ids change and every clone must be made \
                 anew.",
                &[&megabytes(self.min_size)],
            ));
            if let Some(error) = &self.error {
                error_line(ui, error);
            }
            let area = ScrollArea::horizontal().id_salt("large_files_width");
            widgets::scroll_area(ui, area, |ui| {
                ui.vertical(|ui| self.table(ui, height, !scanning));
            });
            ui.separator();
            ui.horizontal(|ui| {
                if scanning {
                    let part = self.done as f32 / self.total.max(1) as f32;
                    ui.add(ProgressBar::new(part).desired_width(200.0));
                    ui.label(if self.total == 0 {
                        tr("Reading the objects...").to_owned()
                    } else {
                        trf("{0} of {1} commits", &[&self.done, &self.total])
                    });
                    if ui.button(tr("Stop")).clicked() {
                        self.stopped = true;
                        if let Some(job) = &self.job {
                            job.cancel();
                        }
                    }
                } else if self.stopped {
                    ui.label(trf(
                        "Stopped after {0} of {1} commits: the list and its counts are of those.",
                        &[&self.done, &self.total],
                    ));
                } else if self.error.is_none() {
                    let count = self.rows.len();
                    ui.label(trf("{0} large {0:file|files} found.", &[&count]));
                }
            });
            ui.horizontal(|ui| {
                let size = vec2(110.0, metrics::DIALOG_BUTTON_HEIGHT);
                if ui
                    .add(egui::Button::new(tr("Settings")).min_size(size))
                    .clicked()
                {
                    outcome.close = true;
                    outcome.then = Some(PluginCommand::Settings(Some(PluginId::FindLargeFiles)));
                }
                let ticked = self.rows.iter().any(|r| r.ticked);
                let button = egui::Button::new(tr("Copy command")).min_size(size);
                copy = ui.add_enabled(!scanning && ticked, button).clicked();
                if ui
                    .add(egui::Button::new(tr("Close")).min_size(size))
                    .clicked()
                {
                    outcome.close = true;
                }
            });
        });
        if copy {
            self.error = None;
            self.copy_command(ctx);
            ctx.request_repaint();
        }
        let mut answered = false;
        if !self.report_seen
            && let Some(report) = &self.report
        {
            answered = dialogs::message(ctx, title, report, Icon::Information);
        }
        if answered {
            self.report_seen = true;
            ctx.request_repaint();
        }
        outcome.close |= close;
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_setting_is_a_number_of_megabytes() {
        for (text, bytes) in [
            ("1", 1 << 20),
            ("0.5", 1 << 19),
            ("0,5", 1 << 19),
            ("0", 0),
            ("-3", 1 << 20),
            ("", 1 << 20),
            ("nan", 1 << 20),
        ] {
            let prefs = LargeFilesPrefs {
                megabytes: text.to_owned(),
            };
            assert_eq!(prefs.bytes(), bytes, "{text:?}");
        }
    }

    #[test]
    fn paths_are_quoted_for_the_shell_twice() {
        let paths = ["it's [1].bin".to_owned()];
        let command = rewrite_command("/a b", false, &paths, "/x.bundle");
        assert!(command.contains("\ncd '/a b' &&\n"), "{command}");
        let filter = r#"--index-filter 'git update-index --force-remove -- '\''it'\''\'\'''\''s [1].bin'\'''"#;
        assert!(command.contains(filter), "{command}");
        assert!(command.ends_with("git gc --aggressive --prune=now\n"));
        // A bare repository has no changes to look for.
        let bare = rewrite_command("/r.git", true, &paths, "/x.bundle");
        assert!(command.contains("git status --porcelain"));
        assert!(!bare.contains("git status"), "{bare}");
    }
}
