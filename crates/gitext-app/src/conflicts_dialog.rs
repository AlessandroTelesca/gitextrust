//! "Resolve merge conflicts" (GE's `FormResolveConflicts`): the conflicted files, what each side
//! is, and the ways to solve one: a merge tool, taking a version, deleting, marking it solved.
//! The browse window opens it, and so does the banner of the commit dialog, which embeds its
//! own.
//!
//! Taking a side or deleting overwrites the file in the work tree. That is asked about first
//! unless the file holds nothing but what git wrote ([`is_untouched`]); in doubt it is asked.
//!
//! GE's "Start mergetool" for all files, "Open", "Open With", "Show in folder" and "File
//! history" are not offered.

use gitext_i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

use egui::{Align, Context, Key, Layout, Modifiers, Role, ScrollArea, Sense, Ui, WidgetInfo, vec2};
use gitext_git::{
    CancelToken, ConflictKind, ConflictedFile, GitError, GitRunner, Operation, RemoteContext,
    Resolution, Side, SideLabels, list_conflicts, mark_resolved, merge_tool_config,
    operation_state, resolve, run_merge_tool, side_labels, write_conflict_stage,
};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, icons, widgets};

use crate::commit_window::has_conflict_markers;
use crate::dialogs;
use crate::ops::{OpCommand, Target};
use crate::sequencer_ops::error_text;
use crate::submodule_dialogs::{MergeAnswer, MergeSubmodule};

const WIDTH: f32 = 720.0;
const LIST_HEIGHT: f32 = 160.0;
const ROW_HEIGHT: f32 = 20.0;

/// What the dialog asks of its owner after a frame.
#[derive(Default)]
pub(crate) struct ConflictsResult {
    /// Files or the index changed.
    pub(crate) changed: bool,
    /// The dialog is over.
    pub(crate) close: bool,
    /// Open the commit dialog.
    pub(crate) commit: bool,
    /// Continue or abort the operation.
    pub(crate) then: Option<OpCommand>,
}

struct Data {
    files: Vec<ConflictedFile>,
    labels: SideLabels,
    /// The configured merge tool.
    tool: Option<String>,
    operation: Option<Operation>,
}

/// What is done to one file.
#[derive(Clone, Debug)]
enum Deed {
    Take(Side),
    Delete,
    MarkSolved,
    Save(Side, PathBuf),
}

struct Request {
    path: PathBuf,
    deed: Deed,
    /// The user was asked and said yes.
    confirmed: bool,
}

enum Event {
    Read(Result<Data, String>),
    /// The command needs a yes first: the question.
    Ask(Request, String),
    Done(Result<(), String>),
    Tool(Result<gitext_git::MergeToolResult, String>, PathBuf),
}

enum Prompt {
    Info(&'static str, String, Icon),
    Confirm(Request, String),
    /// Everything is solved: commit, or continue the operation.
    AllSolved(Option<Operation>),
}

struct SaveAs {
    path: PathBuf,
    sides: Vec<Side>,
    side: Side,
    destination: String,
}

pub(crate) struct ConflictsDialog {
    target: Target,
    /// Embedded in the commit dialog: nothing to hand on to the browse window.
    in_commit_window: bool,
    events: (Sender<Event>, Receiver<Event>),
    data: Option<Data>,
    selected: Option<PathBuf>,
    /// A read or a command is running.
    running: bool,
    /// The merge tool is open.
    tool: Option<CancelToken>,
    prompt: Option<Prompt>,
    save_as: Option<SaveAs>,
    /// The window of a conflicted submodule.
    submodule: Option<Box<MergeSubmodule>>,
    /// There were conflicts while the dialog was open.
    had_files: bool,
    changed: bool,
    close: bool,
    drawn: bool,
}

/// What the files of `path`'s stages are called in the text.
fn side_line(labels: &SideLabels, file: &ConflictedFile, side: Side) -> String {
    let what = if side.stage(file).id.is_some() {
        file.path.display().to_string()
    } else if side == Side::Base {
        tr("no base").to_owned()
    } else {
        tr("deleted").to_owned()
    };
    format!("{}: {what}", labels.label(side))
}

fn kind_name(kind: ConflictKind) -> &'static str {
    match kind {
        ConflictKind::BothModified => tr("both modified"),
        ConflictKind::BothAdded => tr("both added"),
        ConflictKind::BothDeleted => tr("both deleted"),
        ConflictKind::DeletedByUs | ConflictKind::DeletedByThem => tr("modified and deleted"),
        ConflictKind::AddedByUs | ConflictKind::AddedByThem => tr("added by one side"),
    }
}

