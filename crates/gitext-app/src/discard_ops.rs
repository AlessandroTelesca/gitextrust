//! The commands that throw work away or take a commit back: "Reset changes" (GE's
//! `FormResetChanges`), "Clean working directory" (`FormCleanupRepository`) and "Undo last
//! commit" (`FormBrowse`). The main window reaches them through [`crate::ops`], the commit window
//! has its own.
//!
//! Every one of them lists what it is about to do and asks first. git runs on a thread of its
//! own.

use gitext_i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

use egui::{Align, Context, Layout, RichText, ScrollArea, TextEdit, Ui, vec2};
use gitext_git::{
    CleanMode, CleanOptions, CleanPlan, CleanReport, Operation, ResetChangesPreview,
    ResetChangesReport, ResetOutdated, ResetScope, Undo, UndoRefusal, UndoableCommit,
    check_undo_last_commit, clean, clean_preview, preview_reset_changes, reset_changes,
    undo_last_commit,
};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, icons, widgets};

use crate::branch_dialogs::group;
use crate::browse::display;
use crate::config::{CommitPrefs, ConfigDir, Prefs};
use crate::dialogs::{self, sentence};
use crate::ops::Target;

const RESET_ID: &str = "reset_all_changes";
const CLEAN_ID: &str = "clean_working_directory";
const CONFIRM_CLEAN_ID: &str = "confirm_cleanup";
const UNDO_ID: &str = "undo_last_commit";
const PROGRESS: &str = "Reading…";
/// Most paths a confirmation lists.
const LISTED: usize = 500;
const LIST_HEIGHT: f32 = 160.0;
const ASK_WIDTH: f32 = 480.0;
const CLEAN_WIDTH: f32 = 600.0;
const LOG_HEIGHT: f32 = 140.0;

/// What a menu entry or a button asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DiscardCommand {
    /// "Reset changes" of everything, or of the work tree against the index only.
    Reset(ResetScope),
    /// "Clean working directory".
    Clean,
    UndoLastCommit,
}

/// What the owner has to do after [`DiscardOps::poll`] or [`DiscardOps::show`].
#[derive(Default)]
pub(crate) struct Outcome {
    /// git changed something: read the repository again.
    pub(crate) changed: bool,
    /// A message box: title, text and icon.
    pub(crate) message: Option<(&'static str, String, Icon)>,
}

impl Outcome {
    fn tell(&mut self, title: &'static str, text: impl Into<String>) {
        self.message = Some((title, sentence(&text.into()), Icon::Warning));
    }
}

enum Event {
    ResetPreview(Result<Box<ResetChangesPreview>, String>),
    ResetDone(Result<Result<ResetChangesReport, ResetOutdated>, String>),
    /// The answer of a "Preview" (`false`) or of the listing before a "Cleanup" (`true`).
    CleanList(bool, Result<Box<CleanPlan>, String>),
    Cleaned(Result<CleanReport, String>),
    Checked(Result<Undo, String>),
    Undone(Result<Undo, String>),
}

/// The choices and the output box of "Clean working directory".
struct CleanForm {
    mode: CleanMode,
    directories: bool,
    submodules: bool,
    include_on: bool,
    /// One path per line.
    include: String,
    exclude_on: bool,
    exclude: String,
    log: String,
    busy: bool,
    /// What "Cleanup" asks about.
    confirm: Option<Box<CleanPlan>>,
}

impl Default for CleanForm {
    fn default() -> Self {
        Self {
            // GE starts with "all untracked files", which also deletes what is ignored: build
            // output, local settings. This dialog starts with the choice that deletes least.
            mode: CleanMode::NonIgnored,
            directories: true,
            submodules: false,
            include_on: false,
            include: String::new(),
            exclude_on: false,
            exclude: String::new(),
            log: String::new(),
            busy: false,
            confirm: None,
        }
    }
}

impl CleanForm {
    fn options(&self) -> CleanOptions {
        let lines = |on: bool, text: &str| -> Vec<String> {
            let lines = text.lines().map(str::trim).filter(|l| on && !l.is_empty());
            lines.map(str::to_owned).collect()
        };
        CleanOptions {
            mode: self.mode,
            directories: self.directories,
            include: lines(self.include_on, &self.include)
                .into_iter()
                .map(PathBuf::from)
                .collect(),
            exclude: lines(self.exclude_on, &self.exclude),
            submodules: self.submodules,
        }
    }

