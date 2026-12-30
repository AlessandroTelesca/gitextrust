//! Bisect, the reflog, archive, format patch, apply patch and view patch file: GE's `FormBisect`,
//! `FormReflog`, `FormArchive`, `FormFormatPatch`, `FormApplyPatch`, `FormAddFiles` and
//! `FormViewPatch`.
//!
//! [`Tools`] is one of the controllers of [`crate::ops::Ops`]: it holds the dialog that is open
//! and runs its git commands in the process window. A dialog stays open beneath what it asks
//! [`crate::ops::Ops`] for (the reset dialog, the conflicts dialog, continue and abort of an
//! `am`) and reads its state again afterwards. "View patch file" is a window of its own
//! ([`crate::windows`]).

mod apply;
mod archive;
mod bisect;
mod commit_list;
mod format;
pub(crate) mod path_field;
mod prefs;
mod reflog;
pub(crate) mod table;
pub(crate) mod view_patch;

use gitext_i18n::tr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::Context;
use gitext_git::{
    AmOptions, ArchiveOptions, BisectMark, GitError, ObjectId, ProgressEvent, RemoteContext,
    add_files, apply_diff, apply_mail_patches, archive, bisect_mark, bisect_reset, bisect_start,
};
use gitext_ui::Icon;

use crate::ConfigDir;
use crate::dialogs;
use crate::ops::{Outcome, Target};
use crate::process_dialog::End;
use crate::process_runner::{CommandResult, CommandRunner, Window};
use crate::repo::RepoView;
use crate::sequencer_ops::error_text;

/// What the menus ask of these tools.
#[derive(Clone, Debug)]
pub(crate) enum ToolCommand {
    /// The bisect dialog; `selected` are the revisions selected in the grid.
    Bisect {
        selected: Vec<ObjectId>,
    },
    /// "Mark revision as good/bad" and "Skip revision" of the grid's menu.
    BisectMark {
        mark: BisectMark,
        commit: ObjectId,
    },
    /// "Stop bisect".
    BisectStop,
    Reflog,
    /// Archive `revision` (none: HEAD); with `base`, only what changed since it.
    Archive {
        revision: Option<ObjectId>,
        base: Option<ObjectId>,
    },
    FormatPatch {
        selected: Vec<ObjectId>,
    },
    ApplyPatch,
    ViewPatch,
}

impl ToolCommand {
    /// GE turns off bisect, the reflog window and apply patch in a bare repository.
    pub(crate) fn needs_work_tree(&self) -> bool {
        match self {
            Self::Bisect { .. }
            | Self::BisectMark { .. }
            | Self::BisectStop
            | Self::Reflog
            | Self::ApplyPatch => true,
            Self::Archive { .. } | Self::FormatPatch { .. } | Self::ViewPatch => false,
        }
    }
}

/// A git command of these tools, run in the process window.
pub(crate) enum Work {
    BisectStart {
        good: Option<ObjectId>,
        bad: Option<ObjectId>,
    },
    /// The revisions, or the one checked out if there are none.
    BisectMark {
        mark: BisectMark,
        revision: Option<ObjectId>,
    },
    BisectStop,
    Archive(ArchiveOptions),
    ApplyDiff {
        file: PathBuf,
        ignore_whitespace: bool,
    },
    Mail {
        files: Vec<PathBuf>,
        options: AmOptions,
    },
    AddFiles {
        filter: String,
        force: bool,
        dry_run: bool,
    },
}

/// Which dialog a command was run for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    BisectStart,
    BisectStep,
    Archive,
    Apply,
    AddFiles,
    /// "Show files": its window is what was asked for, so it stays.
    ListFiles,
}

impl Work {
    fn kind(&self) -> Kind {
        match self {
            Self::BisectStart { .. } => Kind::BisectStart,
            Self::BisectMark { .. } | Self::BisectStop => Kind::BisectStep,
            Self::Archive(_) => Kind::Archive,
            Self::ApplyDiff { .. } | Self::Mail { .. } => Kind::Apply,
            Self::AddFiles { dry_run: false, .. } => Kind::AddFiles,
            Self::AddFiles { dry_run: true, .. } => Kind::ListFiles,
        }
    }

