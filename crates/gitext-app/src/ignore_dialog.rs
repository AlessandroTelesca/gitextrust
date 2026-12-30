//! "Add file(s) to .gitignore" and to `.git/info/exclude` (GE's `FormAddToGitIgnore`): the
//! patterns, and a preview of the files they match. Used by the main window, the commit window
//! and the editor of those files.

use gitext_i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

use egui::{Context, ScrollArea, TextEdit, ViewportId};
use gitext_git::{
    GitRunner, GitTextFile, SaveOutcome, add_ignore_patterns, git_text_file_path, preview_ignored,
};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, icons, widgets};

use crate::branch_dialogs::group;
use crate::browse::display;
use crate::dialogs;
use crate::file_editor::read_editable;

/// Seconds without typing before the preview is read again (GE's 300 ms).
const DELAY: f64 = 0.3;
const PREVIEW_HEIGHT: f32 = 150.0;
const ROW_HEIGHT: f32 = 16.0;
const UPDATING: &str = "Updating ...";

/// The pattern that matches exactly the file `path` of the work tree (GE's
/// `EscapeGitIgnorePath`), or why there is none.
pub(crate) fn ignore_pattern(path: &Path) -> Result<String, String> {
    let Some(path) = path.to_str() else {
        return Err(
            tr("The name of the file is not UTF-8: type a pattern for it instead.").to_owned(),
        );
    };
    if path.contains(['\r', '\n']) {
        return Err(
            tr("Git ignore rules cannot represent filenames containing line breaks.").to_owned(),
        );
    }
    let mut pattern = String::from("/");
    for c in path.chars() {
        if matches!(c, '\\' | '*' | '?' | '[' | ']' | ' ') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    Ok(pattern)
}

/// The patterns for `paths`, a line each.
pub(crate) fn ignore_patterns(paths: &[PathBuf]) -> Result<String, String> {
    let patterns: Result<Vec<String>, String> = paths.iter().map(|p| ignore_pattern(p)).collect();
    Ok(patterns?.join("\n"))
}

type Matched = Result<Vec<PathBuf>, String>;

pub(crate) struct IgnoreDialog {
    runner: GitRunner,
    file: GitTextFile,
    text: String,
    /// Where the file's link leads, if it is one.
    link: Option<PathBuf>,
    /// The text the preview shown or being read is of.
    asked: Option<String>,
    reading: Option<Receiver<Matched>>,
    matched: Option<Matched>,
    /// When the text was changed last.
    typed_at: f64,
    error: Option<String>,
}

impl IgnoreDialog {
    pub(crate) fn new(runner: GitRunner, file: GitTextFile, patterns: String) -> Self {
        let link = git_text_file_path(&runner, file)
            .ok()
            .and_then(|path| std::fs::read_link(path).ok());
        Self {
            runner,
            file,
            text: patterns,
            link,
            asked: None,
            reading: None,
            matched: None,
            typed_at: f64::NEG_INFINITY,
            error: None,
        }
    }

    fn name(&self) -> &'static str {
        match self.file {
            GitTextFile::InfoExclude => ".git/info/exclude",
            _ => ".gitignore",
        }
    }

    fn patterns(&self) -> Vec<String> {
        self.text
            .lines()
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// Whether the preview of another text is on the way.
    fn stale(&self) -> bool {
        self.reading.is_some() || self.asked.as_deref() != Some(self.text.as_str())
    }

    /// Read the preview on a thread, one at a time, once typing has paused.
    fn update_preview(&mut self, ctx: &Context) {
        if let Some(rx) = &self.reading {
            match rx.try_recv() {
                Ok(matched) => {
                    self.matched = Some(matched);
                    self.reading = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.reading = None,
                Err(mpsc::TryRecvError::Empty) => return,
            }
        }
        if self.asked.as_deref() == Some(self.text.as_str()) {
            return;
        }
        let wait = self.typed_at + DELAY - ctx.input(|i| i.time);
        if wait > 0.0 {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
            return;
        }
        self.asked = Some(self.text.clone());
        let (runner, patterns) = (self.runner.clone(), self.patterns());
        let (tx, rx) = mpsc::channel();
        let (wake, viewport) = (ctx.clone(), ctx.viewport_id());
        let spawned = std::thread::Builder::new()
            .name("git-ignore-preview".into())
            .spawn(move || {
                let patterns: Vec<&str> = patterns.iter().map(String::as_str).collect();
                let matched = preview_ignored(&runner, &patterns).map_err(|e| e.to_string());
                let _ = tx.send(matched);
                wake.request_repaint_of(viewport);
                // An embedded window is drawn by the root.
                wake.request_repaint_of(ViewportId::ROOT);
            });
        match spawned {
            Ok(_) => self.reading = Some(rx),
            Err(e) => self.matched = Some(Err(trf("Cannot start a thread: {0}", &[&e]))),
        }
    }

    /// Append the patterns. `Some` when the dialog is to close: whether the file was written.
    fn add(&mut self) -> Option<bool> {
        let patterns = self.patterns();
        if patterns.is_empty() {
            return Some(false);
        }
        // Not through a link to something that cannot be read as a file.
        let checked = git_text_file_path(&self.runner, self.file)
            .map_err(|e| e.to_string())
            .and_then(|path| read_editable(&path));
        if let Err(e) = checked {
            self.error = Some(e);
            return None;
        }
        let patterns: Vec<&str> = patterns.iter().map(String::as_str).collect();
        match add_ignore_patterns(&self.runner, self.file, &patterns) {
            Ok(SaveOutcome::Saved(_)) => return Some(true),
            Ok(SaveOutcome::ChangedOnDisk(_)) => {
                self.error = Some(trf(
                    "{0} was changed on disk just now. Try again.",
                    &[&self.name()],
                ));
            }
            Err(e) => self.error = Some(e.to_string()),
        }
        None
    }

    /// Draw the dialog. `Some` once it is to close: whether the file was written.
    pub(crate) fn show(&mut self, ctx: &Context) -> Option<bool> {
        self.update_preview(ctx);
        let width = (ctx.content_rect().width() - 40.0).min(575.0);
        let title = trf("Add file(s) to {0}", &[&self.name()]);
        let covered = self.error.is_some();
        let mut ignore = false;
        let mut cancel = false;
        let ((), close) = dialogs::dialog(ctx, "ignore_dialog", &title, width, |ui| {
            if covered {
                ui.disable();
            }
            if let Some(target) = &self.link {
                ui.horizontal_wrapped(|ui| {
                    ui.add(icons::image(ui.ctx(), Icon::Warning));
                    let text = trf("{0} is a link to {1}.", &[&self.name(), &target.display()]);
                    ui.label(text);
                });
            }
            group(ui, tr("Enter a file pattern to ignore:"), |ui| {
                let area = ScrollArea::vertical()
                    .id_salt("ignore_pattern_scroll")
                    .max_height(66.0);
                widgets::scroll_area(ui, area, |ui| {
                    let field = TextEdit::multiline(&mut self.text)
                        .desired_rows(4)
                        .desired_width(f32::INFINITY);
                    let response = ui.add(field).accessible_name(tr("File pattern"));
                    if response.changed() {
                        self.typed_at = ui.input(|i| i.time);
                    }
                });
            });
            group(ui, tr("Preview"), |ui| self.preview(ui));
            ui.add_space(8.0);
            let size = egui::vec2(110.0, metrics::DIALOG_BUTTON_HEIGHT);
            // A row of its own height, or the dialog would grow with every frame.
            let row = egui::vec2(ui.available_width(), size.y);
            let layout = egui::Layout::right_to_left(egui::Align::Center);
            ui.allocate_ui_with_layout(row, layout, |ui| {
                cancel = ui
                    .add(egui::Button::new(tr("Cancel")).min_size(size))
                    .clicked();
                let response = ui.add(egui::Button::new(tr("Ignore")).min_size(size));
                dialogs::default_focus(ui, &response, "ignore_dialog");
                ignore = response.clicked();
            });
        });
        if let Some(error) = &self.error {
            if dialogs::message(ctx, &title, error, Icon::Warning) {
                self.error = None;
                ctx.request_repaint();
            }
            return None;
        }
        if cancel || close {
            return Some(false);
        }
        if ignore {
            ctx.request_repaint();
            return self.add();
        }
        None
    }

    fn preview(&self, ui: &mut egui::Ui) {
        let stale = self.stale();
        let size = egui::vec2(ui.available_width(), PREVIEW_HEIGHT);
        let layout = egui::Layout::top_down(egui::Align::Min);
        let mut count = None;
        ui.allocate_ui_with_layout(size, layout, |ui| {
            ui.set_min_size(size);
            match &self.matched {
                _ if stale => {
                    ui.label(tr(UPDATING));
                }
                None => {
                    ui.label(tr(UPDATING));
                }
                Some(Err(e)) => {
                    crate::branch_dialogs::error_line(ui, e);
                }
                Some(Ok(files)) => {
                    count = Some(files.len());
                    if files.is_empty() {
                        ui.horizontal(|ui| {
                            ui.add(icons::image(ui.ctx(), Icon::Warning));
                            let text =
                                egui::RichText::new(tr("No existing files match that pattern."))
                                    .color(palette().text_muted);
                            ui.label(text);
                        });
                    } else {
                        let area = ScrollArea::vertical()
                            .id_salt("ignore_preview")
                            .max_height(PREVIEW_HEIGHT)
                            .auto_shrink([false, false]);
                        widgets::scroll_area_rows(
                            ui,
                            area,
                            ROW_HEIGHT,
                            files.len(),
                            |ui, range| {
                                for file in &files[range] {
                                    ui.add(egui::Label::new(display(file)).truncate());
                                }
                            },
                        );
                    }
                }
            }
        });
        // A row of its own height, or the dialog would grow with every frame.
        let row = egui::vec2(ui.available_width(), ROW_HEIGHT);
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(row, layout, |ui| {
            ui.label(count.map_or_else(
                || tr(UPDATING).to_owned(),
                |n| trf("{0} file(s) matched", &[&n]),
            ));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_name_is_a_literal_pattern() {
        let pattern = |p: &str| ignore_pattern(Path::new(p)).unwrap();
        assert_eq!(pattern("a.txt"), "/a.txt");
        assert_eq!(pattern("dir/a b*[1]?.txt"), r"/dir/a\ b\*\[1\]\?.txt");
        assert_eq!(pattern("#x"), "/#x");
        assert_eq!(pattern(r"a\b"), r"/a\\b");
        assert!(ignore_pattern(Path::new("a\nb")).is_err());
    }
}