    fn say(&mut self, line: impl AsRef<str>) {
        self.log.push_str(line.as_ref());
        self.log.push('\n');
    }
}

enum State {
    /// Waiting for the list to ask about.
    Reading,
    AskReset {
        preview: Box<ResetChangesPreview>,
        delete_untracked: bool,
        /// The files changed while the question was open.
        outdated: bool,
    },
    Resetting,
    Clean(Box<CleanForm>),
    AskUndo {
        commit: UndoableCommit,
        dont_ask: bool,
    },
    Undoing,
}

struct Session {
    target: Target,
    events: (Sender<Event>, Receiver<Event>),
    state: State,
}

impl Session {
    fn spawn(
        &self,
        job: impl FnOnce(&gitext_git::GitRunner) -> Event + Send + 'static,
    ) -> Result<(), String> {
        self.target.spawn(self.events.0.clone(), job)
    }
}

/// The reset, cleanup or undo in progress, if any.
pub(crate) struct DiscardOps {
    config_dir: Option<ConfigDir>,
    session: Option<Session>,
}

fn failed(error: gitext_git::GitError) -> String {
    match error {
        gitext_git::GitError::Failed { stderr, .. } if !stderr.is_empty() => stderr,
        other => other.to_string(),
    }
}

fn title(command: DiscardCommand) -> &'static str {
    match command {
        DiscardCommand::Reset(_) => tr("Reset changes"),
        DiscardCommand::Clean => tr("Clean working directory"),
        DiscardCommand::UndoLastCommit => tr("Undo last commit"),
    }
}

fn operation_name(operation: Operation) -> &'static str {
    match operation {
        Operation::Am => tr("patch series (git am)"),
        other => other.name(),
    }
}

/// Why the last commit stays, in plain words.
fn refusal(why: UndoRefusal) -> String {
    match why {
        UndoRefusal::NoCommit => {
            tr("There is no commit to undo: the branch has no commit yet.").into()
        }
        UndoRefusal::FirstCommit => tr(
            "The last commit is the first one of the branch. There is no \
                                     commit to go back to.",
        )
        .into(),
        UndoRefusal::ParentMissing => tr("The commit before the last one is not in this shallow \
                                       clone, so the last commit cannot be undone here.")
        .into(),
        UndoRefusal::InProgress(operation) => trf(
            "A {0} is in progress. Finish or abort it first.",
            &[&operation_name(operation)],
        ),
        UndoRefusal::Conflicts => {
            tr("There are unresolved merge conflicts. Solve them first.").into()
        }
        UndoRefusal::HeadMoved => tr(
            "The last commit is not the one you were asked about any more. \
                                   Nothing was undone.",
        )
        .into(),
    }
}

/// GE's `FormResetChanges` asks in two sentences, translated each on its own.
pub(crate) fn reset_question() -> String {
    let question = tr("Are you sure you want to reset your changes?");
    let hint = tr("This will delete any uncommitted work.");
    format!("{question}\n\n{hint}")
}

/// A warning icon beside a text.
fn warning_text(ui: &mut Ui, text: &str) {
    ui.horizontal_top(|ui| {
        ui.add(icons::image(ui.ctx(), Icon::Warning));
        ui.add_space(6.0);
        ui.add(egui::Label::new(text).wrap());
    });
}

/// The paths a confirmation is about, one below the other.
fn path_list(ui: &mut Ui, id: &str, caption: &str, paths: &[String]) {
    if paths.is_empty() {
        return;
    }
    ui.add_space(6.0);
    ui.label(format!("{caption} ({}):", paths.len()));
    let p = palette();
    egui::Frame::NONE
        .fill(p.window_bg)
        .stroke(egui::Stroke::new(1.0, p.control_border))
        .inner_margin(egui::Margin::symmetric(4, 2))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let area = ScrollArea::vertical().id_salt(id).max_height(LIST_HEIGHT);
            widgets::scroll_area(ui, area, |ui| {
                ui.set_width(ui.available_width());
                for path in paths.iter().take(LISTED) {
                    ui.add(egui::Label::new(RichText::new(path).monospace()).truncate());
                }
                if paths.len() > LISTED {
                    ui.label(format!(
                        "… {}",
                        trf("and {0} more", &[&(paths.len() - LISTED)])
                    ));
                }
            });
        });
}