/// GE's sentence about the file, with the sides named as the labels name them.
fn description(labels: &SideLabels, kind: ConflictKind) -> String {
    let (ours, theirs) = (labels.label(Side::Ours), labels.label(Side::Theirs));
    match kind {
        ConflictKind::BothModified => trf(
            "The file has been changed both in {0} and in {1}. Merge the changes.",
            &[&ours, &theirs],
        ),
        ConflictKind::BothAdded => trf(
            "A file with the same name has been created in {0} and in {1}. Choose the \
             file you want to keep or merge the files.",
            &[&ours, &theirs],
        ),
        ConflictKind::BothDeleted => trf(
            "The file has been deleted both in {0} and in {1}.",
            &[&ours, &theirs],
        ),
        ConflictKind::DeletedByUs => trf(
            "The file has been deleted in {0} and modified in {1}. Choose to delete the \
             file or keep the modified version.",
            &[&ours, &theirs],
        ),
        ConflictKind::DeletedByThem => trf(
            "The file has been modified in {0} and deleted in {1}. Choose to delete the \
             file or keep the modified version.",
            &[&ours, &theirs],
        ),
        ConflictKind::AddedByUs => trf("Only {0} has this file, usually after a rename.", &[&ours]),
        ConflictKind::AddedByThem => trf(
            "Only {0} has this file, usually after a rename.",
            &[&theirs],
        ),
    }
}

/// Both sides have a file, so there is something to merge.
fn two_sided(kind: ConflictKind) -> bool {
    matches!(kind, ConflictKind::BothModified | ConflictKind::BothAdded)
}

/// Lines that begin a part of a conflict, without their label.
fn without_labels(text: &[u8]) -> Vec<&[u8]> {
    text.split(|&b| b == b'\n')
        .map(|line| {
            let marker = [b"<<<<<<<", b">>>>>>>", b"|||||||"]
                .iter()
                .any(|m| line.starts_with(*m));
            if marker { &line[..7] } else { line }
        })
        .collect()
}

/// Whether the work tree file of `file` holds nothing but what git put there: one of the
/// versions, or the merge with its conflict markers as `git merge-file` makes it too.
/// Overwriting it then loses nothing.
pub(crate) fn is_untouched(runner: &GitRunner, file: &ConflictedFile) -> bool {
    let full = runner.cwd().join(&file.path);
    match full.symlink_metadata() {
        Ok(m) if m.is_file() => {}
        // Nothing there, a link or a submodule: nothing written by hand.
        Ok(_) => return true,
        Err(e) => return e.kind() == std::io::ErrorKind::NotFound,
    }
    let Ok(work) = std::fs::read(&full) else {
        return false;
    };
    let Ok(out) = runner.run_ok(["rev-parse", "--git-path", "gitextrust-check"]) else {
        return false;
    };
    let dir = runner.cwd().join(out.stdout_lossy().trim_end());
    if std::fs::create_dir_all(&dir).is_err() {
        return false;
    }
    let untouched = (|| {
        let [ours, base, theirs] = [
            (Side::Ours, "ours"),
            (Side::Base, "base"),
            (Side::Theirs, "theirs"),
        ]
        .map(|(side, name)| (side, dir.join(name)));
        for (side, path) in [&ours, &base, &theirs] {
            if side.stage(file).id.is_some() {
                write_conflict_stage(runner, &file.path, *side, path).ok()?;
                if std::fs::read(path).ok()? == work {
                    return Some(true);
                }
            } else if *side == Side::Base {
                std::fs::write(path, []).ok()?;
            }
        }
        // A merge with markers needs both sides.
        if ours.0.stage(file).id.is_none() || theirs.0.stage(file).id.is_none() {
            return Some(false);
        }
        let mut args: Vec<std::ffi::OsString> = vec!["merge-file".into(), "-p".into()];
        args.extend([ours.1, base.1, theirs.1].map(Into::into));
        let merged = runner.run(args).ok()?;
        Some(without_labels(&merged.stdout) == without_labels(&work))
    })();
    let _ = std::fs::remove_dir_all(&dir);
    untouched.unwrap_or(false)
}

