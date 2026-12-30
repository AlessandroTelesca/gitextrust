//! Merge, cherry-pick, revert and rebase, and the continue, skip, abort and "end and keep everything" of
//! the operation in progress (GE's `FormMergeBranch`, `FormCherryPick`, `FormRevertCommit`,
//! `InteractiveGitActionControl` and `MergeConflictHandler`). The layouts are in
//! [`crate::sequencer_dialogs`], how the rebase dialog joins in [`crate::ops`].
//!
//! What can cost the user work is asked about first, from a state read just before:
//!
//! * abort and skip always ask, with Cancel as the default;
//! * changes staged before a cherry-pick or revert are never thrown away by them unless the user
//!   picked that over "end the operation and keep everything" and confirmed a question that
//!   names the files ([`StagedWork`]);
//! * changes set aside by an autostash that nothing will apply are offered to the stash list;
//! * a rebase stopped in the middle of a step may still be running in another program: continue
//!   and skip say so first, unless it was a cancel in this app that stopped it.

use gitext_i18n::{tr, trf};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};

use egui::Context;
use gitext_git::{
    CherryPickOptions, ContinueOptions, GitError, MergeOptions, Operation, OperationResult,
    OperationState, Outcome as GitOutcome, ProgressEvent, RebaseOptions, RemoteContext,
    RevertOptions, StagedWork, StatusOptions, TodoList, abort_operation, cherry_pick,
    continue_operation, edit_todo, merge, operation_state, pending_autostash, quit_operation,
    rebase, revert, save_pending_autostash, skip_operation, status,
};
use gitext_ui::Icon;

use crate::ConfigDir;
use crate::config::{keep_choice, remember};
use crate::dialogs;
use crate::op_prefs::OperationPrefs;
use crate::ops::{OpCommand, Outcome, Target, operation_title};
use crate::process_dialog::End;
use crate::process_runner::{CommandResult, CommandRunner, Window};
use crate::rebase_dialog::{self, OldTip, OwnCut, Prepared, RebaseMode};
use crate::sequencer_dialogs::{DialogData, DialogResult, OpDialog};
use crate::todo_editor::{Purpose, TodoEditor};

const ELSEWHERE: &str = "If this rebase is still running in a terminal or an editor, finish it \
                         there. Continue here only if it was stopped.";

/// What a command of this controller runs.
#[derive(Clone, Debug)]
pub(crate) enum Job {
    Merge(MergeOptions),
    CherryPick(CherryPickOptions),
    Revert(RevertOptions),
    Rebase {
        options: RebaseOptions,
        todo: Option<TodoList>,
    },
    EditTodo(TodoList),
    Continue {
        operation: Operation,
        options: ContinueOptions,
        no_commit: bool,
    },
    Skip(Operation, StagedWork),
    Abort(Operation, StagedWork),
    Quit(Operation),
}

impl Job {
    fn title(&self) -> &'static str {
        match self {
            Job::Merge(_) => tr("Merge"),
            Job::CherryPick(_) => tr("Cherry pick"),
            Job::Revert(_) => tr("Revert"),
            Job::Rebase { .. } | Job::EditTodo(_) => tr("Rebase"),
            Job::Continue { operation, .. }
            | Job::Skip(operation, _)
            | Job::Abort(operation, _)
            | Job::Quit(operation) => operation_title(*operation),
        }
    }

    /// What the process window says is run.
    fn command_line(&self) -> String {
        let mut words = vec!["git".to_owned()];
        let mut add = |word: &str| words.push(word.to_owned());
        match self {
            Job::Rebase { options, .. } => return rebase_dialog::command_line(options),
            Job::EditTodo(_) => return "git rebase --edit-todo".to_owned(),
            Job::Merge(o) => {
                add("merge");
                add(if o.fast_forward { "--ff" } else { "--no-ff" });
                if o.squash {
                    add("--squash");
                }
                if o.no_commit {
                    add("--no-commit");
                }
                add(&o.branch);
            }
            Job::CherryPick(o) => {
                add("cherry-pick");
                if !o.commit {
                    add("--no-commit");
                }
                if o.add_reference {
                    add("-x");
                }
                if let Some(n) = o.mainline {
                    add(&format!("--mainline={n}"));
                }
                o.commits.iter().for_each(|c| add(c));
            }
            Job::Revert(o) => {
                add("revert");
                if !o.commit {
                    add("--no-commit");
                }
                if let Some(n) = o.mainline {
                    add(&format!("--mainline={n}"));
                }
                o.commits.iter().for_each(|c| add(c));
            }
            Job::Continue { operation, .. } => {
                add(operation.name());
                add("--continue");
            }
            Job::Skip(operation, _) => {
                add(operation.name());
                add("--skip");
            }
            Job::Abort(operation, _) => {
                add(operation.name());
                add("--abort");
            }
            Job::Quit(operation) => {
                add(operation.name());
                add("--quit");
            }
        }
        words.join(" ")
    }

    /// Whether what this job leaves staged is to be committed in the commit dialog.
    fn wants_commit(&self) -> bool {
        match self {
            Job::Merge(o) => o.squash || o.no_commit,
            Job::CherryPick(o) => !o.commit,
            Job::Revert(o) => !o.commit,
            Job::Continue { no_commit, .. } => *no_commit,
            Job::Rebase { .. }
            | Job::EditTodo(_)
            | Job::Skip(..)
            | Job::Abort(..)
            | Job::Quit(_) => false,
        }
    }

    fn run(
        &self,
        target: &Target,
        context: &RemoteContext,
        emit: &mut dyn FnMut(ProgressEvent),
    ) -> gitext_git::Result<OperationResult> {
        let runner = &target.runner;
        match self {
            Job::Merge(options) => merge(runner, options, context, emit),
            Job::CherryPick(options) => cherry_pick(runner, options, context, emit),
            Job::Revert(options) => revert(runner, options, context, emit),
            Job::Rebase { options, todo } => rebase(runner, options, todo.as_ref(), context, emit),
            Job::EditTodo(todo) => edit_todo(runner, todo, context, emit),
            Job::Continue {
                operation, options, ..
            } => continue_operation(runner, *operation, options, context, emit),
            Job::Skip(operation, staged) => {
                skip_operation(runner, *operation, *staged, context, emit)
            }
            Job::Abort(operation, staged) => {
                abort_operation(runner, *operation, *staged, context, emit)
            }
            Job::Quit(operation) => quit_operation(runner, *operation, context, emit),
        }
    }
}