/// The two buttons of a question; `default` (0 or 1) has the keyboard at first. `Some` with the
/// one that was clicked.
fn buttons(
    ui: &mut Ui,
    id: &'static str,
    labels: [(&str, bool); 2],
    default: usize,
) -> Option<usize> {
    ui.add_space(10.0);
    let mut answer = None;
    let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT);
    ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
        let size = vec2(
            metrics::DIALOG_BUTTON_MIN_WIDTH,
            metrics::DIALOG_BUTTON_HEIGHT,
        );
        for (i, (label, enabled)) in labels.into_iter().enumerate().rev() {
            let button = ui.add_enabled(enabled, egui::Button::new(label).min_size(size));
            if i == default {
                dialogs::default_focus(ui, &button, id);
            }
            if button.clicked() {
                answer = Some(i);
            }
        }
    });
    answer
}

fn texts(paths: &[PathBuf]) -> Vec<String> {
    paths.iter().map(display).collect()
}

/// What a cleanup of `plan` removes, directories with a slash.
fn planned(plan: &CleanPlan) -> Vec<String> {
    plan.items()
        .iter()
        .map(|item| {
            let slash = if item.directory { "/" } else { "" };
            format!("{}{slash}", display(&item.path))
        })
        .collect()
}

impl DiscardOps {
    pub(crate) fn new(config_dir: Option<ConfigDir>) -> Self {
        Self {
            config_dir,
            session: None,
        }
    }

    /// Whether a dialog, a question or a command is in the way of everything else.
    pub(crate) fn is_active(&self) -> bool {
        self.session.is_some()
    }

    /// Whether git is running.
    pub(crate) fn is_busy(&self) -> bool {
        self.session.as_ref().is_some_and(|s| match &s.state {
            State::Reading | State::Resetting | State::Undoing => true,
            State::Clean(form) => form.busy,
            State::AskReset { .. } | State::AskUndo { .. } => false,
        })
    }

    /// Forget a question about another repository.
    pub(crate) fn retain(&mut self, work_tree: Option<&Path>) {
        let asks = !self.is_busy();
        if asks {
            self.session
                .take_if(|s| Some(s.target.work_tree.as_path()) != work_tree);
        }
    }

    fn prefs(&self) -> CommitPrefs {
        self.config_dir
            .as_ref()
            .map_or_else(CommitPrefs::default, CommitPrefs::load)
    }

    /// Start `command` on `target`; ignored while another one is in progress.
    pub(crate) fn run(&mut self, target: Target, command: DiscardCommand) -> Outcome {
        let mut out = Outcome::default();
        if self.session.is_some() {
            return out;
        }
        let state = match command {
            DiscardCommand::Clean => State::Clean(Box::default()),
            DiscardCommand::Reset(_) | DiscardCommand::UndoLastCommit => State::Reading,
        };
        let session = Session {
            target,
            events: mpsc::channel(),
            state,
        };
        let spawned = match command {
            DiscardCommand::Reset(scope) => session.spawn(move |runner| {
                let preview = preview_reset_changes(runner, scope);
                Event::ResetPreview(preview.map(Box::new).map_err(failed))
            }),
            DiscardCommand::UndoLastCommit => session
                .spawn(|runner| Event::Checked(check_undo_last_commit(runner).map_err(failed))),
            DiscardCommand::Clean => Ok(()),
        };
        match spawned {
            Ok(()) => self.session = Some(session),
            Err(e) => out.tell(title(command), e),
        }
        out
    }