fn read(runner: &GitRunner) -> Result<Data, String> {
    let text = |e: GitError| error_text(&e);
    Ok(Data {
        files: list_conflicts(runner).map_err(text)?,
        labels: side_labels(runner).map_err(text)?,
        tool: merge_tool_config(runner)
            .map_err(text)?
            .effective()
            .map(str::to_owned),
        operation: operation_state(runner).map_err(text)?.map(|s| s.operation),
    })
}

/// Carry out `request`, or say what has to be agreed to first.
fn perform(runner: &GitRunner, request: Request) -> Event {
    let path = request.path.clone();
    if !request.confirmed {
        let question = match &request.deed {
            Deed::Take(_) | Deed::Delete => list_conflicts(runner)
                .ok()
                .and_then(|files| files.into_iter().find(|f| f.path == path))
                .filter(|file| !is_untouched(runner, file))
                .map(|_| {
                    trf(
                        "'{0}' was changed since git wrote the conflict. Your changes to it are \
                         lost if you go on.",
                        &[&path.display()],
                    )
                }),
            Deed::MarkSolved => has_conflict_markers(&runner.cwd().join(&path)).then(|| {
                trf(
                    "'{0}' still contains conflict markers. Mark it as solved anyway?",
                    &[&path.display()],
                )
            }),
            Deed::Save(_, destination) => runner
                .cwd()
                .join(destination)
                .symlink_metadata()
                .is_ok()
                .then(|| trf("'{0}' exists. Replace it?", &[&destination.display()])),
        };
        if let Some(question) = question {
            return Event::Ask(request, question);
        }
    }
    let done = match &request.deed {
        Deed::Take(side) => resolve(runner, &path, Resolution::Take(*side)),
        Deed::Delete => resolve(runner, &path, Resolution::Delete),
        Deed::MarkSolved => mark_resolved(runner, &[&path]),
        Deed::Save(side, destination) => write_conflict_stage(runner, &path, *side, destination),
    };
    Event::Done(done.map_err(|e| error_text(&e)))
}

impl ConflictsDialog {
    pub(crate) fn new(target: Target, in_commit_window: bool) -> Self {
        let mut dialog = Self {
            target,
            in_commit_window,
            events: mpsc::channel(),
            data: None,
            selected: None,
            running: false,
            tool: None,
            prompt: None,
            save_as: None,
            submodule: None,
            had_files: false,
            changed: false,
            close: false,
            drawn: false,
        };
        dialog.rescan();
        dialog
    }

    pub(crate) fn work_tree(&self) -> &Path {
        &self.target.work_tree
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.running || self.tool.is_some() || self.submodule.as_ref().is_some_and(|s| s.is_busy())
    }

    /// Whether the merge tool is open.
    pub(crate) fn has_tool(&self) -> bool {
        self.tool.is_some()
    }

    fn spawn(&mut self, job: impl FnOnce(&GitRunner) -> Event + Send + 'static) {
        match self.target.spawn(self.events.0.clone(), job) {
            Ok(()) => self.running = true,
            Err(e) => self.prompt = Some(Prompt::Info(tr("Merge conflicts"), e, Icon::Warning)),
        }
    }

    fn rescan(&mut self) {
        self.spawn(|runner| Event::Read(read(runner)));
    }

