//! GE's `FormApplyPatch` (with its `PatchGrid`) and `FormAddFiles`: apply a diff or mail patches,
//! and see a stopped `git am` through.
//!
//! "Conflicts resolved", "Skip patch" and "Abort patch" are the operation bar's commands, with
//! their questions; "Solve conflicts" is the conflicts dialog. The dialog stays open beneath them.

use gitext_i18n::{tr, trf};
use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use egui::{Context, Ui, vec2};
use gitext_git::{
    AmOptions, AmPatch, AmPatchState, GitRunner, Operation, OperationState, am_patches,
    is_diff_file, list_conflicts, operation_state, patch_files_in,
};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, widgets};

use super::path_field::{Kind, PathField};
use super::prefs::PatchPrefs;
use super::table::{self, Row, column};
use super::{Asked, Work, button, button_row, show_message};
use crate::ConfigDir;
use crate::branch_dialogs::error_line;
use crate::browse::ListScroll;
use crate::config::{Prefs, remember};
use crate::dialogs;
use crate::ops::{OpCommand, Target};
use crate::sequencer_ops::error_text;

const WIDTH: f32 = 860.0;
const LIST_HEIGHT: f32 = 220.0;
const BUTTONS: f32 = 150.0;
const LABEL: f32 = 110.0;

/// What git says is in progress.
#[derive(Default)]
struct State {
    operation: Option<OperationState>,
    patches: Vec<AmPatch>,
    conflicts: bool,
}

impl State {
    fn read(runner: &GitRunner) -> Result<Self, String> {
        let text = |e| error_text(&e);
        Ok(Self {
            operation: operation_state(runner).map_err(text)?,
            patches: am_patches(runner).map_err(text)?,
            conflicts: !list_conflicts(runner).map_err(text)?.is_empty(),
        })
    }
}

/// What "Apply patch" applies.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    File,
    Folder,
}

struct AddFiles {
    filter: String,
    force: bool,
}

pub(crate) struct ApplyDialog {
    target: Target,
    config_dir: Option<ConfigDir>,
    prefs: PatchPrefs,
    source: Source,
    file: PathField,
    folder: PathField,
    state: Option<State>,
    reading: Option<Receiver<Result<State, String>>>,
    selected: Option<usize>,
    scroll: ListScroll,
    add: Option<AddFiles>,
    /// A patch was applied without error: close once nothing is in progress.
    close_when_idle: bool,
    message: Option<(&'static str, String, Icon)>,
}

impl ApplyDialog {
    pub(crate) fn new(target: Target, config_dir: Option<ConfigDir>) -> Self {
        let prefs = config_dir
            .as_ref()
            .map_or_else(PatchPrefs::default, PatchPrefs::load);
        let mut dialog = Self {
            target,
            config_dir,
            prefs,
            source: Source::File,
            file: PathField::default(),
            folder: PathField::default(),
            state: None,
            reading: None,
            selected: None,
            scroll: ListScroll::default(),
            add: None,
            close_when_idle: false,
            message: None,
        };
        dialog.read();
        dialog
    }

    pub(crate) fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    pub(crate) fn read(&mut self) {
        let (tx, rx) = mpsc::channel();
        match self.target.spawn(tx, State::read) {
            Ok(()) => self.reading = Some(rx),
            Err(e) => self.message = Some((tr("Apply patch"), e, Icon::Warning)),
        }
    }

    pub(crate) fn poll(&mut self) {
        let Some(rx) = &self.reading else { return };
        let Ok(state) = rx.try_recv() else { return };
        self.reading = None;
        match state {
            Ok(state) => {
                let current = state
                    .patches
                    .iter()
                    .position(|p| p.state == AmPatchState::Current);
                self.selected = current;
                self.scroll.reveal = current;
                self.state = Some(state);
            }
            Err(e) => self.message = Some((tr("Apply patch"), e, Icon::Warning)),
        }
    }

    /// git ran; read what it left.
    pub(crate) fn applied(&mut self, succeeded: bool) {
        self.close_when_idle = succeeded;
        self.read();
    }