    /// Take over what the threads sent.
    pub(crate) fn poll(&mut self) -> Outcome {
        let mut out = Outcome::default();
        while let Some(session) = &mut self.session {
            let event = match session.events.1.try_recv() {
                Ok(event) => event,
                // The session holds a sender.
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            };
            if !self.take(event, &mut out) {
                self.session = None;
            }
        }
        out
    }

    /// Returns whether the session goes on.
    fn take(&mut self, event: Event, out: &mut Outcome) -> bool {
        let without_asking = matches!(&event, Event::Checked(Ok(Ok(c))) if !c.merge)
            && self.prefs().undo_without_asking;
        let Some(session) = &mut self.session else {
            return false;
        };
        match event {
            Event::ResetPreview(Ok(preview)) => return ask_reset(session, preview, false, out),
            Event::ResetPreview(Err(e)) => {
                out.tell(tr("Reset changes"), e);
                return false;
            }
            Event::ResetDone(Ok(Err(ResetOutdated(preview)))) => {
                return ask_reset(session, preview, true, out);
            }
            Event::ResetDone(done) => {
                out.changed = true;
                match done {
                    Ok(Ok(report)) if !report.failed.is_empty() => {
                        let lines: Vec<String> = report
                            .failed
                            .iter()
                            .map(|(path, why)| format!("{}: {why}", display(path)))
                            .collect();
                        let text =
                            trf("These files were not deleted:\n\n{0}", &[&lines.join("\n")]);
                        out.tell(tr("Reset changes"), text);
                    }
                    Ok(_) => {}
                    Err(e) => out.tell(tr("Reset changes"), e),
                }
                return false;
            }
            Event::CleanList(then_clean, listed) => {
                let State::Clean(form) = &mut session.state else {
                    return false;
                };
                form.busy = false;
                match listed {
                    Err(e) => form.say(e),
                    Ok(plan) => {
                        if !then_clean {
                            for name in planned(&plan) {
                                form.say(trf("Would remove {0}", &[&name]));
                            }
                        }
                        for path in plan.skipped_repositories() {
                            let path = display(path);
                            form.say(trf("Skipping repository {0}", &[&path]));
                        }
                        if plan.is_empty() {
                            form.say(tr("Nothing to clean."));
                        } else if then_clean {
                            form.confirm = Some(plan);
                        }
                    }
                }
            }
            Event::Cleaned(done) => {
                out.changed = true;
                let State::Clean(form) = &mut session.state else {
                    return false;
                };
                form.busy = false;
                match done {
                    Err(e) => form.say(e),
                    Ok(report) => {
                        for path in &report.removed {
                            form.say(trf("Removing {0}", &[&display(path)]));
                        }
                        for path in &report.kept {
                            form.say(trf(
                                "Kept {0} (changed since it was listed, or not empty)",
                                &[&display(path)],
                            ));
                        }
                        for (path, why) in &report.failed {
                            form.say(trf("Failed to remove {0}: {1}", &[&display(path), &why]));
                        }
                        form.say(format!("{}.", tr("Done")));
                    }
                }
            }
            Event::Checked(Ok(Ok(commit))) => {
                if without_asking {
                    return undo(session, commit, out);
                }
                session.state = State::AskUndo {
                    commit,
                    dont_ask: false,
                };
            }
            Event::Checked(Ok(Err(why))) => {
                out.tell(tr("Undo last commit"), refusal(why));
                return false;
            }
            Event::Undone(Ok(Ok(_))) => {
                out.changed = true;
                return false;
            }
            Event::Undone(Ok(Err(why))) => {
                out.changed = true;
                out.tell(tr("Undo last commit"), refusal(why));
                return false;
            }
            Event::Checked(Err(e)) => {
                out.tell(tr("Undo last commit"), e);
                return false;
            }
            Event::Undone(Err(e)) => {
                out.changed = true;
                out.tell(tr("Undo last commit"), e);
                return false;
            }
        }
        true
    }