    fn after_merge(&mut self, answer: MergeAnswer) {
        if answer.close {
            self.submodule = None;
        }
        if answer.changed {
            self.changed = true;
            self.rescan();
        }
        if let Some((title, text, icon)) = answer.message {
            self.prompt = Some(Prompt::Info(title, text, icon));
        }
    }

    /// The window of the selected submodule's conflict.
    fn open_submodule(&mut self) {
        let Some((data, file)) = self.data.as_ref().zip(self.selected_file()) else {
            return;
        };
        let dialog = MergeSubmodule::new(self.target.clone(), file, &data.labels);
        self.submodule = Some(Box::new(dialog));
    }

    pub(crate) fn poll(&mut self) {
        if let Some(submodule) = &mut self.submodule {
            let answer = submodule.poll();
            self.after_merge(answer);
        }
        while let Ok(event) = self.events.1.try_recv() {
            self.running = false;
            match event {
                Event::Read(Ok(data)) => self.take(data),
                Event::Read(Err(e)) => {
                    self.prompt = Some(Prompt::Info(tr("Merge conflicts"), e, Icon::Warning));
                }
                Event::Ask(request, question) => {
                    self.prompt = Some(Prompt::Confirm(request, question));
                }
                Event::Done(done) => {
                    self.changed = true;
                    if let Err(e) = done {
                        self.prompt = Some(Prompt::Info(tr("Merge conflicts"), e, Icon::Warning));
                    }
                    self.rescan();
                }
                Event::Tool(result, path) => {
                    self.tool = None;
                    self.changed = true;
                    self.tool_ended(result, &path);
                    self.rescan();
                }
            }
        }
    }

    fn tool_ended(&mut self, result: Result<gitext_git::MergeToolResult, String>, path: &Path) {
        let result = match result {
            Ok(result) => result,
            Err(e) => {
                self.prompt = Some(Prompt::Info(tr("Mergetool"), e, Icon::Warning));
                return;
            }
        };
        let mut text = Vec::new();
        if !result.resolved {
            text.push(trf(
                "'{0}' is still in conflict.\n\n{1}",
                &[&path.display(), &result.result.output_log.trim_end()],
            ));
        }
        if let Some(backup) = &result.preserved_backup {
            text.push(trf(
                "The file as it was before is kept as '{0}'.",
                &[&backup.display()],
            ));
        }
        if !text.is_empty() {
            let icon = if result.resolved {
                Icon::Information
            } else {
                Icon::Warning
            };
            self.prompt = Some(Prompt::Info(tr("Mergetool"), text.join("\n\n"), icon));
        }
    }

    /// Show a new list, keeping the place in it.
    fn take(&mut self, data: Data) {
        let at = self.data.as_ref().and_then(|old| {
            let selected = self.selected.as_ref()?;
            old.files.iter().position(|f| &f.path == selected)
        });
        let kept = self
            .selected
            .take()
            .filter(|p| data.files.iter().any(|f| &f.path == p));
        self.selected = kept.or_else(|| {
            let next = at.unwrap_or(0).min(data.files.len().saturating_sub(1));
            data.files.get(next).map(|f| f.path.clone())
        });
        self.had_files |= !data.files.is_empty();
        self.data = Some(data);
        self.settle();
    }

    /// The last conflict was solved: say what comes next, once nothing else is being said.
    fn settle(&mut self) {
        let Some(data) = &self.data else {
            return;
        };
        if !data.files.is_empty() || !self.had_files || self.prompt.is_some() {
            return;
        }
        self.had_files = false;
        match data.operation {
            // The commit dialog is what this one lies over.
            _ if self.in_commit_window => self.close = true,
            operation => self.prompt = Some(Prompt::AllSolved(operation)),
        }
    }

    fn selected_file(&self) -> Option<&ConflictedFile> {
        let selected = self.selected.as_ref()?;
        self.data
            .as_ref()?
            .files
            .iter()
            .find(|f| &f.path == selected)
    }