    fn title(&self) -> &'static str {
        match self.kind() {
            Kind::BisectStart | Kind::BisectStep => tr("Bisect"),
            Kind::Archive => tr("Archive"),
            Kind::Apply => tr("Apply patch"),
            Kind::AddFiles | Kind::ListFiles => tr("Add files"),
        }
    }

    /// The command line, the first line of the log.
    fn command_line(&self) -> String {
        let short = |id: &ObjectId| id.short(10);
        let name = |path: &Path| path.to_string_lossy().into_owned();
        let mut words = vec!["git".to_owned()];
        match self {
            Self::BisectStart { good, bad } => {
                words.extend(["bisect".to_owned(), "start".to_owned()]);
                words.extend(bad.iter().chain(good).map(short));
            }
            Self::BisectMark { mark, revision } => {
                let mark = match mark {
                    BisectMark::Good => "good",
                    BisectMark::Bad => "bad",
                    BisectMark::Skip => "skip",
                };
                words.extend(["bisect".to_owned(), mark.to_owned()]);
                words.extend(revision.iter().map(short));
            }
            Self::BisectStop => words.extend(["bisect".to_owned(), "reset".to_owned()]),
            Self::Archive(options) => {
                words.push("archive".to_owned());
                words.push(format!("--format={}", options.format.extension()));
                words.push(format!("--output={}", name(&options.output)));
                words.push(options.revision.clone());
            }
            Self::ApplyDiff {
                file,
                ignore_whitespace,
            } => {
                words.push("apply".to_owned());
                if *ignore_whitespace {
                    words.push("--ignore-whitespace".to_owned());
                }
                words.push(name(file));
            }
            Self::Mail { files, options } => {
                words.extend(["am".to_owned(), "--3way".to_owned()]);
                if options.sign_off {
                    words.push("--signoff".to_owned());
                }
                if options.ignore_whitespace {
                    words.push("--ignore-whitespace".to_owned());
                }
                words.extend(files.iter().map(|f| name(f)));
            }
            Self::AddFiles {
                filter,
                force,
                dry_run,
            } => {
                words.push("add".to_owned());
                if *dry_run {
                    words.push("--dry-run".to_owned());
                }
                if *force {
                    words.push("--force".to_owned());
                }
                words.extend(["--".to_owned(), filter.clone()]);
            }
        }
        words.join(" ")
    }

    fn run(
        &self,
        target: &Target,
        context: &RemoteContext,
        emit: &mut dyn FnMut(ProgressEvent),
    ) -> Done {
        let runner = &target.runner;
        let remote = |result: gitext_git::RemoteResult| result.success();
        let result = match self {
            Self::BisectStart { good, bad } => {
                let good = good.map(|id| id.to_hex().to_string());
                let bad = bad.map(|id| id.to_hex().to_string());
                bisect_start(runner, good.as_deref(), bad.as_deref(), context, emit)
                    .map(|r| remote(r.result))
            }
            Self::BisectMark { mark, revision } => {
                let revision = revision.map(|id| id.to_hex().to_string());
                let revisions: Vec<&str> = revision.iter().map(String::as_str).collect();
                bisect_mark(runner, *mark, &revisions, context, emit).map(|r| remote(r.result))
            }
            Self::BisectStop => bisect_reset(runner, context, emit).map(|r| remote(r.result)),
            Self::Archive(options) => archive(runner, options, context, emit).map(remote),
            Self::ApplyDiff {
                file,
                ignore_whitespace,
            } => apply_diff(runner, file, *ignore_whitespace, context, emit).map(remote),
            Self::Mail { files, options } => {
                apply_mail_patches(runner, files, *options, context, emit)
                    .map(|r| r.result.success() && r.outcome != gitext_git::Outcome::Failed)
            }
            Self::AddFiles {
                filter,
                force,
                dry_run,
            } => add_files(runner, filter, *force, *dry_run, context, emit).map(remote),
        };
        let (end, error) = match result {
            Ok(true) => (End::Succeeded, None),
            Ok(false) => (End::Failed, None),
            Err(GitError::Cancelled) => (End::Aborted, None),
            Err(e) => (End::Failed, Some(error_text(&e))),
        };
        Done {
            end,
            error,
            kind: self.kind(),
        }
    }
}

struct Done {
    end: End,
    error: Option<String>,
    kind: Kind,
}