    /// Draw the dialog or the question.
    pub(crate) fn show(&mut self, ctx: &Context) -> Outcome {
        let mut out = Outcome::default();
        let Some(session) = &mut self.session else {
            return out;
        };
        let goes_on = match &mut session.state {
            State::Reading => {
                dialogs::progress(ctx, tr(PROGRESS));
                true
            }
            State::Resetting => {
                dialogs::progress(ctx, tr("Resetting changes…"));
                true
            }
            State::Undoing => {
                dialogs::progress(ctx, tr("Undoing the last commit…"));
                true
            }
            State::AskReset { .. } => show_reset(ctx, session, &mut out),
            State::AskUndo { .. } => show_undo(ctx, session, self.config_dir.as_ref(), &mut out),
            State::Clean(_) => show_clean(ctx, session, &mut out),
        };
        if !goes_on {
            self.session = None;
            ctx.request_repaint();
        }
        out
    }
}

fn show_undo(
    ctx: &Context,
    session: &mut Session,
    config_dir: Option<&ConfigDir>,
    out: &mut Outcome,
) -> bool {
    let State::AskUndo { commit, dont_ask } = &mut session.state else {
        return true;
    };
    let (answer, close) = dialogs::dialog(ctx, UNDO_ID, tr("Undo last commit"), ASK_WIDTH, |ui| {
        let what = match &commit.branch {
            Some(branch) => trf("Last commit of {0}:", &[&branch]),
            None => tr("Last commit (not on a branch):").to_owned(),
        };
        ui.label(what);
        ui.add(egui::Label::new(RichText::new(&commit.subject).monospace()).wrap());
        ui.add_space(8.0);
        ui.label(tr(
            "You will still be able to find all the commit's changes in the staging area\n\n\
             Do you want to continue?",
        ));
        if commit.merge {
            ui.add_space(8.0);
            warning_text(
                ui,
                tr(
                    "This is a merge commit. What the merged branch brought stays staged, but no \
                 longer as a merge: committing again makes an ordinary commit.",
                ),
            );
        } else {
            ui.add_space(8.0);
            ui.checkbox(dont_ask, tr("Don't ask me again"));
        }
        // A merge is not undone by a stray Enter.
        let default = usize::from(commit.merge);
        buttons(ui, UNDO_ID, [(tr("Yes"), true), (tr("No"), true)], default)
    });
    if answer == Some(0) {
        let (commit, dont_ask) = (commit.clone(), *dont_ask);
        if dont_ask && let Some(dir) = config_dir {
            // A file that cannot be written only means that it is asked again.
            let _ = CommitPrefs::update(dir, |p| p.undo_without_asking = true);
        }
        ctx.request_repaint();
        return undo(session, commit, out);
    }
    answer.is_none() && !close
}

/// Run the undo that was agreed to. Returns whether the session goes on.
fn undo(session: &mut Session, commit: UndoableCommit, out: &mut Outcome) -> bool {
    let id = commit.commit;
    let spawned =
        session.spawn(move |runner| Event::Undone(undo_last_commit(runner, id).map_err(failed)));
    match spawned {
        Ok(()) => {
            session.state = State::Undoing;
            true
        }
        Err(e) => {
            out.tell(tr("Undo last commit"), e);
            false
        }
    }
}

/// Show what `preview` found, or say that there is nothing. Returns whether the session goes on.
fn ask_reset(
    session: &mut Session,
    preview: Box<ResetChangesPreview>,
    outdated: bool,
    out: &mut Outcome,
) -> bool {
    // A reset of everything also gives up a merge, even one with nothing left to lose.
    let merge = preview.scope == ResetScope::All && preview.operation == Some(Operation::Merge);
    if !preview.has_changes() && !preview.has_new_files() && !merge {
        let text = tr("There are no changes to reset.").to_owned();
        out.message = Some((tr("Reset changes"), text, Icon::Information));
        return false;
    }
    // With only new files there is nothing else to reset (`FormResetChanges`).
    let delete_untracked = !preview.has_changes() && preview.has_new_files() && !outdated;
    session.state = State::AskReset {
        preview,
        delete_untracked,
        outdated,
    };
    true
}

