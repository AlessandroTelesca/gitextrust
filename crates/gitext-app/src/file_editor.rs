//! The editor of git's text files and of the local configuration: GE's `FormGitIgnore` (also for
//! `.git/info/exclude`), `FormGitAttributes`, `FormMailMap` and `FormEditor`.
//!
//! The file is read when the window opens and written only by "Save" (or "Yes" to the question
//! about unsaved changes, or on the way to "Add pattern"). It is never written over unasked when
//! it changed on disk meanwhile, nor through a link that leads out of the repository.
//!
//! Where this differs from GE: all five have "Save" and "Cancel", no newline is added at the end
//! of the file, and `.git/config` is only saved if git can read it.

use gitext_i18n::{tr, trf};
use std::path::{Path, PathBuf};

use egui::{Context, Key, Modifiers, ScrollArea, TextEdit, Ui, vec2};
use gitext_git::{
    DEFAULT_IGNORE_PATTERNS, GitRunner, GitTextFile, SaveOutcome, TextFile, TextFormat,
    git_text_file_path, is_work_tree_file, missing_patterns, read_text_file,
    repository_config_path, save_text_file,
};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, icons, widgets};

use crate::branch_dialogs::error_line;
use crate::browse::SIZE_LIMIT;
use crate::desktop::open_url;
use crate::dialogs;
use crate::ignore_dialog::IgnoreDialog;

/// What is edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edited {
    File(GitTextFile),
    /// `.git/config`.
    Config,
}

impl Edited {
    /// The name of the file as the captions and questions say it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Edited::File(GitTextFile::GitIgnore) => ".gitignore",
            Edited::File(GitTextFile::InfoExclude) => ".git/info/exclude",
            Edited::File(GitTextFile::GitAttributes) => ".gitattributes",
            Edited::File(GitTextFile::MailMap) => ".mailmap",
            Edited::Config => ".git/config",
        }
    }

    /// Whether it lies in the git directory, not in the work tree.
    fn in_git_dir(self) -> bool {
        matches!(
            self,
            Edited::File(GitTextFile::InfoExclude) | Edited::Config
        )
    }

    fn ignores(self) -> Option<GitTextFile> {
        match self {
            Edited::File(f @ (GitTextFile::GitIgnore | GitTextFile::InfoExclude)) => Some(f),
            _ => None,
        }
    }
}

const WARNING: &str = "Here be dragons!\nChanging this file by hand can be harmful and might \
                       break something.\nIf you are not sure just close this window.";

/// GE's example pane of `FormGitIgnore`.
const IGNORE_HELP: &str = "Specify filepatterns you want git to ignore.\n\nExample:";

const ATTRIBUTES_HELP: &str = "Edit the git attributes\nDefine attributes per path\n\nExamples\n\
                               Mark all jpg files as binary:\n*.jpg binary\n\nMark sln files as \
                               binary:\n*.sln binary\n\nMark single file as text:\nweirdchars.txt \
                               text\n\nFor more information run\ncommand \"git help \
                               gitattributes\"\n";

const MAILMAP_HELP: &str = "Edit the mailmap.\nThis file is meant to correct usernames.\n\n\
                            Example:\nHenk Westhuis <Henk@.(none)>\nHenk Westhuis \
                            <henk_westhuis@hotmail.com>\n\nFor more information run\ncommand \
                            \"git help shortlog\"";

const IGNORE_PATTERNS_URL: &str = "https://github.com/github/gitignore";
const IGNORE_GENERATE_URL: &str = "https://www.gitignore.io/";

/// Read the file at `path` for an editor. A repository can bring a link to anything: only a file
/// of a reasonable size is read.
pub(crate) fn read_editable(path: &Path) -> Result<TextFile, String> {
    let refused = |why: &str| Err(trf("Cannot open {0}: {1}", &[&path.display(), &why]));
    match std::fs::metadata(path) {
        Ok(meta) if !meta.is_file() => return refused(tr("it is not a regular file.")),
        Ok(meta) if meta.len() > SIZE_LIMIT => return refused(tr("it is too large to edit here.")),
        _ => {}
    }
    read_text_file(path).map_err(|e| trf("Cannot open {0}: {1}", &[&path.display(), &e]))
}

/// What comes after a save.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum After {
    Close,
    AddPattern,
}

/// A question that lies over the editor.
enum Ask {
    /// Unsaved changes: save them?
    Unsaved,
    /// The file changed on disk; this is what is there now.
    Changed(TextFile, After),
    /// The file is a link that leads out of the repository.
    Outside(PathBuf, After),
}