    fn ask_for(&mut self, deed: Deed) {
        let Some(path) = self.selected.clone() else {
            return;
        };
        if self.is_busy() {
            return;
        }
        let request = Request {
            path,
            deed,
            confirmed: false,
        };
        self.spawn(move |runner| perform(runner, request));
    }

    fn open_tool(&mut self) {
        let Some(file) = self.selected_file() else {
            return;
        };
        if file.is_submodule() {
            if !self.is_busy() {
                self.open_submodule();
            }
            return;
        }
        if !two_sided(file.conflict.kind) || self.is_busy() {
            return;
        }
        let path = file.path.clone();
        let cancel = CancelToken::new();
        let context = RemoteContext {
            askpass: None,
            cancel: cancel.clone(),
        };
        let merged = path.clone();
        let spawned = self.target.spawn(self.events.0.clone(), move |runner| {
            let result = run_merge_tool(runner, &merged, None, &context, |_| {});
            Event::Tool(result.map_err(|e| error_text(&e)), merged)
        });
        match spawned {
            Ok(()) => self.tool = Some(cancel),
            Err(e) => self.prompt = Some(Prompt::Info(tr("Mergetool"), e, Icon::Warning)),
        }
    }

    fn save_as(&mut self) {
        let Some(file) = self.selected_file() else {
            return;
        };
        let sides: Vec<Side> = [Side::Ours, Side::Theirs, Side::Base]
            .into_iter()
            .filter(|s| s.stage(file).id.is_some())
            .collect();
        let Some(&side) = sides.first() else {
            return;
        };
        self.save_as = Some(SaveAs {
            path: file.path.clone(),
            sides,
            side,
            destination: suggested(&file.path, side),
        });
    }

    pub(crate) fn show(&mut self, ctx: &Context) -> ConflictsResult {
        let mut out = ConflictsResult {
            changed: std::mem::take(&mut self.changed),
            close: self.close,
            ..Default::default()
        };
        if self.close {
            return out;
        }
        if self.data.is_none() && self.prompt.is_none() {
            if self.is_busy() {
                dialogs::progress(ctx, tr("Reading the conflicts…"));
            } else {
                // The first read failed and its message is gone: there is nothing to show.
                self.close = true;
                out.close = true;
                ctx.request_repaint();
            }
            return out;
        }
        let covered = self.tool.is_some()
            || self.prompt.is_some()
            || self.save_as.is_some()
            || self.submodule.is_some();
        let keys = !covered && !self.running;
        let mut then = None;
        let (cancel, close) = dialogs::dialog(
            ctx,
            "conflicts_dialog",
            tr("Resolve merge conflicts"),
            // The stash window is narrower than the dialog.
            WIDTH.min(ctx.content_rect().width() - 30.0),
            |ui| {
                if covered {
                    ui.disable();
                }
                self.layout(ui, keys, &mut then)
            },
        );
        if !covered && !self.running && (close || cancel || then.is_some()) {
            out.close = true;
            out.then = then;
        }
        // One new window per frame: the one above waits.
        let hold = !self.drawn;
        self.drawn = true;
        if covered && hold {
            ctx.request_repaint();
        } else if self.tool.is_some() {
            self.show_tool(ctx);
        } else if self.prompt.is_some() {
            self.show_prompt(ctx, &mut out);
        } else if self.save_as.is_some() {
            self.show_save_as(ctx);
        } else if let Some(submodule) = &mut self.submodule {
            let answer = submodule.show(ctx);
            self.after_merge(answer);
        }
        out
    }