fn show_reset(ctx: &Context, session: &mut Session, out: &mut Outcome) -> bool {
    let State::AskReset {
        preview,
        delete_untracked,
        outdated,
    } = &mut session.state
    else {
        return true;
    };
    let (answer, close) = dialogs::dialog(ctx, RESET_ID, tr("Reset changes"), ASK_WIDTH, |ui| {
        warning_text(ui, &reset_question());
        if *outdated {
            ui.add_space(6.0);
            warning_text(
                ui,
                tr(
                    "The files changed while this was open, and nothing was reset. This is what would \
                 be lost now.",
                ),
            );
        }
        if let Some(operation) = preview.operation {
            ui.add_space(6.0);
            let name = operation_name(operation);
            let text = if preview.scope == ResetScope::All && operation == Operation::Merge {
                tr("A merge is in progress. Resetting all changes aborts it.").to_owned()
            } else {
                trf(
                    "A {0} is in progress. It stays in progress after the reset.",
                    &[&name],
                )
            };
            warning_text(ui, &text);
        }
        let mut lost: Vec<String> = preview
            .lost(*delete_untracked)
            .into_iter()
            .map(display)
            .collect();
        if *delete_untracked {
            // Empty ones hold nothing, but go too.
            let folders = preview.untracked.items().iter().filter(|i| i.directory);
            lost.extend(folders.map(|i| format!("{}/", display(&i.path))));
        }
        path_list(ui, "lost_paths", tr("Lost by this reset"), &lost);
        path_list(
            ui,
            "conflicted_paths",
            tr("Left alone, in a merge conflict"),
            &texts(&preview.conflicted),
        );
        if preview.has_new_files() {
            ui.add_space(6.0);
            ui.checkbox(
                delete_untracked,
                tr("Also delete new files and/or directories"),
            );
        }
        let does_something = preview.has_changes()
            || (*delete_untracked && preview.has_new_files())
            || (preview.scope == ResetScope::All && preview.operation == Some(Operation::Merge));
        // `FormResetChanges`: `AcceptButton = btnCancel`.
        buttons(
            ui,
            RESET_ID,
            [(tr("Reset"), does_something), (tr("Cancel"), true)],
            1,
        )
    });
    if answer != Some(0) {
        return answer.is_none() && !close;
    }
    ctx.request_repaint();
    let (shown, delete) = (preview.clone(), *delete_untracked);
    let spawned = session.spawn(move |runner| {
        Event::ResetDone(reset_changes(runner, &shown, delete).map_err(failed))
    });
    match spawned {
        Ok(()) => {
            session.state = State::Resetting;
            true
        }
        Err(e) => {
            out.tell(tr("Reset changes"), e);
            false
        }
    }
}

/// A box for paths, one per line, under its checkbox.
fn path_box(ui: &mut Ui, on: &mut bool, text: &mut String, caption: &str, name: &str) {
    ui.checkbox(on, caption);
    ui.add_enabled_ui(*on, |ui| {
        let field = TextEdit::multiline(text)
            .hint_text(tr("(one path per line)"))
            .desired_rows(2)
            .desired_width(f32::INFINITY);
        ui.add(field)
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::MultilineTextInput, true, name));
    });
}

/// What the buttons of the cleanup dialog ask for.
enum CleanButton {
    Preview,
    Cleanup,
    Close,
}