/// What a frame of the editor did.
#[derive(Default)]
pub(crate) struct EditorOutcome {
    pub(crate) close: bool,
    /// The file was written.
    pub(crate) saved: bool,
}

pub(crate) struct FileEditor {
    runner: GitRunner,
    what: Edited,
    bare: bool,
    base: TextFile,
    format: TextFormat,
    /// The text as read or saved last.
    original: String,
    text: String,
    ask: Option<Ask>,
    error: Option<String>,
    /// "Add pattern".
    add: Option<Box<IgnoreDialog>>,
    focus: bool,
}

impl FileEditor {
    /// The editor of `what` in the repository of `runner`, or why it cannot open.
    pub(crate) fn open(runner: GitRunner, what: Edited, bare: bool) -> Result<Self, String> {
        let path = match what {
            Edited::File(file) => git_text_file_path(&runner, file),
            Edited::Config => repository_config_path(&runner),
        }
        .map_err(|e| e.to_string())?;
        let base = read_editable(&path)?;
        let (text, format) = base.text();
        Ok(Self {
            runner,
            what,
            bare,
            base,
            format,
            original: text.clone(),
            text,
            ask: None,
            error: None,
            add: None,
            focus: true,
        })
    }

    fn title(&self) -> String {
        let name = self.what.name();
        // GE translates the title of each of git's files as a whole.
        let english = format!("Edit {name}");
        match tr(&english) {
            whole if whole != english => whole.to_owned(),
            _ => trf("Edit {0}", &[&name]),
        }
    }

    fn dirty(&self) -> bool {
        self.text != self.original
    }

