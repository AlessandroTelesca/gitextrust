//! The stash actions: stash, apply, pop and drop, with the question before a drop, the progress box
//! and what is said afterwards. The main window (toolbar, menus, side panel, hotkeys) and the
//! Stash window each have a [`StashOps`] of their own.
//!
//! One action runs at a time, on a background thread.

use gitext_i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use egui::Context;
use gitext_git::{
    AppliedStash, GitError, GitRunner, ObjectId, Operation, SaveStash, Stash, apply_stash,
    drop_stash, list_stashes, operation_state, pop_stash, save_stash,
};
use gitext_ui::Icon;

use crate::config::{ConfigDir, StashPrefs};
use crate::config::{Prefs, remember};
use crate::dialogs;

/// What a menu, the toolbar, the side panel or a hotkey asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StashCommand {
    /// Open the Stash window.
    Window(StashStart),
    /// "Stash": everything, with the untracked files if the Stash window says so.
    Stash,
    /// "Stash staged".
    StashStaged,
    /// "Stash pop" of the newest.
    PopLatest,
    /// "Stash apply latest".
    ApplyLatest,
    Apply(Stash),
    Pop(Stash),
    Drop(Stash),
}

/// What the Stash window shows first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StashStart {
    /// "Manage stashes...": the newest stash, if there is one.
    Newest,
    /// "Create a stash...": the changes of the working directory.
    WorkTree,
    /// "Open stash".
    Stash(ObjectId),
}

/// A git command of this module.
#[derive(Clone, Debug)]
pub(crate) enum StashRequest {
    Save(SaveStash),
    /// `None`: the newest.
    Apply(Option<Stash>),
    /// `None`: the newest.
    Pop(Option<Stash>),
    Drop(Stash),
}

impl StashRequest {
    fn progress(&self) -> &'static str {
        match self {
            Self::Save(_) => tr("Stashing…"),
            Self::Apply(_) | Self::Pop(_) => tr("Applying the stash…"),
            Self::Drop(_) => tr("Dropping the stash…"),
        }
    }

    fn title(&self) -> &'static str {
        match self {
            Self::Save(_) => tr("Stash"),
            Self::Apply(_) => tr("Apply stash"),
            Self::Pop(_) => tr("Stash pop"),
            Self::Drop(_) => tr("Drop stash"),
        }
    }
}

/// How an action ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Finished {
    Saved,
    /// Applied or popped, with or without conflicts.
    Applied,
    /// The stash that was at this place of the list is gone.
    Dropped(usize),
    /// Nothing to do, or git refused: the repository may still have changed.
    Failed,
}