    /// The dialog itself. `true` when "Close" was clicked.
    fn layout(&mut self, ui: &mut Ui, keys: bool, then: &mut Option<OpCommand>) -> bool {
        ui.label(tr("Unresolved merge conflicts"));
        let open = self.list(ui, keys);
        let data = self.data.as_ref();
        let file = self.selected_file();
        let kind = file.map(|f| f.conflict.kind);
        let submodule = file.is_some_and(ConflictedFile::is_submodule);
        ui.add_space(4.0);
        let (text, lines) = match (data, file) {
            (Some(data), Some(file)) => (
                description(&data.labels, file.conflict.kind),
                [Side::Ours, Side::Base, Side::Theirs]
                    .map(|side| side_line(&data.labels, file, side))
                    .to_vec(),
            ),
            _ => (
                tr("There are no unresolved merge conflicts.").to_owned(),
                Vec::new(),
            ),
        };
        let text = if submodule {
            text.replace("The file", "The submodule")
        } else {
            text
        };
        ui.horizontal(|ui| {
            ui.add(icons::image(ui.ctx(), Icon::Information));
            ui.add(egui::Label::new(text).wrap());
        });
        for line in &lines {
            ui.label(line);
        }

        let tool = data.and_then(|d| d.tool.clone());
        let label = |side| data.map_or_else(String::new, |d: &Data| d.labels.label(side));
        let has = |side: Side| file.is_some_and(|f| side.stage(f).id.is_some());
        let mut deed = None;
        let mut merge = open;
        let mut save = false;
        let mut rescan = false;
        ui.add_space(8.0);
        // "Close" is a dialog button: the others have its height.
        ui.spacing_mut().interact_size.y = metrics::DIALOG_BUTTON_HEIGHT;
        ui.horizontal_wrapped(|ui| match kind {
            // GE solves it in `FormMergeSubmodule`: a tool and files do not apply.
            Some(_) if submodule => {
                merge |= ui.button(tr("Merge submodule...")).clicked();
            }
            Some(kind) if two_sided(kind) => {
                let name = tool.as_deref().unwrap_or("mergetool");
                merge |= ui.button(format!("{} {name}", tr("Open in"))).clicked();
                for side in [Side::Ours, Side::Theirs] {
                    if ui.button(trf("Choose {0}", &[&label(side)])).clicked() {
                        deed = Some(Deed::Take(side));
                    }
                }
                if has(Side::Base) && ui.button(tr("Choose base")).clicked() {
                    deed = Some(Deed::Take(Side::Base));
                }
            }
            Some(_) => {
                if ui.button(tr("Delete file")).clicked() {
                    deed = Some(Deed::Delete);
                }
                for side in [Side::Ours, Side::Theirs] {
                    let text = format!("{}, {}", tr("Keep modified"), label(side));
                    if has(side) && ui.button(text).clicked() {
                        deed = Some(Deed::Take(side));
                    }
                }
                if has(Side::Base) && ui.button(tr("Keep base file")).clicked() {
                    deed = Some(Deed::Take(Side::Base));
                }
            }
            None => {}
        });
        let operation = data.and_then(|d| d.operation);
        let mut cancel = false;
        ui.horizontal_wrapped(|ui| {
            let some = kind.is_some();
            if ui
                .add_enabled(some, egui::Button::new(tr("Mark as solved")))
                .clicked()
            {
                deed = Some(Deed::MarkSolved);
            }
            save = ui
                .add_enabled(
                    some && !submodule,
                    egui::Button::new(tr("Save version as...")),
                )
                .clicked();
            rescan = ui.button(tr("Rescan merge conflicts")).clicked();
            if let Some(operation) = operation
                && !self.in_commit_window
                && ui.button(trf("Abort {0}", &[&operation.name()])).clicked()
            {
                *then = Some(OpCommand::Abort(operation));
            }
            // Longer texts may have filled the row: then the last button starts a new one.
            if ui.available_size_before_wrap().x < metrics::DIALOG_BUTTON_MIN_WIDTH + 8.0 {
                ui.end_row();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let size = vec2(
                    metrics::DIALOG_BUTTON_MIN_WIDTH,
                    metrics::DIALOG_BUTTON_HEIGHT,
                );
                cancel = ui
                    .add(egui::Button::new(tr("Close")).min_size(size))
                    .clicked();
            });
        });
        if self.running {
            ui.spinner();
        }

