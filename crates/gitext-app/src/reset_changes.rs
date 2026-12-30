//! "Reset changes" of the artificial rows (GE's `FormResetChanges` and `ResetAllChanges`): ask,
//! then do what the commit dialog's "Reset file changes" does to every file of the row.
//!
//! The working directory row goes back to the index; the commit index row takes everything back to
//! HEAD. Conflicted files of the working directory, submodules and nested repositories are left
//! alone and named afterwards.

use gitext_i18n::tr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use egui::{Context, ViewportId};
use gitext_git::{GitRunner, StatusEntry, StatusOptions, WorkTreeStatus, status};
use gitext_ui::Icon;

use crate::artificial::Artificial;
use crate::commit_window::{CommitWindow, Side, Written, reset_files};
use crate::dialogs;
use crate::repo::RepoView;

enum State {
    Ask {
        side: Side,
        has_new: bool,
        delete_new: bool,
    },
    Running(Receiver<Written>),
}

struct Session {
    runner: GitRunner,
    work_tree: PathBuf,
    state: State,
}

/// What the app has to do after a frame.
#[derive(Default)]
pub(crate) struct Outcome {
    /// Files changed: read the status again.
    pub(crate) changed: bool,
    /// Something to tell the user.
    pub(crate) message: Option<(&'static str, String)>,
}

/// The reset in progress, if any.
#[derive(Default)]
pub(crate) struct ResetChanges {
    session: Option<Session>,
}

/// The entries a row's reset acts on: its own for the working directory, everything for the index.
fn entries(status: &WorkTreeStatus, side: Side) -> Vec<StatusEntry> {
    status
        .entries
        .iter()
        .filter(|e| side == Side::Staged || e.unstaged.is_some())
        .cloned()
        .collect()
}

impl ResetChanges {
    pub(crate) fn is_active(&self) -> bool {
        self.session.is_some()
    }

    /// Ask about resetting the changes of the row `which`.
    pub(crate) fn ask(&mut self, repo: &RepoView, which: Artificial) {
        let Some(status) = repo.status() else { return };
        let side = which.side();
        let entries = entries(status, side);
        if self.session.is_some() || entries.is_empty() {
            return;
        }
        let has_new = CommitWindow::has_new(side, &entries);
        // With only new files there is nothing else to reset (`FormResetChanges`).
        let only_new = has_new
            && entries
                .iter()
                .all(|e| CommitWindow::has_new(side, std::slice::from_ref(e)));
        self.session = Some(Session {
            runner: repo.info.runner(),
            work_tree: repo.root(),
            state: State::Ask {
                side,
                has_new,
                delete_new: only_new,
            },
        });
    }

    /// Forget a question about another repository.
    pub(crate) fn retain(&mut self, work_tree: Option<&Path>) {
        if self.session.as_ref().is_some_and(|s| {
            matches!(s.state, State::Ask { .. }) && Some(s.work_tree.as_path()) != work_tree
        }) {
            self.session = None;
        }
    }

    /// Draw the question, or take over the result.
    pub(crate) fn show(&mut self, ctx: &Context) -> Outcome {
        let mut out = Outcome::default();
        let Some(session) = &mut self.session else {
            return out;
        };
        match &mut session.state {
            State::Ask {
                side,
                has_new,
                delete_new,
            } => {
                let text = tr(
                    "Are you sure you want to reset your changes?\n\nThis will delete any \
                            uncommitted work.",
                );
                let check = has_new.then_some((
                    tr("Also delete new files and/or directories"),
                    &mut *delete_new,
                ));
                let buttons = [(tr("Reset"), true), (tr("Cancel"), true)];
                // `FormResetChanges`: `AcceptButton = btnCancel`.
                let answer = dialogs::choose(
                    ctx,
                    tr("Reset changes"),
                    text,
                    Icon::Warning,
                    check,
                    &buttons,
                    1,
                );
                let Some(answer) = answer else { return out };
                ctx.request_repaint();
                if answer != Some(0) {
                    self.session = None;
                    return out;
                }
                let (side, delete_new) = (*side, *delete_new);
                let (tx, rx) = mpsc::channel();
                let runner = session.runner.clone();
                let ctx = ctx.clone();
                let spawned =
                    std::thread::Builder::new()
                        .name("git-reset".into())
                        .spawn(move || {
                            // What is there now, not what was there when the question came up.
                            let written = match status(&runner, &StatusOptions::default()) {
                                Ok(s) => reset_files(&runner, side, &entries(&s, side), delete_new),
                                Err(e) => Written::Problem(tr("Reset changes"), e.to_string()),
                            };
                            let _ = tx.send(written);
                            ctx.request_repaint_of(ViewportId::ROOT);
                        });
                match spawned {
                    Ok(_) => session.state = State::Running(rx),
                    Err(e) => {
                        out.message = Some((tr("Reset changes"), e.to_string()));
                        self.session = None;
                    }
                }
            }
            State::Running(rx) => match rx.try_recv() {
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.session = None,
                Ok(written) => {
                    out.changed = true;
                    if let Written::Problem(title, text) = written {
                        out.message = Some((title, text));
                    }
                    self.session = None;
                }
            },
        }
        out
    }
}