impl CommandResult for Done {
    fn end(&self) -> End {
        self.end
    }

    fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

/// The open dialog.
enum View {
    Bisect(bisect::BisectDialog),
    Reflog(Box<reflog::ReflogDialog>),
    Archive(Box<archive::ArchiveDialog>),
    Format(Box<format::FormatDialog>),
    Apply(Box<apply::ApplyDialog>),
}

/// What a dialog asks for in a frame.
#[derive(Default)]
struct Asked {
    close: bool,
    work: Option<Work>,
    out: Outcome,
}

pub(crate) struct Tools {
    config_dir: Option<ConfigDir>,
    view: Option<View>,
    target: Option<Target>,
    runner: CommandRunner<Done>,
    /// "Keep dialog open".
    keep_open: bool,
    /// Something lay over the dialog in the last frame.
    was_covered: bool,
}

impl Tools {
    pub(crate) fn new(config_dir: Option<ConfigDir>) -> Self {
        Self {
            config_dir,
            view: None,
            target: None,
            runner: CommandRunner::new(),
            keep_open: true,
            was_covered: false,
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        self.view.is_some() || self.runner.is_running() || self.runner.has_window()
    }

    /// Whether git is running or being read.
    pub(crate) fn is_busy(&self) -> bool {
        self.runner.is_running()
            || match &self.view {
                Some(View::Reflog(d)) => d.is_reading(),
                Some(View::Format(d)) => d.is_busy(),
                Some(View::Apply(d)) => d.is_reading(),
                Some(View::Bisect(_) | View::Archive(_)) | None => false,
            }
    }

    pub(crate) fn log(&self) -> Option<&str> {
        self.runner.log()
    }

    pub(crate) fn hidden(&mut self) {
        self.runner.hidden();
    }

    pub(crate) fn shutdown(&mut self) {
        self.runner.shutdown();
    }

    /// Forget what belongs to another repository than the one shown.
    pub(crate) fn retain(&mut self, work_tree: Option<&Path>) {
        let target = self.target.as_ref().map(|t| t.work_tree.as_path());
        if target.is_some() && target != work_tree {
            self.view = None;
            self.target = None;
            self.runner.cancel();
        }
    }

    /// Start `command` on the repository of `target`.
    pub(crate) fn run(&mut self, target: Target, command: ToolCommand) -> Outcome {
        self.target = Some(target.clone());
        let config = self.config_dir.clone();
        let mut out = Outcome::default();
        match command {
            ToolCommand::Bisect { selected } => {
                self.view = Some(View::Bisect(bisect::BisectDialog::new(selected)));
            }
            ToolCommand::BisectMark { mark, commit } => {
                out.merge(self.start(Work::BisectMark {
                    mark,
                    revision: Some(commit),
                }));
            }
            ToolCommand::BisectStop => out.merge(self.start(Work::BisectStop)),
            ToolCommand::Reflog => {
                let dialog = reflog::ReflogDialog::new(target);
                self.view = Some(View::Reflog(Box::new(dialog)));
            }
            ToolCommand::Archive { revision, base } => {
                let dialog = archive::ArchiveDialog::new(revision, base);
                self.view = Some(View::Archive(Box::new(dialog)));
            }
            ToolCommand::FormatPatch { selected } => {
                let dialog = format::FormatDialog::new(target, config, selected);
                self.view = Some(View::Format(Box::new(dialog)));
            }
            ToolCommand::ApplyPatch => {
                let dialog = apply::ApplyDialog::new(target, config);
                self.view = Some(View::Apply(Box::new(dialog)));
            }
            ToolCommand::ViewPatch => out.view_patch = Some(None),
        }
        out
    }

    fn start(&mut self, work: Work) -> Outcome {
        let mut out = Outcome::default();
        let Some(target) = self.target.clone() else {
            return out;
        };
        let window = Window {
            title: work.title().to_owned(),
            command: work.command_line(),
            aborted_text: tr("Aborted. git may have done part of its work."),
        };
        let wake = Arc::clone(&target.wake);
        let started = self.runner.start(
            "git-history-tool",
            Some(window),
            wake,
            move |context, emit| work.run(&target, &context, emit),
        );
        if let Err(e) = started {
            out.message = Some((tr("Error"), e, Icon::Warning));
        }
        out
    }

    pub(crate) fn poll(&mut self) -> Outcome {
        let mut out = Outcome::default();
        match &mut self.view {
            Some(View::Reflog(d)) => d.poll(),
            Some(View::Format(d)) => d.poll(),
            Some(View::Apply(d)) => d.poll(),
            Some(View::Bisect(_) | View::Archive(_)) | None => {}
        }
        let Some(done) = self.runner.poll() else {
            return out;
        };
        let succeeded = done.end == End::Succeeded;
        match done.kind {
            // git checked out another commit, also where it then failed.
            Kind::BisectStart => out.reload = true,
            Kind::BisectStep => {
                out.reload = true;
                if succeeded && matches!(self.view, Some(View::Bisect(_))) {
                    self.view = None;
                }
            }
            Kind::Archive => {
                if succeeded && matches!(self.view, Some(View::Archive(_))) {
                    self.view = None;
                }
            }
            Kind::Apply => {
                out.reload = true;
                if let Some(View::Apply(d)) = &mut self.view {
                    // As GE: it closes once everything is applied.
                    d.applied(succeeded);
                }
            }
            Kind::AddFiles => out.refresh = true,
            Kind::ListFiles => {}
        }
        if !self.keep_open && done.kind != Kind::ListFiles && self.runner.window_succeeded() {
            self.runner.close_window();
        }
        out
    }

    /// Draw the dialog and the process window. `covered`: another controller of
    /// [`crate::ops::Ops`] has a dialog up.
    pub(crate) fn show(
        &mut self,
        ctx: &Context,
        keep_open: bool,
        repo: Option<&RepoView>,
        covered: bool,
    ) -> Outcome {
        self.keep_open = keep_open;
        // What lay over the dialog may have changed what it shows.
        if std::mem::replace(&mut self.was_covered, covered) && !covered {
            match &mut self.view {
                Some(View::Reflog(d)) => d.read(),
                Some(View::Apply(d)) => d.read(),
                _ => {}
            }
        }
        let under = covered || self.runner.has_window();
        let mut asked = Asked::default();
        if let (Some(view), Some(repo)) = (&mut self.view, repo) {
            match view {
                View::Bisect(d) => d.show(ctx, repo, &mut asked),
                View::Reflog(d) => d.show(ctx, repo, &mut asked),
                View::Archive(d) => d.show(ctx, repo, &mut asked),
                View::Format(d) => d.show(ctx, repo, &mut asked),
                View::Apply(d) => d.show(ctx, under, &mut asked),
            }
        }
        let mut out = asked.out;
        if asked.close {
            self.view = None;
            ctx.request_repaint();
        }
        if let Some(work) = asked.work {
            out.merge(self.start(work));
            ctx.request_repaint();
        }
        let mut hold = false;
        if let Some(keep) = self.runner.show_window(ctx, keep_open, covered, &mut hold) {
            self.keep_open = keep;
            out.keep_dialog_open = Some(keep);
            if !keep && self.runner.window_succeeded() {
                self.runner.close_window();
            }
        }
        self.runner.show_prompt(ctx);
        out
    }
}

/// A row of buttons at the bottom right of a dialog, the first one rightmost.
fn button_row(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(8.0);
    let row = egui::vec2(
        ui.available_width(),
        gitext_ui::theme::metrics::DIALOG_BUTTON_HEIGHT,
    );
    let layout = egui::Layout::right_to_left(egui::Align::Center);
    ui.allocate_ui_with_layout(row, layout, add);
}

/// A button of dialog size.
fn button(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    use gitext_ui::theme::metrics;
    let size = egui::vec2(
        metrics::DIALOG_BUTTON_MIN_WIDTH,
        metrics::DIALOG_BUTTON_HEIGHT,
    );
    ui.add_enabled(enabled, egui::Button::new(text).min_size(size))
}

/// A message box above a dialog; `false` once it is closed.
fn show_message(ctx: &Context, message: &mut Option<(&'static str, String, Icon)>) -> bool {
    let Some((title, text, icon)) = message else {
        return false;
    };
    if dialogs::message(ctx, title, text, *icon) {
        *message = None;
        ctx.request_repaint();
    }
    true
}