        // GE's hotkeys.
        if keys {
            ui.input_mut(|i| {
                let mut key = |key| i.consume_key(Modifiers::NONE, key);
                if key(Key::M) {
                    merge = true;
                }
                let files = kind.is_some() && !submodule;
                if key(Key::L) && files {
                    deed = Some(Deed::Take(Side::Ours));
                }
                if key(Key::R) && files {
                    deed = Some(Deed::Take(Side::Theirs));
                }
                if key(Key::B) && files {
                    deed = Some(Deed::Take(Side::Base));
                }
                rescan |= key(Key::F5);
            });
        }
        if let Some(deed) = deed {
            self.ask_for(deed);
        }
        if merge {
            self.open_tool();
        }
        if save {
            self.save_as();
        }
        if rescan && !self.is_busy() {
            self.rescan();
        }
        cancel
    }

    /// The files. `true` when one was double-clicked.
    fn list(&mut self, ui: &mut Ui, keys: bool) -> bool {
        let p = palette();
        let Some(data) = &self.data else {
            return false;
        };
        let mut clicked = None;
        let mut open = false;
        if keys {
            let at = data
                .files
                .iter()
                .position(|f| Some(&f.path) == self.selected.as_ref());
            let step = ui.input_mut(|i| {
                if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                    1
                } else if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                    -1
                } else {
                    0
                }
            });
            if step != 0
                && let Some(at) = at
                && let Some(file) = data.files.get(at.saturating_add_signed(step))
            {
                clicked = Some(file.path.clone());
            }
        }
        egui::Frame::NONE
            .fill(p.input_bg)
            .stroke((1.0, p.control_border))
            .show(ui, |ui| {
                let size = vec2(ui.available_width(), LIST_HEIGHT);
                ui.allocate_ui(size, |ui| {
                    ui.set_min_size(size);
                    widgets::scroll_area(ui, ScrollArea::vertical(), |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for file in &data.files {
                            let selected = Some(&file.path) == self.selected.as_ref();
                            let name = file.path.display().to_string();
                            let (rect, response) = ui.allocate_exact_size(
                                vec2(ui.available_width(), ROW_HEIGHT),
                                Sense::click(),
                            );
                            response.widget_info(|| {
                                WidgetInfo::selected(Role::ListItem, true, selected, name.clone())
                            });
                            if selected {
                                ui.painter().rect_filled(rect, 0.0, p.tree_selection_bg);
                            }
                            let font = egui::FontId::proportional(metrics::UI_FONT_SIZE);
                            ui.painter().text(
                                rect.left_center() + vec2(4.0, 0.0),
                                egui::Align2::LEFT_CENTER,
                                &name,
                                font.clone(),
                                p.text,
                            );
                            ui.painter().text(
                                rect.right_center() - vec2(4.0, 0.0),
                                egui::Align2::RIGHT_CENTER,
                                kind_name(file.conflict.kind),
                                font,
                                p.text,
                            );
                            if response.clicked() {
                                clicked = Some(file.path.clone());
                            }
                            open |= response.double_clicked();
                        }
                    });
                });
            });
        if let Some(path) = clicked {
            self.selected = Some(path);
        }
        open
    }

    fn show_tool(&mut self, ctx: &Context) {
        let (abort, _) = dialogs::dialog(ctx, "merge_tool_dialog", tr("Mergetool"), 340.0, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("Waiting for the merge tool to close…"));
            });
            ui.add_space(8.0);
            ui.label(tr("Aborting closes it: what was not saved there is lost."));
            ui.button(tr("Abort merge tool")).clicked()
        });
        if abort && let Some(cancel) = &self.tool {
            cancel.cancel();
        }
    }

    fn show_prompt(&mut self, ctx: &Context, out: &mut ConflictsResult) {
        let Some(prompt) = &self.prompt else {
            return;
        };
        let answer = match prompt {
            Prompt::Info(title, text, icon) => {
                let text = dialogs::sentence(text);
                dialogs::choose(ctx, title, &text, *icon, None, &[(tr("OK"), true)], 0)
            }
            Prompt::Confirm(_, question) => dialogs::choose(
                ctx,
                tr("Merge conflicts"),
                question,
                Icon::Warning,
                None,
                &[(tr("Yes"), true), (tr("Cancel"), true)],
                1,
            ),
            Prompt::AllSolved(operation) => {
                let text = match operation {
                    None | Some(Operation::Merge) => tr(
                        "All merge conflicts are resolved, you can commit.\nDo you want to \
                         commit now?",
                    )
                    .to_owned(),
                    Some(Operation::Am) => tr("All merge conflicts are resolved.\nDo you want to \
                                            go on applying the patches?")
                    .to_owned(),
                    Some(operation) => trf(
                        "All merge conflicts are resolved.\nDo you want to continue the {0} now?",
                        &[&operation.name()],
                    ),
                };
                let buttons = [(tr("Yes"), true), (tr("No"), true)];
                dialogs::choose(
                    ctx,
                    tr("Commit"),
                    &text,
                    Icon::Information,
                    None,
                    &buttons,
                    0,
                )
            }
        };
        let Some(answer) = answer else {
            return;
        };
        ctx.request_repaint();
        let yes = answer == Some(0);
        match self.prompt.take() {
            Some(Prompt::Confirm(mut request, _)) if yes => {
                request.confirmed = true;
                self.spawn(move |runner| perform(runner, request));
            }
            Some(Prompt::AllSolved(operation)) => {
                out.close = true;
                if yes {
                    match operation {
                        None | Some(Operation::Merge) => out.commit = true,
                        Some(operation) => out.then = Some(OpCommand::Continue(operation)),
                    }
                }
            }
            // What had to wait for the box.
            Some(Prompt::Info(..)) => self.settle(),
            _ => {}
        }
    }

    fn show_save_as(&mut self, ctx: &Context) {
        let labels = self.data.as_ref().map(|d| &d.labels);
        let Some(save) = &mut self.save_as else {
            return;
        };
        let (answer, close) = dialogs::dialog(ctx, "save_as_dialog", tr("Save as"), 460.0, |ui| {
            for &side in &save.sides {
                let name = labels.map_or_else(String::new, |l| l.label(side));
                let text = trf("Version of {0}", &[&name]);
                if widgets::radio_value(ui, &mut save.side, side, text).changed() {
                    save.destination = suggested(&save.path, side);
                }
            }
            let label = ui.label(tr("File, relative to the work tree")).id;
            ui.add(
                widgets::text_box(&mut save.destination)
                    .id(egui::Id::unique("save_as_path"))
                    .desired_width(f32::INFINITY),
            )
            .labelled_by(label);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let ready = !save.destination.trim().is_empty();
                if ui
                    .add_enabled(ready, egui::Button::new(tr("Save")))
                    .clicked()
                {
                    return Some(true);
                }
                ui.button(tr("Cancel")).clicked().then_some(false)
            })
            .inner
        });
        let save = match answer {
            Some(true) => self.save_as.take(),
            Some(false) => {
                self.save_as = None;
                None
            }
            None => {
                if close {
                    self.save_as = None;
                }
                None
            }
        };
        if let Some(save) = save {
            self.selected = Some(save.path);
            self.ask_for(Deed::Save(
                save.side,
                PathBuf::from(save.destination.trim()),
            ));
        }
        ctx.request_repaint();
    }
}

/// `a.txt` of the ours side is suggested as `a.txt.ours`.
fn suggested(path: &Path, side: Side) -> String {
    let side = match side {
        Side::Base => "base",
        Side::Ours => "ours",
        Side::Theirs => "theirs",
    };
    format!("{}.{side}", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_labels_of_markers_are_ignored() {
        let git = b"a\n<<<<<<< HEAD\nb\n=======\nc\n>>>>>>> other\n";
        let ours = b"a\n<<<<<<< x\nb\n=======\nc\n>>>>>>> y\n";
        assert_eq!(without_labels(git), without_labels(ours));
        // Both sides kept, the markers taken out: that is work to lose.
        assert_ne!(without_labels(git), without_labels(b"a\nb\nc\n"));
    }
}