/// What a command made.
pub(crate) struct Done {
    result: gitext_git::Result<OperationResult>,
    /// There is something for the commit dialog to commit.
    commit: bool,
    /// The branch a rebase was about, `None` for a detached HEAD, if it is where it was.
    unmoved: Option<Option<String>>,
    /// The command did not return: an autostash is waiting.
    pending: bool,
    error: Option<String>,
    /// What to say about a rebase: that it is done and where the branch was, or what a
    /// cancelled one would lose.
    note: Option<String>,
    /// The step a cancel cut off.
    cut: Option<OwnCut>,
}

impl CommandResult for Done {
    fn end(&self) -> End {
        match &self.result {
            Ok(r) if r.result.success() && r.outcome != GitOutcome::Failed => End::Succeeded,
            Err(GitError::Cancelled) => End::Aborted,
            _ => End::Failed,
        }
    }

    fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

fn run_job(
    target: &Target,
    job: &Job,
    context: &RemoteContext,
    emit: &mut dyn FnMut(ProgressEvent),
) -> Done {
    let runner = &target.runner;
    let old = match job {
        Job::Rebase { options, .. } => OldTip::before_start(runner, options),
        Job::Continue { operation, .. } | Job::Skip(operation, _)
            if *operation == Operation::Rebase =>
        {
            OldTip::in_progress(runner, &target.work_tree)
        }
        _ => None,
    };
    let result = job.run(target, context, emit);
    let unmoved = old.as_ref().and_then(|old| old.unmoved(runner));
    let mut cut = None;
    let note = match &result {
        // Also over where only the autostash conflicted afterwards.
        Ok(r) if r.state.is_none() && r.outcome != GitOutcome::Failed => {
            old.and_then(|old| old.report(runner))
        }
        Err(GitError::Cancelled) => rebase_dialog::cut(runner).and_then(|c| {
            cut = c.own;
            c.warning
        }),
        _ => None,
    };
    let mut commit = false;
    let mut pending = false;
    match &result {
        Ok(r) => {
            // git takes no message for a squash: hand it to the commit dialog the way git does.
            if let Job::Merge(o) = job
                && o.squash
                && matches!(r.outcome, GitOutcome::Finished | GitOutcome::Conflicts)
                && let Some(message) = o.message.as_ref().filter(|m| !m.trim().is_empty())
            {
                write_merge_message(target, message);
            }
            if job.wants_commit() && matches!(r.outcome, GitOutcome::Finished | GitOutcome::Stopped)
            {
                let merging = r
                    .state
                    .as_ref()
                    .is_some_and(|s| s.operation == Operation::Merge);
                commit = merging
                    || status(runner, &StatusOptions::default())
                        .is_ok_and(|s| s.staged_files().next().is_some());
            }
        }
        Err(_) => pending = pending_autostash(runner).ok().flatten().is_some(),
    }
    let error = match &result {
        Err(GitError::Cancelled) | Ok(_) => None,
        Err(e) => Some(error_text(e)),
    };
    Done {
        result,
        unmoved,
        commit,
        pending,
        error,
        note,
        cut,
    }
}

fn write_merge_message(target: &Target, message: &str) {
    let Ok(out) = target
        .runner
        .run_ok(["rev-parse", "--git-path", "MERGE_MSG"])
    else {
        return;
    };
    let path = target.work_tree.join(out.stdout_lossy().trim_end());
    let _ = std::fs::write(path, format!("{}\n", message.trim_end()));
}

pub(crate) fn error_text(error: &GitError) -> String {
    match error {
        GitError::Failed { stderr, .. } if !stderr.is_empty() => stderr.clone(),
        GitError::Io(e) if e.kind() == std::io::ErrorKind::InvalidInput => e.to_string(),
        other => other.to_string(),
    }
}

/// What the user asked of the operation in progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verb {
    Continue,
    Skip,
    Abort,
    Quit,
}

enum Event {
    Loaded(Result<DialogData, String>),
    Prepared(Box<Prepared>),
    State(Verb, Operation, Result<Box<Read>, String>),
    Saved(Result<String, String>),
}

/// What a continue, skip, abort or quit is asked about.
struct Read {
    state: Option<OperationState>,
    /// Files abort or skip would discard: the staged ones where changes were staged before, the
    /// changed tracked ones where the work tree may be partly changed.
    files: Vec<String>,
    /// The step an interrupted rebase stopped in.
    cut: Option<OwnCut>,
}

enum Question {
    Abort {
        state: Box<OperationState>,
        files: Vec<String>,
        /// The rebase may still be running in another program.
        elsewhere: bool,
    },
    Skip {
        state: Box<OperationState>,
        files: Vec<String>,
        /// The rebase may still be running in another program.
        elsewhere: bool,
    },
    /// Continue a rebase with an unfinished step which this app did not cut off.
    Elsewhere(Box<Job>),
    Quit(Box<OperationState>),
    /// Abort or skip would drop changes staged before the operation.
    Protect {
        verb: Verb,
        operation: Operation,
        staged: Vec<String>,
    },
    Discard {
        verb: Verb,
        operation: Operation,
        staged: Vec<String>,
    },
    Resolve {
        title: &'static str,
        text: String,
    },
    /// An autostash is waiting; with `commit` the commit dialog would apply it.
    Autostash {
        commit: bool,
    },
    /// GE's question before "Selected commit" of the grid's menu rebases.
    ConfirmRebase {
        then: Box<Confirmed>,
        dont_ask: bool,
    },
    /// The rebase rewrites commits that are on a remote.
    Pushed {
        job: Box<Job>,
        count: usize,
    },
    /// Closing the todo list loses what was done in it.
    DiscardTodo,
}