/// What the owner has to do after [`StashOps::poll`].
#[derive(Default)]
pub(crate) struct Outcome {
    /// An action ended: read the repository again.
    pub(crate) finished: Option<Finished>,
    /// A message box: title, text and icon.
    pub(crate) message: Option<(&'static str, String, Icon)>,
    /// Conflicts were left behind: the title of the question whether to solve them and what
    /// happened. The window the action ran in asks it.
    pub(crate) resolve: Option<(&'static str, String)>,
}

/// Said when the list is not the one the user saw.
const LIST_CHANGED: &str = "The stash list changed meanwhile, so nothing was done. The list has \
                            been read again: check it and try again.";

/// What is said when an apply or a pop ends in conflicts, from the main window and from the Stash
/// window.
fn stash_conflicts(conflicts: &[PathBuf]) -> (&'static str, String) {
    let files: Vec<String> = conflicts
        .iter()
        .map(|path| format!("\t{}", path.display()))
        .collect();
    (
        tr("Merge conflicts"),
        trf(
            "Applying the stash ended in conflicts in:\n{0}\n\nThe stash is kept: drop it when \
             you no longer need it.",
            &[&files.join("\n")],
        ),
    )
}

/// git's message.
pub(crate) fn error_text(error: GitError) -> String {
    match error {
        GitError::Failed { stderr, .. } if !stderr.is_empty() => stderr,
        GitError::Io(e) => e.to_string(),
        other => other.to_string(),
    }
}

/// The stash the user saw, or else the newest one there is.
fn pick(runner: &GitRunner, stash: Option<Stash>) -> Result<Option<Stash>, GitError> {
    match stash {
        Some(stash) => Ok(Some(stash)),
        None => Ok(list_stashes(runner)?.into_iter().next()),
    }
}

fn after_apply(applied: AppliedStash, popped: bool) -> Outcome {
    let resolve = applied
        .has_conflicts()
        .then(|| stash_conflicts(&applied.conflicts));
    // The conflicts say already that the entry stays.
    let failed_drop = popped && !applied.dropped && resolve.is_none();
    let message = failed_drop.then_some((tr("Stash pop"), applied.output, Icon::Warning));
    Outcome {
        finished: Some(Finished::Applied),
        message,
        resolve,
    }
}

/// Why `options` must not be stashed now: git would forget an unfinished operation, or take what
/// it has not committed yet, without a word. A stash of selected paths does neither.
fn stash_refusal(runner: &GitRunner, options: &SaveStash) -> Result<Option<String>, GitError> {
    if options.paths.is_some() {
        return Ok(None);
    }
    let Some(state) = operation_state(runner)? else {
        return Ok(None);
    };
    let name = state.operation.name();
    let (article, harm) = match state.operation {
        Operation::Merge => ("A", tr("end it without its commit")),
        // Without the commit, only the rest of a sequence is left, which git keeps.
        Operation::CherryPick | Operation::Revert if state.current.is_some() => {
            ("A", tr("end it without its commit"))
        }
        Operation::Rebase | Operation::Am => {
            let merging = runner
                .run(["rev-parse", "--quiet", "--verify", "MERGE_HEAD"])?
                .success();
            // At an `edit` stop or a `break` there is no commit to lose, and with the index
            // kept it stays.
            let pending = state.current.is_some() && !state.editing && !state.empty;
            if !merging && (!pending || options.keep_index) {
                return Ok(None);
            }
            let article = if state.operation == Operation::Am {
                tr("An")
            } else {
                "A"
            };
            (
                article,
                tr("take the changes of its unfinished commit out of it"),
            )
        }
        Operation::CherryPick | Operation::Revert => return Ok(None),
    };
    Ok(Some(trf(
        "{0} {1} is in progress: stashing now would {2}. Finish it first, with \
         Continue or Abort in the bar above the history.",
        &[&article, &name, &harm],
    )))
}

fn perform(runner: &GitRunner, request: StashRequest) -> Outcome {
    let title = request.title();
    // Only `check_current` refuses these as invalid input.
    let listed = !matches!(request, StashRequest::Save(_));
    let nothing = || {
        Ok(Outcome {
            finished: Some(Finished::Failed),
            message: Some((
                title,
                tr("There are no stashes.").to_owned(),
                Icon::Information,
            )),
            ..Outcome::default()
        })
    };
    let result: Result<Outcome, GitError> = match request {
        StashRequest::Save(options) => stash_refusal(runner, &options).and_then(|refusal| {
            if let Some(why) = refusal {
                return Ok(Outcome {
                    finished: Some(Finished::Failed),
                    message: Some((title, why, Icon::Warning)),
                    ..Outcome::default()
                });
            }
            let saved = save_stash(runner, &options)?;
            if saved.id.is_some() {
                return Ok(Outcome {
                    finished: Some(Finished::Saved),
                    ..Outcome::default()
                });
            }
            let text = match saved.output.trim() {
                "" => tr("There are no local changes to save."),
                text => text,
            };
            Ok(Outcome {
                finished: Some(Finished::Failed),
                message: Some((title, text.to_owned(), Icon::Information)),
                ..Outcome::default()
            })
        }),
        StashRequest::Apply(stash) => pick(runner, stash).and_then(|stash| match stash {
            Some(stash) => apply_stash(runner, &stash).map(|a| after_apply(a, false)),
            None => nothing(),
        }),
        StashRequest::Pop(stash) => pick(runner, stash).and_then(|stash| match stash {
            Some(stash) => pop_stash(runner, &stash).map(|a| after_apply(a, true)),
            None => nothing(),
        }),
        StashRequest::Drop(stash) => drop_stash(runner, &stash).map(|()| Outcome {
            finished: Some(Finished::Dropped(stash.index)),
            ..Outcome::default()
        }),
    };
    result.unwrap_or_else(|error| {
        let text = match error {
            GitError::Io(e) if listed && e.kind() == std::io::ErrorKind::InvalidInput => {
                tr(LIST_CHANGED).to_owned()
            }
            other => error_text(other),
        };
        Outcome {
            finished: Some(Finished::Failed),
            message: Some((title, text, Icon::Warning)),
            ..Outcome::default()
        }
    })
}

/// How a thread asks for a repaint of the window the action belongs to.
type Wake = Arc<dyn Fn() + Send + Sync>;

struct Session {
    id: u64,
    runner: GitRunner,
    work_tree: PathBuf,
    wake: Wake,
    /// The progress text of the command that is running.
    busy: Option<&'static str>,
    /// The question before a drop, and whether "Don't show again" is ticked.
    confirm: Option<(Stash, bool)>,
}

/// The stash action in progress.
pub(crate) struct StashOps {
    session: Option<Session>,
    config_dir: Option<ConfigDir>,
    /// As last read; the file may have been changed by the other window.
    prefs: StashPrefs,
    tx: Sender<(u64, Outcome)>,
    rx: Receiver<(u64, Outcome)>,
    opened: u64,
}

impl StashOps {
    pub(crate) fn new(config_dir: Option<ConfigDir>) -> Self {
        let (tx, rx) = mpsc::channel();
        let prefs = config_dir
            .as_ref()
            .map_or_else(StashPrefs::default, StashPrefs::load);
        Self {
            session: None,
            config_dir,
            prefs,
            tx,
            rx,
            opened: 0,
        }
    }

    /// The preferences, read again from the file.
    pub(crate) fn reload_prefs(&mut self) -> StashPrefs {
        if let Some(dir) = &self.config_dir {
            self.prefs = StashPrefs::load(dir);
        }
        self.prefs
    }

    /// The preferences as last read.
    pub(crate) fn prefs(&self) -> StashPrefs {
        self.prefs
    }

    /// Change the preferences and save the change.
    pub(crate) fn remember(&mut self, change: impl Fn(&mut StashPrefs)) {
        remember(&mut self.prefs, self.config_dir.as_ref(), change);
    }

    /// The preferences the settings dialog saved.
    pub(crate) fn set_prefs(&mut self, prefs: StashPrefs) {
        self.prefs = prefs;
    }

    /// Whether a question or a command is in the way of everything else.
    pub(crate) fn is_active(&self) -> bool {
        self.session.is_some()
    }

    /// Whether a git command is running.
    pub(crate) fn is_busy(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.busy.is_some())
    }

    /// Drop a session that belongs to another repository than the one shown.
    pub(crate) fn retain(&mut self, work_tree: Option<&Path>) {
        if self
            .session
            .as_ref()
            .is_some_and(|s| Some(s.work_tree.as_path()) != work_tree)
        {
            self.session = None;
        }
    }

    /// Run `request`, after the question if it is a drop. Ignored while another one is in
    /// progress.
    pub(crate) fn run(
        &mut self,
        runner: GitRunner,
        work_tree: PathBuf,
        wake: Wake,
        request: StashRequest,
    ) -> Outcome {
        if self.session.is_some() {
            return Outcome::default();
        }
        self.opened += 1;
        let mut session = Session {
            id: self.opened,
            runner,
            work_tree,
            wake,
            busy: None,
            confirm: None,
        };
        match request {
            StashRequest::Drop(stash) if !self.reload_prefs().drop_without_asking => {
                session.confirm = Some((stash, false));
                (session.wake)();
                self.session = Some(session);
                Outcome::default()
            }
            request => {
                self.session = Some(session);
                self.start(request)
            }
        }
    }

    fn start(&mut self, request: StashRequest) -> Outcome {
        let Some(session) = &mut self.session else {
            return Outcome::default();
        };
        session.busy = Some(request.progress());
        let title = request.title();
        let (id, runner, tx, wake) = (
            session.id,
            session.runner.clone(),
            self.tx.clone(),
            Arc::clone(&session.wake),
        );
        let spawned = std::thread::Builder::new()
            .name("git-stash".into())
            .spawn(move || {
                let _ = tx.send((id, perform(&runner, request)));
                wake();
            });
        match spawned {
            Ok(_) => {
                (session.wake)();
                Outcome::default()
            }
            Err(e) => {
                self.session = None;
                Outcome {
                    message: Some((
                        title,
                        trf("Cannot start a thread: {0}", &[&e]),
                        Icon::Warning,
                    )),
                    ..Outcome::default()
                }
            }
        }
    }

    /// Take over a finished command.
    pub(crate) fn poll(&mut self) -> Outcome {
        while let Ok((id, outcome)) = self.rx.try_recv() {
            if self.session.as_ref().is_some_and(|s| s.id == id) {
                self.session = None;
                return outcome;
            }
        }
        Outcome::default()
    }

    /// Draw the question or the progress box.
    pub(crate) fn show(&mut self, ctx: &Context) -> Outcome {
        let Some(session) = &mut self.session else {
            return Outcome::default();
        };
        if let Some((stash, dont_ask)) = &mut session.confirm {
            let text = format!(
                "{}

{}: {}",
                tr("Are you sure you want to drop the stash? This action cannot be undone."),
                stash.selector,
                stash.subject
            );
            let answer = dialogs::choose(
                ctx,
                tr("Drop Stash Confirmation"),
                &text,
                Icon::Warning,
                Some((tr("Don't show again"), dont_ask)),
                &[(tr("Yes"), true), (tr("No"), true)],
                // GE's default is Yes; what cannot be undone should not be one Enter away.
                1,
            );
            if let Some(answer) = answer {
                (session.wake)();
                let confirm = session.confirm.take();
                if let Some((stash, dont_ask)) = confirm.filter(|_| answer == Some(0)) {
                    if dont_ask {
                        self.remember(|p| p.drop_without_asking = true);
                    }
                    return self.start(StashRequest::Drop(stash));
                }
                self.session = None;
            }
        } else if let Some(text) = session.busy {
            dialogs::progress(ctx, text);
        }
        Outcome::default()
    }
}