fn clean_form(ui: &mut Ui, form: &mut CleanForm) -> Option<CleanButton> {
    let idle = !form.busy && form.confirm.is_none();
    ui.add_enabled_ui(idle, |ui| {
        group(
            ui,
            tr("Remove untracked files from working directory"),
            |ui| {
                for (mode, text) in [
                    (CleanMode::All, tr("Remove all untracked files")),
                    (
                        CleanMode::NonIgnored,
                        tr("Remove only non-ignored untracked files"),
                    ),
                    (
                        CleanMode::OnlyIgnored,
                        tr("Remove only ignored untracked files"),
                    ),
                ] {
                    widgets::radio_value(ui, &mut form.mode, mode, text);
                }
            },
        );
        ui.add_space(4.0);
        ui.checkbox(&mut form.directories, tr("Remove untracked directories"));
        ui.checkbox(&mut form.submodules, tr("Clean submodules recursively"));
        path_box(
            ui,
            &mut form.include_on,
            &mut form.include,
            tr("Affect the following directory path(s) only:"),
            tr("Paths to clean"),
        );
        path_box(
            ui,
            &mut form.exclude_on,
            &mut form.exclude,
            tr("Exclude the following file path(s):"),
            tr("Paths to keep"),
        );
    });
    ui.add_space(6.0);
    ui.label(tr("Log:"));
    let area = ScrollArea::vertical()
        .id_salt("cleanup_log")
        .max_height(LOG_HEIGHT)
        .min_scrolled_height(LOG_HEIGHT)
        .stick_to_bottom(true);
    widgets::scroll_area(ui, area, |ui| {
        // Read only: a `&str` cannot be typed into.
        let mut text = form.log.as_str();
        let log = TextEdit::multiline(&mut text)
            .font(egui::TextStyle::Monospace)
            .desired_rows(8)
            .desired_width(f32::INFINITY);
        let value = form.log.clone();
        ui.add(log).widget_info(|| {
            let mut info =
                egui::WidgetInfo::labeled(egui::Role::MultilineTextInput, true, tr("Log"));
            info.current_text_value = Some(value.clone());
            info
        });
    });
    ui.add_space(8.0);
    let mut clicked = None;
    let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT);
    ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
        let size = vec2(
            metrics::DIALOG_BUTTON_MIN_WIDTH,
            metrics::DIALOG_BUTTON_HEIGHT,
        );
        if ui
            .add_enabled(idle, egui::Button::new(tr("Close")).min_size(size))
            .clicked()
        {
            clicked = Some(CleanButton::Close);
        }
        if ui
            .add_enabled(idle, egui::Button::new(tr("Cleanup")).min_size(size))
            .clicked()
        {
            clicked = Some(CleanButton::Cleanup);
        }
        if ui
            .add_enabled(idle, egui::Button::new(tr("Preview")).min_size(size))
            .clicked()
        {
            clicked = Some(CleanButton::Preview);
        }
        if form.busy {
            ui.spinner();
        }
    });
    clicked
}

fn show_clean(ctx: &Context, session: &mut Session, out: &mut Outcome) -> bool {
    let State::Clean(form) = &mut session.state else {
        return true;
    };
    let (clicked, close) = dialogs::dialog(
        ctx,
        CLEAN_ID,
        tr("Clean working directory"),
        CLEAN_WIDTH,
        |ui| clean_form(ui, form),
    );
    let idle = !form.busy && form.confirm.is_none();
    if idle && (close || matches!(clicked, Some(CleanButton::Close))) {
        return false;
    }
    let mut start = None;
    match clicked {
        Some(CleanButton::Preview) => start = Some(false),
        Some(CleanButton::Cleanup) => start = Some(true),
        Some(CleanButton::Close) | None => {}
    }
    let mut run = None;
    if let Some(plan) = &form.confirm {
        let names = planned(plan);
        let (answer, close) =
            dialogs::dialog(ctx, CONFIRM_CLEAN_ID, tr("Cleanup"), ASK_WIDTH, |ui| {
                warning_text(
                    ui,
                    tr(
                        "Are you sure you want to cleanup the repository?\n\nThese are deleted for \
                     good.",
                    ),
                );
                path_list(ui, "deleted_paths", tr("To delete"), &names);
                buttons(
                    ui,
                    CONFIRM_CLEAN_ID,
                    [(tr("Yes"), true), (tr("No"), true)],
                    1,
                )
            });
        if answer == Some(0) {
            run = form.confirm.take();
            ctx.request_repaint();
        } else if answer.is_some() || close {
            form.confirm = None;
            ctx.request_repaint();
        }
    }
    let spawned = if let Some(plan) = run {
        form.busy = true;
        session.spawn(move |runner| Event::Cleaned(clean(runner, &plan).map_err(failed)))
    } else if let Some(then_clean) = start {
        form.busy = true;
        form.log.clear();
        let options = form.options();
        session.spawn(move |runner| {
            let plan = clean_preview(runner, &options);
            Event::CleanList(then_clean, plan.map(Box::new).map_err(failed))
        })
    } else {
        Ok(())
    };
    if let Err(e) = spawned {
        out.tell(tr("Clean working directory"), e);
        return false;
    }
    true
}