    /// What "Apply patch" asks git to do, or why it cannot.
    fn work(&self) -> Result<Work, String> {
        let none = || tr("Please select a patch to apply").to_owned();
        let base = &self.target.work_tree;
        let ignore_whitespace = self.prefs.ignore_whitespace;
        let options = AmOptions {
            sign_off: self.prefs.sign_off,
            ignore_whitespace,
        };
        match self.source {
            Source::File => {
                let file = self.file.path(base).ok_or_else(none)?;
                if !file.is_file() {
                    return Err(trf("{0} is not a file.", &[&file.display()]));
                }
                if is_diff_file(&file).map_err(|e| error_text(&e))? {
                    Ok(Work::ApplyDiff {
                        file,
                        ignore_whitespace,
                    })
                } else {
                    Ok(Work::Mail {
                        files: vec![file],
                        options,
                    })
                }
            }
            Source::Folder => {
                let folder = self.folder.path(base).ok_or_else(none)?;
                let files: Vec<PathBuf> = patch_files_in(&folder).map_err(|e| error_text(&e))?;
                if files.is_empty() {
                    return Err(trf("There is no file in {0}.", &[&folder.display()]));
                }
                Ok(Work::Mail { files, options })
            }
        }
    }

    /// `covered`: the process window or another dialog lies over this one.
    pub(super) fn show(&mut self, ctx: &Context, covered: bool, asked: &mut Asked) {
        let state = self.state.as_ref();
        let am = state
            .and_then(|s| s.operation.as_ref())
            .filter(|o| o.operation == Operation::Am);
        let in_patch = am.is_some();
        let staged_before = am.is_some_and(|o| o.staged_before);
        let conflicts = state.is_some_and(|s| s.conflicts);
        if self.close_when_idle
            && self.reading.is_none()
            && state.is_some_and(|s| s.operation.is_none())
        {
            asked.close = true;
            return;
        }
        let busy = self.reading.is_some() || state.is_none();
        let tree = self.target.work_tree.display();
        let title = format!("{} ({tree})", tr("Apply patch"));
        let mut apply = false;
        let ((), close) = dialogs::dialog(ctx, "apply_patch_dialog", &title, WIDTH, |ui| {
            ui.add_enabled_ui(!in_patch, |ui| {
                self.sources(ui);
                ui.horizontal(|ui| {
                    let mut ignore = self.prefs.ignore_whitespace;
                    if ui.checkbox(&mut ignore, tr("Ignore Wh.spc.")).changed() {
                        remember(&mut self.prefs, self.config_dir.as_ref(), |p| {
                            p.ignore_whitespace = ignore;
                        });
                    }
                    let mut sign_off = self.prefs.sign_off;
                    if ui.checkbox(&mut sign_off, tr("Sign-Off")).changed() {
                        remember(&mut self.prefs, self.config_dir.as_ref(), |p| {
                            p.sign_off = sign_off;
                        });
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        apply = action(ui, tr("Apply patch"), !busy, !in_patch);
                    });
                });
            });
            ui.add_space(6.0);
            ui.horizontal_top(|ui| {
                let width = ui.available_width() - BUTTONS - ui.spacing().item_spacing.x;
                ui.allocate_ui(vec2(width, LIST_HEIGHT), |ui| self.patches(ui, asked));
                ui.vertical(|ui| {
                    ui.set_width(BUTTONS);
                    if action(ui, tr("Add files"), true, false) {
                        self.add = Some(AddFiles {
                            filter: ".".to_owned(),
                            force: false,
                        });
                    }
                    if action(ui, tr("Solve conflicts"), conflicts, conflicts) {
                        asked.out.then = Some(OpCommand::ResolveConflicts);
                    }
                    let resolved = in_patch && !conflicts && !staged_before && !busy;
                    if action(ui, tr("Conflicts resolved"), resolved, resolved) {
                        asked.out.then = Some(OpCommand::Continue(Operation::Am));
                    }
                    if action(ui, tr("Skip patch"), in_patch && !busy, false) {
                        asked.out.then = Some(OpCommand::Skip(Operation::Am));
                    }
                    if action(ui, tr("Abort patch"), in_patch && !busy, false) {
                        asked.out.then = Some(OpCommand::Abort(Operation::Am));
                    }
                });
            });
            if conflicts {
                error_line(ui, tr("There are unresolved merge conflicts\n").trim_end());
            } else if staged_before {
                error_line(
                    ui,
                    tr("No patch was applied, because changes were staged. Abort keeps them."),
                );
            }
            button_row(ui, |ui| {
                if button(ui, tr("Close"), true).clicked() {
                    asked.close = true;
                }
                if busy {
                    ui.spinner();
                }
            });
        });
        if apply {
            match self.work() {
                Ok(work) => asked.work = Some(work),
                Err(e) => self.message = Some((tr("Apply patch"), e, Icon::Warning)),
            }
            ctx.request_repaint();
        }
        let above = self.add_files(ctx, covered, asked);
        if !show_message(ctx, &mut self.message) && !above && !covered {
            asked.close |= close;
        }
    }