    /// The name of the file if its text has not been saved.
    pub(crate) fn unsaved(&self) -> Option<&'static str> {
        self.dirty().then(|| self.what.name())
    }

    /// Where the file's link leads, if that is outside what the repository holds.
    fn outside(&self) -> Option<PathBuf> {
        let target = self.base.symlink_target.as_ref()?;
        let within = if self.what.in_git_dir() {
            let real = |p: &Path| p.canonicalize().ok();
            let inside = self.base.path.parent().and_then(real);
            matches!(
                (real(target), inside),
                (Some(target), Some(inside)) if target.starts_with(&inside)
            )
        } else {
            is_work_tree_file(&self.runner, target)
        };
        (!within).then(|| target.clone())
    }

    /// Why git cannot read `bytes` as a configuration.
    fn check_config(&self, bytes: &[u8]) -> Result<(), String> {
        let out = self
            .runner
            .run_with_input(["config", "--file", "-", "--list"], bytes)
            .map_err(|e| trf("Cannot check the file, it was not saved: {0}", &[&e]))?;
        if out.success() {
            Ok(())
        } else {
            Err(trf(
                "Not saved: git cannot read this configuration, and the repository would be \
                 unusable with it.\n\n{0}",
                &[&out.stderr_lossy()],
            ))
        }
    }

    /// Write the text, then do what comes `after`. `outside_confirmed`: the link may be followed.
    fn save(&mut self, after: After, outside_confirmed: bool, out: &mut EditorOutcome) {
        if !self.dirty() {
            self.after_save(after, out);
            return;
        }
        if !outside_confirmed && let Some(target) = self.outside() {
            self.ask = Some(Ask::Outside(target, after));
            return;
        }
        let bytes = match self.format.encode(&self.text) {
            Ok(bytes) => bytes,
            Err(e) => {
                self.error = Some(e.to_string());
                return;
            }
        };
        if self.what == Edited::Config
            && let Err(e) = self.check_config(&bytes)
        {
            self.error = Some(e);
            return;
        }
        match save_text_file(&self.base, &bytes) {
            Ok(SaveOutcome::Saved(file)) => {
                self.base = file;
                self.original.clone_from(&self.text);
                out.saved = true;
                self.after_save(after, out);
            }
            Ok(SaveOutcome::ChangedOnDisk(now)) => self.ask = Some(Ask::Changed(now, after)),
            Err(e) => {
                self.error = Some(trf(
                    "Failed to save {0}. Check if the file is accessible.\n\n{1}",
                    &[&self.what.name(), &e],
                ));
            }
        }
    }

    fn after_save(&mut self, after: After, out: &mut EditorOutcome) {
        match after {
            After::Close => out.close = true,
            After::AddPattern => {
                if let Some(file) = self.what.ignores() {
                    let patterns = "*.dll".to_owned();
                    let dialog = IgnoreDialog::new(self.runner.clone(), file, patterns);
                    self.add = Some(Box::new(dialog));
                }
            }
        }
    }

    /// Take what the file holds now.
    fn reload(&mut self) {
        match read_editable(&self.base.path) {
            Ok(base) => {
                let (text, format) = base.text();
                self.base = base;
                self.format = format;
                self.original.clone_from(&text);
                self.text = text;
                self.focus = true;
            }
            Err(e) => self.error = Some(e),
        }
    }

    pub(crate) fn show(&mut self, ctx: &Context) -> EditorOutcome {
        let mut out = EditorOutcome::default();
        let screen = ctx.content_rect();
        let width = (screen.width() - 40.0).min(800.0);
        let height = (screen.height() - 190.0).clamp(160.0, 520.0);
        let title = self.title();
        let covered = self.ask.is_some() || self.error.is_some() || self.add.is_some();
        let mut save = None;
        let mut close = false;
        let ((), closed) = dialogs::dialog(ctx, "file_editor", &title, width, |ui| {
            if covered {
                ui.disable();
            }
            if self.what == Edited::Config {
                warning(ui);
            }
            if let Some(target) = &self.base.symlink_target {
                ui.horizontal_wrapped(|ui| {
                    ui.add(icons::image(ui.ctx(), Icon::Warning));
                    ui.label(trf(
                        "{0} is a link to {1}. Saving writes there.",
                        &[&self.what.name(), &target.display()],
                    ));
                });
            }
            let side = match self.what {
                Edited::Config => 0.0,
                _ => (width * 0.34).min(270.0),
            };
            ui.horizontal_top(|ui| {
                let spacing = ui.spacing().item_spacing.x;
                let editor = ui.available_width() - if side > 0.0 { side + spacing } else { 0.0 };
                let size = vec2(editor, height);
                ui.allocate_ui(size, |ui| self.editor(ui, size));
                if side > 0.0 {
                    // A column, not a row as around it: the links go below the text.
                    let below = egui::Layout::top_down(egui::Align::Min);
                    ui.allocate_ui_with_layout(vec2(side, height), below, |ui| {
                        ui.set_min_size(vec2(side, height));
                        self.help(ui, height);
                    });
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if self.what.ignores().is_some() {
                    if button(ui, tr("Add default ignores"), 140.0) {
                        self.add_defaults();
                    }
                    let add = egui::Button::new(tr("Add pattern"))
                        .min_size(vec2(110.0, metrics::DIALOG_BUTTON_HEIGHT));
                    let response = ui.add_enabled(!self.bare, add);
                    if response.clicked() {
                        save = Some(After::AddPattern);
                    }
                    response.on_disabled_hover_text(tr(crate::bare::REASON));
                }
                let buttons = 2.0 * 84.0 + 2.0 * ui.spacing().item_spacing.x;
                ui.add_space((ui.available_width() - buttons).max(0.0));
                if button(ui, tr("Cancel"), 84.0) {
                    close = true;
                }
                if button(ui, tr("Save"), 84.0) {
                    save = Some(After::Close);
                }
            });
        });
        if !covered && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
            save = Some(After::Close);
        }
        if let Some(after) = save {
            self.save(after, false, &mut out);
        } else if close || closed {
            if self.dirty() {
                self.ask = Some(Ask::Unsaved);
            } else {
                out.close = true;
            }
        } else {
            self.questions(ctx, &mut out);
        }
        out
    }

    fn editor(&mut self, ui: &mut Ui, size: egui::Vec2) {
        ui.set_min_size(size);
        let area = ScrollArea::both()
            .id_salt("file_editor_scroll")
            .max_height(size.y)
            .auto_shrink([false, false]);
        let mut frame = egui::Frame::NONE
            .fill(palette().window_bg)
            .stroke(egui::Stroke::new(1.0, palette().control_border));
        frame.inner_margin = egui::Margin::same(1);
        frame.show(ui, |ui| {
            widgets::scroll_area(ui, area, |ui| {
                let rows = (size.y / 16.0) as usize;
                let field = TextEdit::multiline(&mut self.text)
                    .id_salt("file_editor_text")
                    .code_editor()
                    .frame(egui::Frame::NONE)
                    .desired_rows(rows)
                    .desired_width(f32::INFINITY);
                let name = trf("Content of {0}", &[&self.what.name()]);
                let response = ui.add(field).accessible_name(name);
                if std::mem::take(&mut self.focus) {
                    response.request_focus();
                }
            });
        });
    }

    fn help(&self, ui: &mut Ui, height: f32) {
        let area = ScrollArea::vertical()
            .id_salt("file_editor_help")
            .max_height(height - 40.0)
            .auto_shrink([false, false]);
        widgets::scroll_area(ui, area, |ui| {
            let text = match self.what {
                Edited::File(GitTextFile::GitAttributes) => tr(ATTRIBUTES_HELP).to_owned(),
                Edited::File(GitTextFile::MailMap) => tr(MAILMAP_HELP).to_owned(),
                _ => {
                    // GE translates the help and its patterns as one text.
                    let patterns = DEFAULT_IGNORE_PATTERNS.join("\n");
                    tr(&format!("{IGNORE_HELP}\n{patterns}")).to_owned()
                }
            };
            ui.add(egui::Label::new(text).wrap());
        });
        if self.what.ignores().is_some() {
            let ctx = ui.ctx().clone();
            if ui
                .link(tr("Generate a custom ignore file for git"))
                .clicked()
            {
                open_url(&ctx, IGNORE_GENERATE_URL);
            }
            if ui.link(tr("Example ignore patterns")).clicked() {
                open_url(&ctx, IGNORE_PATTERNS_URL);
            }
        }
    }

    /// GE's "Add default ignores": those not there yet go to the end of the text.
    fn add_defaults(&mut self) {
        let missing = missing_patterns(&self.text, &DEFAULT_IGNORE_PATTERNS);
        if missing.is_empty() {
            return;
        }
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            self.text.push('\n');
        }
        for pattern in missing {
            self.text.push_str(pattern);
            self.text.push('\n');
        }
    }

    fn questions(&mut self, ctx: &Context, out: &mut EditorOutcome) {
        if let Some(add) = &mut self.add {
            if let Some(added) = add.show(ctx) {
                self.add = None;
                out.saved |= added;
                // The draft was saved before the pattern was asked for.
                self.reload();
                ctx.request_repaint();
            }
            return;
        }
        if let Some(error) = &self.error {
            if dialogs::message(ctx, &self.title(), error, Icon::Warning) {
                self.error = None;
                self.focus = true;
                ctx.request_repaint();
            }
            return;
        }
        let Some(ask) = &self.ask else { return };
        let name = self.what.name();
        let yes_no_cancel = [(tr("Yes"), true), (tr("No"), true), (tr("Cancel"), true)];
        let (title, text, icon, buttons, default) = match ask {
            Ask::Unsaved => (
                tr("Save changes?"),
                trf("Save changes to {0}?", &[&name]),
                Icon::Information,
                yes_no_cancel,
                0,
            ),
            Ask::Changed(..) => (
                tr("File changed on disk"),
                trf(
                    "{0} was changed on disk since it was opened.\n\nOverwrite it with your \
                     text, or reload it and lose your changes?",
                    &[&name],
                ),
                Icon::Warning,
                [
                    (tr("Overwrite"), true),
                    (tr("Reload"), true),
                    (tr("Cancel"), true),
                ],
                2,
            ),
            Ask::Outside(target, _) => (
                tr("Save through a link?"),
                trf(
                    "{0} is a link that leads out of the repository's files, to\n\n{1}\n\nOverwrite \
                     that file?",
                    &[&name, &target.display()],
                ),
                Icon::Warning,
                [(tr("Yes"), true), (tr("No"), true), (tr("Cancel"), true)],
                2,
            ),
        };
        let Some(answer) = dialogs::choose(ctx, title, &text, icon, None, &buttons, default) else {
            return;
        };
        ctx.request_repaint();
        match (self.ask.take(), answer) {
            (Some(Ask::Unsaved), Some(0)) => self.save(After::Close, false, out),
            (Some(Ask::Unsaved), Some(1)) => out.close = true,
            (Some(Ask::Changed(now, after)), Some(0)) => {
                // What is there now is what gets overwritten; where it leads is asked again.
                self.base = now;
                self.save(after, false, out);
            }
            (Some(Ask::Changed(..)), Some(1)) => self.reload(),
            (Some(Ask::Outside(_, after)), Some(0)) => self.save(after, true, out),
            _ => self.focus = true,
        }
    }
}

fn button(ui: &mut Ui, text: &str, width: f32) -> bool {
    let size = vec2(width, metrics::DIALOG_BUTTON_HEIGHT);
    ui.add(egui::Button::new(text).min_size(size)).clicked()
}

/// GE's warning panel of `FormEditor`.
fn warning(ui: &mut Ui) {
    egui::Frame::NONE
        .stroke(egui::Stroke::new(1.0, palette().warn_fg))
        .inner_margin(egui::Margin::same(6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            error_line(ui, tr(WARNING));
        });
    ui.add_space(4.0);
}