/// What follows the confirmation of a rebase.
enum Confirmed {
    /// Read the todo list.
    Prepare(RebaseOptions),
    Run(RebaseOptions),
}

struct Session {
    target: Target,
    /// What the progress box says while a dialog's data is read.
    loading: Option<&'static str>,
    /// A thread is reading the state or saving the autostash.
    reading: bool,
    dialog: Option<OpDialog>,
    question: Option<Question>,
    job: Option<Job>,
    /// A rebase from the grid's menu, without the dialog first.
    direct: bool,
    /// A todo list is being read: the repository holds what git needs for that.
    previewing: bool,
    /// Whether the dialog was drawn in the last frame.
    drawn: bool,
    events: (Sender<Event>, Receiver<Event>),
}

/// The merge, cherry-pick, revert, continue, skip or abort in progress.
pub(crate) struct SequencerOps {
    session: Option<Session>,
    config_dir: Option<ConfigDir>,
    prefs: OperationPrefs,
    /// "Keep dialog open", as of the last frame.
    keep_open: bool,
    runner: CommandRunner<Done>,
    /// The step the last cancel in this app cut off.
    own_cut: Option<OwnCut>,
}

impl SequencerOps {
    pub(crate) fn new(config_dir: Option<ConfigDir>, prefs: OperationPrefs) -> Self {
        Self {
            session: None,
            config_dir,
            prefs,
            keep_open: true,
            runner: CommandRunner::new(),
            own_cut: None,
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        self.session.is_some()
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.runner.is_running()
            || self
                .session
                .as_ref()
                .is_some_and(|s| s.loading.is_some() || s.reading)
    }

    /// A cancel, here or in another controller, cut off a step of a rebase.
    pub(crate) fn cut_off(&mut self, cut: OwnCut) {
        self.own_cut = Some(cut);
    }

    pub(crate) fn is_previewing(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.previewing)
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

    pub(crate) fn retain(&mut self, work_tree: Option<&Path>) {
        if self
            .session
            .as_ref()
            .is_some_and(|s| Some(s.target.work_tree.as_path()) != work_tree)
        {
            self.runner.cancel();
            self.session = None;
        }
    }

    pub(crate) fn run(&mut self, target: Target, command: OpCommand) -> Outcome {
        let mut out = Outcome::default();
        if self.session.is_some() {
            return out;
        }
        let mut session = Session {
            target,
            loading: None,
            reading: false,
            dialog: None,
            question: None,
            job: None,
            direct: false,
            previewing: false,
            drawn: false,
            events: mpsc::channel(),
        };
        let spawned = match command {
            OpCommand::Merge { branch } => {
                let prefs = self.prefs;
                load(&mut session, tr("Reading the branches…"), move |runner| {
                    DialogData::merge(runner, branch, prefs)
                })
            }
            OpCommand::CherryPick { commit } => {
                let prefs = self.prefs;
                load(&mut session, tr("Reading the commit…"), move |runner| {
                    DialogData::pick(runner, commit, false, prefs)
                })
            }
            OpCommand::Revert { commit } => {
                let prefs = self.prefs;
                load(&mut session, tr("Reading the commit…"), move |runner| {
                    DialogData::pick(runner, commit, true, prefs)
                })
            }
            OpCommand::Rebase(start) => {
                let prefs = self.prefs;
                load(&mut session, tr("Reading the branches…"), move |runner| {
                    rebase_dialog::load(runner, start, prefs)
                })
            }
            OpCommand::RebaseTodo => load(&mut session, tr("Reading the todo list…"), |runner| {
                rebase_dialog::remaining(runner)
            }),
            OpCommand::SaveAutostash => save_autostash(&mut session),
            OpCommand::OfferResolve { title, text } => {
                session.question = Some(Question::Resolve { title, text });
                Ok(())
            }
            OpCommand::Continue(operation) => read_state(&mut session, Verb::Continue, operation),
            OpCommand::Skip(operation) => read_state(&mut session, Verb::Skip, operation),
            OpCommand::Abort(operation) => read_state(&mut session, Verb::Abort, operation),
            OpCommand::EndAndKeep(operation) => read_state(&mut session, Verb::Quit, operation),
            // The other controllers' commands.
            OpCommand::ResetCurrent { .. }
            | OpCommand::ResetAnother { .. }
            | OpCommand::ResolveConflicts
            | OpCommand::Discard(_)
            | OpCommand::Tool(_) => return out,
        };
        match spawned {
            Ok(()) => self.session = Some(session),
            Err(e) => out.message = Some((tr("Git Extensions"), e, Icon::Warning)),
        }
        out
    }

    pub(crate) fn poll(&mut self) -> Outcome {
        let mut out = Outcome::default();
        while let Some(session) = &mut self.session
            && let Ok(event) = session.events.1.try_recv()
        {
            match event {
                Event::Loaded(data) => {
                    session.loading = None;
                    match data {
                        Ok(data) => {
                            session.dialog = Some(OpDialog::new(data));
                            self.rebase_right_away(&mut out);
                        }
                        Err(e) => out.message = Some((tr("Git Extensions"), e, Icon::Warning)),
                    }
                }
                Event::Prepared(prepared) => self.prepared(*prepared, &mut out),
                Event::State(verb, operation, read) => {
                    session.reading = false;
                    self.asked(verb, operation, read, &mut out);
                }
                Event::Saved(saved) => {
                    session.reading = false;
                    out.reload = true;
                    out.message = Some(match saved {
                        Ok(id) => (
                            tr("Autostash"),
                            trf("The changes are in the stash list now ({0}).", &[&id]),
                            Icon::Information,
                        ),
                        Err(e) => (tr("Autostash"), e, Icon::Warning),
                    });
                }
            }
        }
        if let Some(done) = self.runner.poll() {
            self.finished(done, &mut out);
        }
        self.drop_finished();
        out
    }

    /// The state is known: ask, or go on.
    fn asked(
        &mut self,
        verb: Verb,
        operation: Operation,
        read: Result<Box<Read>, String>,
        out: &mut Outcome,
    ) {
        let Some(session) = &mut self.session else {
            return;
        };
        let Read { state, files, cut } = match read {
            Ok(read) => *read,
            Err(e) => {
                out.message = Some((operation_title(operation), e, Icon::Warning));
                return;
            }
        };
        let Some(state) = state.filter(|s| s.operation == operation) else {
            out.reload = true;
            let text = trf(
                "There is no {0} in progress any more.",
                &[&operation.name()],
            );
            out.message = Some((operation_title(operation), text, Icon::Information));
            return;
        };
        // Aborting an am that applied nothing for staged changes keeps them.
        let keeps = operation == Operation::Am && verb == Verb::Abort;
        let protect = state.staged_before && !state.unstarted && !keeps;
        // git's files do not tell a cut step from one another program is running right now.
        let unfinished = state.interrupted || state.unsettled;
        let elsewhere = unfinished && (cut.is_none() || cut != self.own_cut);
        match verb {
            Verb::Continue if state.conflicts => {
                session.question = Some(Question::Resolve {
                    title: tr("Merge conflicts"),
                    text: tr(
                        "There are unresolved merge conflicts, solve them first.\n\nSolve them \
                           now?",
                    )
                    .to_owned(),
                });
            }
            // The message of a merge is the user's to check.
            Verb::Continue if operation == Operation::Merge => out.open_commit = true,
            Verb::Continue => {
                let job = Job::Continue {
                    operation,
                    options: ContinueOptions {
                        message: None,
                        allow_empty: state.empty,
                    },
                    no_commit: state.no_commit,
                };
                if elsewhere {
                    session.question = Some(Question::Elsewhere(Box::new(job)));
                } else {
                    self.start(job, out);
                }
            }
            Verb::Skip | Verb::Abort if protect => {
                session.question = Some(Question::Protect {
                    verb,
                    operation,
                    staged: files,
                });
            }
            Verb::Skip => {
                session.question = Some(Question::Skip {
                    state: Box::new(state),
                    files,
                    elsewhere,
                });
            }
            Verb::Abort => {
                session.question = Some(Question::Abort {
                    state: Box::new(state),
                    files,
                    elsewhere,
                });
            }
            Verb::Quit => session.question = Some(Question::Quit(Box::new(state))),
        }
    }

    /// "Selected commit" of the grid's menu starts without the dialog's button, as in GE.
    fn rebase_right_away(&mut self, out: &mut Outcome) {
        let Some(session) = &mut self.session else {
            return;
        };
        let Some(OpDialog::Rebase(dialog)) = &session.dialog else {
            return;
        };
        let mode = dialog.mode;
        if mode == RebaseMode::Dialog {
            return;
        }
        session.direct = true;
        // The dialog shows why options cannot be used.
        let Ok(options) = dialog.options() else {
            return;
        };
        if mode == RebaseMode::Interactive && !self.prefs.rebase_no_confirm {
            session.question = Some(Question::ConfirmRebase {
                then: Box::new(Confirmed::Prepare(options)),
                dont_ask: false,
            });
        } else {
            self.prepare(options, out);
        }
    }

    /// Read what decides whether a rebase can start.
    fn prepare(&mut self, options: RebaseOptions, out: &mut Outcome) {
        let Some(session) = &mut self.session else {
            return;
        };
        session.previewing = options.interactive;
        session.loading = Some(tr("Reading the commits…"));
        let tx = session.events.0.clone();
        let spawned = session.target.spawn(tx, move |runner| {
            Event::Prepared(Box::new(rebase_dialog::prepare(runner, options)))
        });
        if let Err(e) = spawned {
            session.loading = None;
            out.message = Some((tr("Rebase"), e, Icon::Warning));
        }
    }

    fn prepared(&mut self, prepared: Prepared, out: &mut Outcome) {
        let Some(session) = &mut self.session else {
            return;
        };
        session.loading = None;
        // What looked at the repository meanwhile may have taken the preview for a rebase.
        out.refresh |= std::mem::take(&mut session.previewing);
        match prepared {
            Prepared::Refused(why) => match &mut session.dialog {
                Some(OpDialog::Rebase(dialog)) => dialog.error = Some(why),
                _ => out.message = Some((tr("Rebase"), why, Icon::Warning)),
            },
            Prepared::Run { options, pushed } => {
                let job = Job::Rebase {
                    options: options.clone(),
                    todo: None,
                };
                if pushed > 0 {
                    session.question = Some(Question::Pushed {
                        job: Box::new(job),
                        count: pushed,
                    });
                } else if session.direct && !self.prefs.rebase_no_confirm {
                    session.question = Some(Question::ConfirmRebase {
                        then: Box::new(Confirmed::Run(options)),
                        dont_ask: false,
                    });
                } else {
                    self.start(job, out);
                }
            }
            Prepared::Edit { options, data } => {
                let back = match session.dialog.take() {
                    Some(OpDialog::Rebase(dialog)) if !session.direct => Some(dialog),
                    _ => None,
                };
                let purpose = Purpose::Start { options, back };
                let editor = TodoEditor::new(data, purpose);
                session.dialog = Some(OpDialog::Todo(Box::new(editor)));
                session.drawn = false;
            }
        }
    }

    /// The todo list is closed: back to the dialog it came from, if any.
    fn close_todo(&mut self) {
        let Some(session) = &mut self.session else {
            return;
        };
        if let Some(OpDialog::Todo(editor)) = &mut session.dialog {
            session.dialog = editor.take_back().map(OpDialog::Rebase);
        }
    }

    /// Run `job` in the process window.
    fn start(&mut self, job: Job, out: &mut Outcome) {
        let Some(session) = &mut self.session else {
            return;
        };
        let window = Window {
            title: job.command_line(),
            command: job.command_line(),
            aborted_text: tr("Aborted"),
        };
        let target = session.target.clone();
        let wake = std::sync::Arc::clone(&target.wake);
        session.job = Some(job.clone());
        let spawned =
            self.runner
                .start("git-operation", Some(window), wake, move |context, emit| {
                    run_job(&target, &job, &context, emit)
                });
        if let Err(e) = spawned {
            session.job = None;
            out.message = Some((tr("Git Extensions"), e, Icon::Warning));
        }
    }

    /// The command in the process window ended.
    fn finished(&mut self, done: Done, out: &mut Outcome) {
        if let Some(cut) = done.cut {
            self.own_cut = Some(cut);
        }
        let Some(session) = &mut self.session else {
            return;
        };
        let Some(job) = session.job.take() else {
            return;
        };
        out.reload = true;
        let title = job.title();
        let result = match done.result {
            Ok(result) => result,
            Err(GitError::Cancelled) => {
                // The window says "Aborted"; the notice shows what git left behind.
                if let Some(note) = done.note {
                    self.runner.note(&note);
                }
                session.dialog = None;
                if done.pending {
                    session.question = Some(Question::Autostash { commit: false });
                }
                return;
            }
            Err(e) => {
                self.runner.close_window();
                out.message = Some((title, error_text(&e), Icon::Warning));
                if done.pending {
                    session.question = Some(Question::Autostash { commit: false });
                }
                return;
            }
        };
        let in_progress = result.state.is_some();
        // Told by the commits: git's own words are in the user's language.
        let up_to_date = done.unmoved.filter(|_| {
            matches!(&job, Job::Rebase { options, .. } if !options.interactive)
                && result.outcome == GitOutcome::Finished
                && !result.head_changed
        });
        // A failed command leaves its dialog, to choose something else.
        if result.outcome != GitOutcome::Failed || in_progress {
            session.dialog = None;
        }
        if !self.keep_open && self.runner.window_succeeded() {
            self.runner.close_window();
        }
        if let Some(branch) = up_to_date {
            let text = match branch {
                Some(branch) => trf(
                    "Current branch {0} is up to date.\nNothing to rebase.",
                    &[&branch],
                ),
                None => tr("HEAD is up to date.\nNothing to rebase.").to_owned(),
            };
            out.message = Some((tr("Rebase"), text, Icon::Information));
        } else if let Some(note) = &done.note
            && result.outcome != GitOutcome::Conflicts
        {
            // In the window if it stays, else in a box of its own.
            if self.runner.has_window() {
                self.runner.note(note);
            } else {
                out.message = Some((tr("Rebase"), note.clone(), Icon::Information));
            }
        }
        match result.outcome {
            GitOutcome::Conflicts => {
                let text = if in_progress {
                    tr("There are unresolved merge conflicts.\n\nSolve them now?").to_owned()
                } else if result.squash {
                    let mut text = tr("The squash merge has conflicts. git keeps no merge in \
                                    progress for it: solve them, then commit.")
                    .to_owned();
                    if result.pending_autostash.is_some() {
                        text += tr(" The commit also applies your changes that were set aside \
                                 (autostash).");
                    }
                    text + tr("\n\nSolve the conflicts now?")
                } else {
                    let mut text = done.note.map_or_else(String::new, |note| note + "\n\n");
                    text += tr(
                        "Your uncommitted changes conflicted when they were applied again. \
                             They are also kept as an entry of the stash list.\n\nSolve the \
                             conflicts now?",
                    );
                    text
                };
                session.question = Some(Question::Resolve {
                    title: tr("Merge conflicts"),
                    text,
                });
            }
            GitOutcome::Finished if result.pending_autostash.is_some() => {
                session.question = Some(Question::Autostash {
                    commit: done.commit,
                });
            }
            GitOutcome::Finished | GitOutcome::Stopped => out.open_commit |= done.commit,
            GitOutcome::Empty => {
                let text = tr(
                    "The commit would be empty: its changes are there already.\n\n\
                            Above the history, \"Skip\" leaves it out and \"Continue\" records an \
                            empty commit.",
                )
                .to_owned();
                out.message = Some((title, text, Icon::Information));
            }
            GitOutcome::Failed => {}
        }
    }

    pub(crate) fn show(&mut self, ctx: &Context, keep_open: bool) -> Outcome {
        self.keep_open = keep_open;
        let mut out = Outcome::default();
        let Some(session) = &mut self.session else {
            return out;
        };
        if let Some(text) = session.loading {
            dialogs::progress(ctx, text);
            return out;
        }
        // What lies under another window takes no keys.
        let covered = self.runner.has_window() || session.question.is_some();
        // One new window per frame, the lowest first (see `CommandRunner::show_window`).
        let mut result = DialogResult::Open;
        let mut hold = false;
        if let Some(dialog) = &mut session.dialog {
            result = dialog.show(ctx, covered);
            hold = !session.drawn;
        }
        session.drawn = session.dialog.is_some();
        let keep = self
            .runner
            .show_window(ctx, keep_open, session.question.is_some(), &mut hold);
        out.keep_dialog_open = keep;
        let mut answer = None;
        if hold {
            ctx.request_repaint();
        } else if let Some(question) = &mut session.question {
            answer = ask(ctx, question);
        } else {
            self.runner.show_prompt(ctx);
        }
        if let Some(keep) = keep {
            self.keep_open = keep;
            if !keep && self.runner.window_succeeded() {
                self.runner.close_window();
            }
        }
        if !covered {
            match result {
                DialogResult::Open => {}
                DialogResult::Close => {
                    match &session.dialog {
                        Some(OpDialog::Todo(editor)) if editor.is_changed() => {
                            session.question = Some(Question::DiscardTodo);
                        }
                        Some(OpDialog::Todo(_)) => self.close_todo(),
                        _ => session.dialog = None,
                    }
                    ctx.request_repaint();
                }
                DialogResult::Submit(job) => {
                    self.remember(&job);
                    self.start(job, &mut out);
                    ctx.request_repaint();
                }
                DialogResult::Prepare(options) => {
                    // From the button on it is the dialog's rebase, not the menu's.
                    session.direct = false;
                    self.remember_autostash(options.autostash);
                    self.prepare(options, &mut out);
                    ctx.request_repaint();
                }
                DialogResult::Start {
                    options,
                    todo,
                    pushed,
                } => {
                    let job = Job::Rebase {
                        options,
                        todo: Some(todo),
                    };
                    if pushed > 0 {
                        session.question = Some(Question::Pushed {
                            job: Box::new(job),
                            count: pushed,
                        });
                    } else {
                        self.start(job, &mut out);
                    }
                    ctx.request_repaint();
                }
                DialogResult::SaveTodo(todo) => {
                    self.start(Job::EditTodo(todo), &mut out);
                    ctx.request_repaint();
                }
            }
        }
        if let Some(answer) = answer {
            self.answered(answer, &mut out);
            ctx.request_repaint();
        }
        self.drop_finished();
        out
    }

    /// Keep for the next time what the user changed in a submitted dialog. Only the fields of
    /// that dialog's job: the others may be another instance's by now.
    fn remember(&mut self, job: &Job) {
        // What the dialog showed.
        let shown = self.prefs;
        let dir = self.config_dir.as_ref();
        match job {
            Job::Merge(o) => remember(&mut self.prefs, dir, |p| {
                keep_choice(&mut p.merge_no_commit, o.no_commit, &shown.merge_no_commit);
                keep_choice(&mut p.merge_no_ff, !o.fast_forward, &shown.merge_no_ff);
            }),
            Job::CherryPick(o) => remember(&mut self.prefs, dir, |p| {
                keep_choice(&mut p.pick_commit, o.commit, &shown.pick_commit);
                keep_choice(
                    &mut p.pick_reference,
                    o.add_reference,
                    &shown.pick_reference,
                );
            }),
            Job::Revert(o) => remember(&mut self.prefs, dir, |p| {
                keep_choice(&mut p.revert_commit, o.commit, &shown.revert_commit);
            }),
            Job::Rebase { .. }
            | Job::EditTodo(_)
            | Job::Continue { .. }
            | Job::Skip(..)
            | Job::Abort(..)
            | Job::Quit(_) => {}
        }
    }

    /// GE's `RebaseAutostash`.
    fn remember_autostash(&mut self, autostash: bool) {
        let shown = self.prefs.rebase_autostash;
        let dir = self.config_dir.as_ref();
        remember(&mut self.prefs, dir, |p| {
            keep_choice(&mut p.rebase_autostash, autostash, &shown);
        });
    }

    pub(crate) fn prefs(&self) -> OperationPrefs {
        self.prefs
    }

    /// The choices the settings dialog saved.
    pub(crate) fn set_prefs(&mut self, prefs: OperationPrefs) {
        self.prefs = prefs;
    }

    fn answered(&mut self, answer: Option<usize>, out: &mut Outcome) {
        let Some(session) = &mut self.session else {
            return;
        };
        let first = answer == Some(0);
        match session.question.take() {
            None => {}
            Some(Question::ConfirmRebase { then, dont_ask }) => {
                if !first {
                    session.dialog = None;
                    return;
                }
                if dont_ask {
                    let dir = self.config_dir.as_ref();
                    remember(&mut self.prefs, dir, |p| p.rebase_no_confirm = true);
                }
                match *then {
                    Confirmed::Prepare(options) => self.prepare(options, out),
                    Confirmed::Run(options) => {
                        let job = Job::Rebase {
                            options,
                            todo: None,
                        };
                        self.start(job, out);
                    }
                }
            }
            Some(Question::Pushed { job, .. }) => {
                if first {
                    self.start(*job, out);
                } else if session.direct && !matches!(session.dialog, Some(OpDialog::Todo(_))) {
                    session.dialog = None;
                }
            }
            Some(Question::DiscardTodo) if first => self.close_todo(),
            Some(Question::Elsewhere(job)) if first => self.start(*job, out),
            Some(Question::Abort { state, .. }) if first => {
                let job = Job::Abort(state.operation, StagedWork::Protect);
                self.start(job, out);
            }
            Some(Question::Skip { state, .. }) if first => {
                let job = Job::Skip(state.operation, StagedWork::Protect);
                self.start(job, out);
            }
            Some(Question::Quit(state)) if first => self.start(Job::Quit(state.operation), out),
            Some(Question::Protect {
                verb,
                operation,
                staged,
            }) => match answer {
                Some(0) => self.start(Job::Quit(operation), out),
                Some(1) => {
                    session.question = Some(Question::Discard {
                        verb,
                        operation,
                        staged,
                    });
                }
                _ => {}
            },
            Some(Question::Discard {
                verb, operation, ..
            }) if first => {
                let job = if verb == Verb::Skip {
                    Job::Skip(operation, StagedWork::Discard)
                } else {
                    Job::Abort(operation, StagedWork::Discard)
                };
                self.start(job, out);
            }
            Some(Question::Resolve { .. }) if first => {
                self.runner.close_window();
                session.dialog = None;
                out.resolve = true;
            }
            Some(Question::Autostash { commit }) => {
                // With a commit to make, "Commit" comes first.
                let save = if commit { Some(1) } else { Some(0) };
                if commit && first {
                    self.runner.close_window();
                    out.open_commit = true;
                } else if answer == save
                    && let Err(e) = save_autostash(session)
                {
                    out.message = Some((tr("Autostash"), e, Icon::Warning));
                }
            }
            _ => {}
        }
    }

    fn drop_finished(&mut self) {
        if !self.runner.is_running()
            && !self.runner.has_window()
            && self.session.as_ref().is_some_and(|s| {
                s.loading.is_none() && !s.reading && s.dialog.is_none() && s.question.is_none()
            })
        {
            self.session = None;
        }
    }
}

fn save_autostash(session: &mut Session) -> Result<(), String> {
    let tx = session.events.0.clone();
    session.target.spawn(tx, |runner| {
        Event::Saved(
            save_pending_autostash(runner)
                .map(|id| id.short(10))
                .map_err(|e| error_text(&e)),
        )
    })?;
    session.reading = true;
    Ok(())
}

/// Read what a dialog shows, off the UI thread.
fn load(
    session: &mut Session,
    text: &'static str,
    read: impl FnOnce(&gitext_git::GitRunner) -> Result<DialogData, String> + Send + 'static,
) -> Result<(), String> {
    session.loading = Some(text);
    let tx = session.events.0.clone();
    session
        .target
        .spawn(tx, move |runner| Event::Loaded(read(runner)))
}

/// Read what a continue, skip, abort or quit asks about.
fn read_state(session: &mut Session, verb: Verb, operation: Operation) -> Result<(), String> {
    session.reading = true;
    let tx = session.events.0.clone();
    session.target.spawn(tx, move |runner| {
        let read = read_now(runner).map(Box::new).map_err(|e| error_text(&e));
        Event::State(verb, operation, read)
    })
}

fn read_now(runner: &gitext_git::GitRunner) -> gitext_git::Result<Read> {
    let state = operation_state(runner)?;
    let mut files = Vec::new();
    let mut cut = None;
    if let Some(s) = &state {
        if s.staged_before {
            files = status(runner, &StatusOptions::default())?
                .staged_files()
                .map(|e| e.path.display().to_string())
                .collect();
        } else if s.partly_changed && !s.unstarted {
            files = status(runner, &StatusOptions::default())?
                .entries
                .iter()
                .filter(|e| !e.untracked && !e.ignored)
                .map(|e| e.path.display().to_string())
                .collect();
        }
        if s.interrupted || s.unsettled {
            cut = OwnCut::read(runner);
        }
    }
    Ok(Read { state, files, cut })
}

/// Said where git was stopped half way through a checkout and skip or abort clean up.
fn partly_changed_text(files: &[String]) -> String {
    format!(
        "git was stopped while it checked out files, so the work tree may be partly changed. All \
         changes to tracked files are discarded, your own edits among them:{}",
        file_list(files)
    )
}

fn file_list(files: &[String]) -> String {
    const SHOWN: usize = 20;
    let mut text: String = files
        .iter()
        .take(SHOWN)
        .map(|f| format!("\n  {f}"))
        .collect();
    if files.len() > SHOWN {
        text += &format!(
            "
  … {}",
            trf("and {0} more", &[&(files.len() - SHOWN)])
        );
    }
    text
}

/// What aborting `state` throws away.
fn abort_text(state: &OperationState, files: &[String]) -> String {
    let name = state.operation.name();
    if state.unstarted {
        let mut text = tr(
            "The rebase never started. Aborting only forgets it: your files stay as \
                        they are.",
        )
        .to_owned();
        if state.partly_changed {
            text += tr(
                "\n\nWarning: the work tree may be partly changed, because git was stopped \
                     while it checked out the new base. Look at the changes before you go on.",
            );
        }
        return text;
    }
    if state.operation == Operation::Am && state.staged_before {
        return tr(
            "Abort the patch?\n\nNo patch was applied, because changes were staged. Your \
                changes stay as they are.",
        )
        .to_owned();
    }
    let mut text = match state.operation {
        Operation::Am => tr(
            "Abort the patches?\n\nHEAD goes back to where it was before the first \
                          one. Conflict resolutions and changes made since it stopped are \
                          discarded, and files added with \"git add\" meanwhile are deleted.",
        )
        .to_owned(),
        Operation::Merge => tr(
            "Abort the merge?\n\nConflict resolutions and other changes made \
                             since it started are discarded.",
        )
        .to_owned(),
        Operation::Rebase => tr(
            "Abort the rebase?\n\nThe branch goes back to where it was. All \
                              uncommitted changes of tracked files, conflict resolutions \
                              included, are discarded.",
        )
        .to_owned(),
        _ => trf(
            "Abort the {0}?\n\nHEAD goes back to where it was before the {0} started. \
             Conflict resolutions and changes made since it stopped are discarded.",
            &[&name],
        ),
    };
    if state.partly_changed {
        text += &format!("\n\n{}", partly_changed_text(files));
    }
    if state.autostash {
        text += tr("\n\nThe changes set aside by the autostash are applied again.");
    }
    text
}

/// Draw `question`; `Some` once a button was clicked or it was closed.
fn ask(ctx: &Context, question: &mut Question) -> Option<Option<usize>> {
    let choose = |title: &str, text: &str, icon, buttons: &[(&str, bool)], default| {
        dialogs::choose(ctx, title, text, icon, None, buttons, default)
    };
    match question {
        Question::ConfirmRebase { then, dont_ask } => {
            let heading = if matches!(**then, Confirmed::Prepare(_)) {
                tr("Rebase branch interactively.")
            } else {
                tr("Rebase branch.")
            };
            let text = format!(
                "{heading}\n\n{}",
                tr("Are you sure you want to rebase? This action will rewrite commit history.")
            );
            let buttons = [(tr("Yes"), true), (tr("No"), true)];
            let check = Some((tr("Don't ask again"), dont_ask));
            let title = tr("Rebase Confirmation");
            dialogs::choose(ctx, title, &text, Icon::Warning, check, &buttons, 0)
        }
        Question::Pushed { count, .. } => {
            let buttons = [(tr("Rebase anyway"), true), (tr("Cancel"), true)];
            let text = rebase_dialog::pushed_text(*count);
            choose(tr("Rewrite history"), &text, Icon::Warning, &buttons, 1)
        }
        Question::DiscardTodo => {
            let text = tr("Discard what you changed in the todo list?");
            let buttons = [(tr("Discard"), true), (tr("Keep editing"), true)];
            choose(tr("Todo list"), text, Icon::Warning, &buttons, 1)
        }
        Question::Elsewhere(_) => {
            let buttons = [(tr("Continue here"), true), (tr("Cancel"), true)];
            choose(
                tr("Continue rebase"),
                tr(ELSEWHERE),
                Icon::Warning,
                &buttons,
                1,
            )
        }
        Question::Abort {
            state,
            files,
            elsewhere,
        } => {
            let name = match state.operation {
                Operation::Am => "patch",
                operation => operation.name(),
            };
            let title = trf("Abort {0}", &[&name]);
            let button = trf("Abort the {0}", &[&name]);
            let buttons = [(button.as_str(), true), (tr("Cancel"), true)];
            let mut text = abort_text(state, files);
            if *elsewhere {
                text = format!("{}\n\n{text}", tr(ELSEWHERE));
            }
            choose(&title, &text, Icon::Warning, &buttons, 1)
        }
        Question::Skip { state, .. } if state.operation == Operation::Am => {
            let subject = state.subject.as_deref().unwrap_or(tr("the current patch"));
            let lost = tr(
                "Conflict resolutions and uncommitted changes of this patch are \
                        discarded, and files added with \"git add\" meanwhile are deleted.",
            );
            let text = trf(
                "Skip \"{0}\"?\n\nThe patch is left out. {1}",
                &[&subject, &lost],
            );
            let buttons = [(tr("Skip the patch"), true), (tr("Cancel"), true)];
            choose(tr("Skip patch"), &text, Icon::Warning, &buttons, 1)
        }
        Question::Skip {
            state,
            files,
            elsewhere,
        } => {
            let what = match (&state.current, &state.subject) {
                (Some(id), Some(subject)) => format!("{} \"{subject}\"", id.short(10)),
                _ => tr("the current step").to_owned(),
            };
            let lost = if state.partly_changed {
                partly_changed_text(files)
            } else {
                tr("Conflict resolutions and uncommitted changes of this step are discarded.")
                    .to_owned()
            };
            let mut text = trf("Skip {0}?\n\nThe commit is left out. {1}", &[&what, &lost]);
            if *elsewhere {
                text = format!("{}\n\n{text}", tr(ELSEWHERE));
            }
            let buttons = [(tr("Skip commit"), true), (tr("Cancel"), true)];
            choose(tr("Skip commit"), &text, Icon::Warning, &buttons, 1)
        }
        Question::Quit(state) => {
            let name = state.operation.name();
            let mut text = trf(
                "End the {0} and keep everything as it is now? Files and staged changes \
                 stay, conflicts included.",
                &[&name],
            );
            if state.operation == Operation::Merge {
                text += tr(" A commit made afterwards is not a merge commit.");
            }
            if state.remaining > 0 {
                text += &trf(
                    "\n\n{0} commit(s) still to come are not applied.",
                    &[&state.remaining],
                );
            }
            let buttons = [(tr("End and keep"), true), (tr("Cancel"), true)];
            choose(tr("End and keep"), &text, Icon::Warning, &buttons, 1)
        }
        Question::Protect {
            verb,
            operation,
            staged,
        } => {
            let name = operation.name();
            let verb = if *verb == Verb::Skip {
                tr("Skip")
            } else {
                tr("Abort")
            };
            let text = trf(
                "You had staged changes before this {0} started. git's {1} would throw them \
                 away:{2}\n\nEnding the {0} instead keeps everything as it is now.",
                &[&name, &verb.to_lowercase(), &file_list(staged)],
            );
            let discard = trf("{0} and discard…", &[&verb]);
            let buttons = [
                (tr("End and keep everything"), true),
                (discard.as_str(), true),
                (tr("Cancel"), true),
            ];
            choose(tr("Staged changes"), &text, Icon::Warning, &buttons, 2)
        }
        Question::Discard { staged, .. } => {
            let text = trf(
                "These staged changes, among them what you had staged before the operation \
                 started, are lost for good:{0}\n\nDiscard them?",
                &[&file_list(staged)],
            );
            let buttons = [(tr("Discard"), true), (tr("Cancel"), true)];
            choose(
                tr("Discard staged changes"),
                &text,
                Icon::Warning,
                &buttons,
                1,
            )
        }
        Question::Resolve { title, text } => {
            let buttons = [(tr("Yes"), true), (tr("No"), true)];
            choose(title, text, Icon::Warning, &buttons, 0)
        }
        Question::Autostash { commit } => {
            let buttons: &[(&str, bool)] = if *commit {
                &[
                    (tr("Commit"), true),
                    (tr("Save to stash list"), true),
                    (tr("Later"), true),
                ]
            } else {
                &[(tr("Save to stash list"), true), (tr("Later"), true)]
            };
            let mut text = tr(
                "Your uncommitted changes were set aside (autostash). They are \
                            neither in the work tree nor in the stash list.",
            )
            .to_owned();
            if *commit {
                text += tr(" Committing applies them again.");
            } else {
                text += tr(" Save them to the stash list?");
            }
            choose(tr("Autostash"), &text, Icon::Warning, buttons, 0)
        }
    }
}