    /// "Patch file" or "Patch directory".
    fn sources(&mut self, ui: &mut Ui) {
        let base = self.target.work_tree.clone();
        for (source, text) in [
            (Source::File, tr("Patch file")),
            (Source::Folder, tr("Patch directory")),
        ] {
            ui.horizontal_top(|ui| {
                ui.allocate_ui(vec2(LABEL, metrics::TEXT_BOX_HEIGHT), |ui| {
                    ui.set_min_width(LABEL);
                    widgets::radio_value(ui, &mut self.source, source, text);
                });
                ui.vertical(|ui| {
                    let (field, label, kind, id, browse) = match source {
                        Source::File => (
                            &mut self.file,
                            tr("File:"),
                            Kind::File,
                            "apply_files",
                            tr("Browse for a patch file"),
                        ),
                        Source::Folder => (
                            &mut self.folder,
                            tr("Folder:"),
                            Kind::Folder,
                            "apply_folders",
                            tr("Browse for a patch directory"),
                        ),
                    };
                    let changed = field.show(ui, label, 48.0, kind, id, &base, browse);
                    if changed.changed {
                        self.source = source;
                    }
                });
            });
        }
    }

    /// The patches of the `am` in progress.
    fn patches(&mut self, ui: &mut Ui, asked: &mut Asked) {
        let patches: &[AmPatch] = self.state.as_ref().map_or(&[], |s| &s.patches);
        let columns = [
            column(tr("Status"), 70.0),
            column(tr("Name"), 60.0),
            column(tr("Subject"), 0.0),
            column(tr("Author"), 120.0),
            column(tr("Date"), 150.0),
        ];
        let selected = self.selected;
        let status = |state: AmPatchState| match state {
            AmPatchState::Applied => tr("Applied"),
            AmPatchState::Current => tr("Next"),
            AmPatchState::Skipped => tr("Skipped"),
            AmPatchState::Pending => "",
        };
        let response = table::show(
            ui,
            "am_patches",
            &columns,
            patches.len(),
            LIST_HEIGHT,
            selected,
            &mut self.scroll,
            |at| {
                let patch = &patches[at];
                let name = patch
                    .file
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                Row {
                    cells: vec![
                        Cow::Borrowed(status(patch.state)),
                        Cow::Owned(name),
                        Cow::Borrowed(&patch.message.subject),
                        Cow::Borrowed(&patch.message.author),
                        Cow::Borrowed(&patch.message.date),
                    ],
                    label: format!("{} {}", status(patch.state), patch.message.subject)
                        .trim()
                        .to_owned(),
                    selected: selected == Some(at),
                    icon: None,
                }
            },
            None,
        );
        if let Some((at, _)) = response.clicked {
            self.selected = Some(at);
        }
        if let Some(at) = response.moved {
            self.selected = Some(at);
        }
        if let Some(at) = response.double_clicked {
            asked.out.view_patch = Some(Some(patches[at].file.clone()));
        }
    }

    /// GE's `FormAddFiles`. Returns whether it is up.
    fn add_files(&mut self, ctx: &Context, covered: bool, asked: &mut Asked) -> bool {
        let Some(add) = &mut self.add else {
            return false;
        };
        let mut run = None;
        let mut done = false;
        let ((), close) = dialogs::dialog(ctx, "add_files_dialog", tr("Add files"), 420.0, |ui| {
            ui.horizontal(|ui| {
                let label = ui.label(tr("Filter")).id;
                ui.add(widgets::text_box(&mut add.filter).desired_width(f32::INFINITY))
                    .labelled_by(label);
            });
            ui.checkbox(&mut add.force, tr("Force"));
            button_row(ui, |ui| {
                done = button(ui, tr("Close"), true).clicked();
                if button(ui, tr("Add files"), !add.filter.trim().is_empty()).clicked() {
                    run = Some(false);
                }
                if button(ui, tr("Show files"), !add.filter.trim().is_empty()).clicked() {
                    run = Some(true);
                }
            });
        });
        if let Some(dry_run) = run {
            asked.work = Some(Work::AddFiles {
                filter: add.filter.trim().to_owned(),
                force: add.force,
                dry_run,
            });
            if !dry_run {
                self.add = None;
            }
        } else if done || (close && !covered) {
            self.add = None;
            ctx.request_repaint();
        }
        true
    }
}

/// A button of the right-hand column; the next step is filled.
fn action(ui: &mut Ui, text: &str, enabled: bool, next: bool) -> bool {
    let size = vec2(BUTTONS, metrics::DIALOG_BUTTON_HEIGHT);
    let mut button = egui::Button::new(text).min_size(size);
    if next && enabled {
        button = button.fill(palette().notice_bg);
    }
    ui.add_enabled(enabled, button).clicked()
}
