//! "Reset current branch" and "Reset another branch" (GE's `FormResetCurrentBranch` and
//! `FormResetAnotherBranch`).
//!
//! What can cost the user work:
//!
//! * a hard reset is confirmed with what `reset_preview` says is lost (uncommitted files,
//!   overwritten untracked files, commits without a ref);
//! * **unlike GE, which only asks before a hard reset**, the other modes are confirmed too when
//!   they would lose something ([`Cost`]): staged content that is nowhere else (mixed and keep:
//!   the file was changed or deleted again after staging; merge: every staged change, and what
//!   was done by hand to a conflicted file), ignored files the commit has files for (keep and
//!   merge overwrite them without a word), and whatever is in progress, which a reset ends
//!   without aborting it. `--soft` touches neither index nor work tree. Where git refuses the
//!   mode anyway (soft and keep during a merge or with conflicts) nothing is asked;
//! * in all these questions Cancel is the default, and what they say is read again before the
//!   reset: a difference is asked about again;
//! * a reset of the current branch is refused if another one was checked out, or a commit was
//!   made, since the dialog opened;
//! * another branch is only moved backwards or sideways after a question (or GE's "Force"
//!   box), and never while it is checked out somewhere;
//! * every move says where the branch was, to go back.

use gitext_i18n::{tr, trf};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

use egui::{Context, Frame, Margin, ScrollArea, Ui, vec2};
use gitext_git::{
    BranchInfo, CommandCache, GitRunner, ObjectId, Operation, ResetMode, ResetPreview, Revision,
    branch_checked_out_in, head_branch, is_merged, list_branches, list_conflicts, move_branch,
    operation_state, read_revision, reset, reset_preview,
};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, widgets};

use crate::ConfigDir;
use crate::branch_dialogs::{combo_box_with_arrow, error_line, focus_selected, group, labeled};
use crate::branch_ops::BranchCommand;
use crate::config::remember;
use crate::conflicts_dialog::is_untouched;
use crate::dialogs;
use crate::op_prefs::OperationPrefs;
use crate::ops::{Outcome, Target};
use crate::sequencer_dialogs::summary;
use crate::sequencer_ops::error_text;

/// `FormResetCurrentBranch.axaml` and `FormResetAnotherBranch.axaml`.
const CURRENT_WIDTH: f32 = 600.0;
const ANOTHER_WIDTH: f32 = 560.0;

/// GE's five modes and its explanations.
const MODES: [(ResetMode, &str); 5] = [
    (
        ResetMode::Soft,
        "Soft: leave working directory and index untouched",
    ),
    (
        ResetMode::Mixed,
        "Mixed: leave working directory untouched, reset index",
    ),
    (
        ResetMode::Keep,
        "Keep: update working directory to the commit \n(abort if there are local changes), \
         reset index",
    ),
    (
        ResetMode::Merge,
        "Merge: update working directory to the commit and keep local changes \n(abort if \
         there are conflicts), reset index",
    ),
    (
        ResetMode::Hard,
        "Hard: reset working directory and index\n(discard ALL local changes, even uncommitted \
         changes)",
    ),
];

/// HEAD as the dialog saw it: the branch, if on one, and its commit.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Head {
    branch: Option<String>,
    commit: Option<ObjectId>,
}

impl Head {
    fn read(runner: &GitRunner) -> Result<Self, String> {
        let line = |args: &[&str]| {
            let out = runner.run(args).map_err(|e| error_text(&e))?;
            let text = out.stdout_lossy().trim().to_owned();
            Ok::<_, String>((out.success() && !text.is_empty()).then_some(text))
        };
        Ok(Self {
            branch: head_branch(runner).map_err(|e| error_text(&e))?,
            commit: line(&["rev-parse", "--quiet", "--verify", "HEAD"])?
                .and_then(|id| id.parse().ok()),
        })
    }
}

struct Current {
    head: Head,
    commit: Revision,
    mode: ResetMode,
    operation: Option<Operation>,
}

struct Another {
    commit: Revision,
    /// All local branches.
    locals: Vec<String>,
    /// Those the list offers: not current and not at the commit already.
    offered: Vec<String>,
    name: String,
    checkout: bool,
    force: bool,
    error: Option<String>,
    focus: bool,
}

enum ResetDialog {
    Current(Box<Current>),
    Another(Box<Another>),
}

/// A branch was moved.
struct Moved {
    /// `None` for the current branch of a detached HEAD.
    branch: Option<String>,
    old: Option<ObjectId>,
    new: ObjectId,
    current: bool,
}

enum Confirm {
    /// Of the current branch; `changed` when it was asked about before.
    Cost {
        cost: Box<Cost>,
        changed: bool,
    },
    NotForward(String),
}

/// What resetting the current branch would cost, for the question before it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Cost {
    mode: ResetMode,
    /// In progress, and how many commits of it are still to come.
    operation: Option<(Operation, usize)>,
    /// Hard only.
    hard: Option<ResetPreview>,
    /// Files whose staged content would be nowhere else.
    staged: Vec<PathBuf>,
    /// Merge mode: conflicted files with changes made by hand.
    resolved: Vec<PathBuf>,
    /// Keep and merge: ignored files where the commit has files.
    ignored: Vec<PathBuf>,
}

impl Cost {
    fn nothing(mode: ResetMode) -> Self {
        Self {
            mode,
            operation: None,
            hard: None,
            staged: Vec::new(),
            resolved: Vec::new(),
            ignored: Vec::new(),
        }
    }

    fn read(runner: &GitRunner, target: ObjectId, mode: ResetMode) -> Result<Self, String> {
        let text = |e| error_text(&e);
        let mut cost = Self::nothing(mode);
        let state = operation_state(runner).map_err(text)?;
        cost.operation = state.map(|s| (s.operation, s.remaining));
        let conflicts = list_conflicts(runner).map_err(text)?;
        // git refuses these itself: nothing happens, so there is nothing to ask.
        let merging = matches!(cost.operation, Some((Operation::Merge, _)));
        if matches!(mode, ResetMode::Soft | ResetMode::Keep) && (merging || !conflicts.is_empty()) {
            return Ok(Self::nothing(mode));
        }
        let target = target.to_hex().to_string();
        match mode {
            ResetMode::Soft => {}
            ResetMode::Hard => {
                cost.hard = Some(reset_preview(runner, &target).map_err(text)?);
                return Ok(cost);
            }
            ResetMode::Mixed | ResetMode::Keep | ResetMode::Merge => {
                // Staged, and not what the commit has anyway. `d`: an entry the index does
                // not have (a staged deletion) or has in conflict holds no staged content.
                let staged = names(runner, &["--cached", "--diff-filter=du"])?;
                let differs: HashSet<PathBuf> =
                    names(runner, &["--cached", "--diff-filter=du", &target])?
                        .into_iter()
                        .collect();
                // Mixed and keep leave the file: only what differs from it is lost.
                let changed: Option<HashSet<PathBuf>> = match mode {
                    ResetMode::Merge => None,
                    _ => Some(names(runner, &[])?.into_iter().collect()),
                };
                cost.staged = staged
                    .into_iter()
                    .filter(|p| differs.contains(p))
                    .filter(|p| changed.as_ref().is_none_or(|c| c.contains(p)))
                    .collect();
            }
        }
        if mode == ResetMode::Merge {
            cost.resolved = conflicts
                .into_iter()
                .filter(|file| !is_untouched(runner, file))
                .map(|file| file.path)
                .collect();
        }
        if matches!(mode, ResetMode::Keep | ResetMode::Merge) {
            let preview = reset_preview(runner, &target).map_err(text)?;
            for path in preview.overwritten_untracked {
                // git itself refuses to overwrite a file that is not ignored.
                if holds_ignored(runner, &path)? {
                    cost.ignored.push(path);
                }
            }
        }
        Ok(cost)
    }

    fn needs_question(&self) -> bool {
        self.operation.is_some()
            || self.hard.is_some()
            || !self.staged.is_empty()
            || !self.resolved.is_empty()
            || !self.ignored.is_empty()
    }
}

fn paths(output: &[u8]) -> impl Iterator<Item = PathBuf> + '_ {
    output
        .split(|&b| b == 0)
        .filter(|name| !name.is_empty())
        .map(|name| PathBuf::from(OsStr::from_bytes(name)))
}

/// The files of `git diff` with `args`.
fn names(runner: &GitRunner, args: &[&str]) -> Result<Vec<PathBuf>, String> {
    let mut command = vec![
        "diff",
        "--name-only",
        "--no-renames",
        "--ignore-submodules=all",
        "-z",
    ];
    command.extend(args);
    command.push("--");
    let out = runner.run_ok(command).map_err(|e| error_text(&e))?;
    Ok(paths(&out.stdout).collect())
}

/// Whether `path` is, or holds, an ignored file.
fn holds_ignored(runner: &GitRunner, path: &Path) -> Result<bool, String> {
    let args: [&OsStr; 7] = [
        "ls-files".as_ref(),
        "-z".as_ref(),
        "--others".as_ref(),
        "--ignored".as_ref(),
        "--exclude-standard".as_ref(),
        "--".as_ref(),
        path.as_os_str(),
    ];
    let out = runner
        .clone()
        .with_env("GIT_LITERAL_PATHSPECS", "1")
        .run_ok(args)
        .map_err(|e| error_text(&e))?;
    Ok(!out.stdout.is_empty())
}

enum Event {
    Loaded(Result<ResetDialog, String>),
    Confirm(Confirm),
    Moved(Result<Moved, String>),
}

struct Session {
    target: Target,
    events: (Sender<Event>, Receiver<Event>),
    loading: bool,
    /// A command is running.
    busy: bool,
    dialog: Option<ResetDialog>,
    confirm: Option<Confirm>,
    drawn: bool,
}

pub(crate) struct ResetBranchOps {
    session: Option<Session>,
    config_dir: Option<ConfigDir>,
    prefs: OperationPrefs,
}

fn current_dialog(runner: &GitRunner, commit: ObjectId) -> Result<ResetDialog, String> {
    Ok(ResetDialog::Current(Box::new(Current {
        head: Head::read(runner)?,
        commit: read_commit(runner, commit)?,
        mode: ResetMode::Soft,
        operation: operation_state(runner)
            .map_err(|e| error_text(&e))?
            .map(|s| s.operation),
    })))
}

fn another_dialog(
    runner: &GitRunner,
    commit: ObjectId,
    checkout: bool,
) -> Result<ResetDialog, String> {
    let branches = list_branches(runner).map_err(|e| error_text(&e))?;
    let locals: Vec<&BranchInfo> = branches.iter().filter(|b| !b.is_remote).collect();
    let remotes_here: Vec<&str> = branches
        .iter()
        .filter(|b| b.is_remote && b.target == commit)
        .map(|b| b.name.as_str())
        .collect();
    let tracks_here = |b: &BranchInfo| {
        b.upstream
            .as_deref()
            .is_some_and(|u| remotes_here.contains(&u))
    };
    let mut offered: Vec<&&BranchInfo> = locals
        .iter()
        .filter(|b| !b.is_head && b.target != commit)
        .collect();
    // GE: those that track a branch at this commit first.
    offered.sort_by_key(|b| !tracks_here(b));
    let tracking: Vec<&str> = offered
        .iter()
        .filter(|b| tracks_here(b))
        .map(|b| b.name.as_str())
        .collect();
    let name = match tracking.as_slice() {
        [only] if remotes_here.len() == 1 => (*only).to_owned(),
        _ => String::new(),
    };
    Ok(ResetDialog::Another(Box::new(Another {
        commit: read_commit(runner, commit)?,
        offered: offered.iter().map(|b| b.name.clone()).collect(),
        locals: locals.iter().map(|b| b.name.clone()).collect(),
        name,
        checkout,
        force: false,
        error: None,
        focus: true,
    })))
}

fn read_commit(runner: &GitRunner, id: ObjectId) -> Result<Revision, String> {
    read_revision(runner, &CommandCache::default(), &id, false)
        .map_err(|e| error_text(&e))?
        .ok_or_else(|| trf("Commit {0} does not exist.", &[&id]))
}

/// Reset the current branch, unless `head` is not where the dialog saw it, or what it costs
/// was not agreed to: `shown` is what the user was asked about.
fn reset_current(
    runner: &GitRunner,
    head: &Head,
    target: ObjectId,
    mode: ResetMode,
    shown: Option<&Cost>,
) -> Event {
    let moved = (|| {
        if Head::read(runner)? != *head {
            return Err(tr("The current branch changed meanwhile, nothing was reset.").to_owned());
        }
        let cost = Cost::read(runner, target, mode)?;
        if cost.needs_question() && shown != Some(&cost) {
            return Ok(Err(cost));
        }
        let done = reset(runner, &target.to_hex(), mode).map_err(|e| error_text(&e))?;
        Ok(Ok(Moved {
            branch: head.branch.clone(),
            old: done.old_head,
            new: done.new_head,
            current: true,
        }))
    })();
    match moved {
        Ok(Ok(moved)) => Event::Moved(Ok(moved)),
        Ok(Err(cost)) => Event::Confirm(Confirm::Cost {
            cost: Box::new(cost),
            changed: shown.is_some(),
        }),
        Err(e) => Event::Moved(Err(e)),
    }
}

/// Move `branch`; without `force` only forwards, and then it is asked about.
fn reset_other(runner: &GitRunner, branch: &str, target: ObjectId, force: bool) -> Event {
    let moved = (|| {
        if let Some(tree) = branch_checked_out_in(runner, branch).map_err(|e| error_text(&e))? {
            let tree: PathBuf = tree;
            return Err(trf(
                "Branch '{0}' is checked out in '{1}'.",
                &[&branch, &tree.display()],
            ));
        }
        let forward = is_merged(runner, branch, &target.to_hex()).map_err(|e| error_text(&e))?;
        if !forward && !force {
            return Ok(None);
        }
        let done =
            move_branch(runner, branch, &target.to_hex(), !forward).map_err(|e| error_text(&e))?;
        Ok(Some(Moved {
            branch: Some(branch.to_owned()),
            old: Some(done.old),
            new: done.new,
            current: false,
        }))
    })();
    match moved {
        Ok(Some(moved)) => Event::Moved(Ok(moved)),
        Ok(None) => Event::Confirm(Confirm::NotForward(branch.to_owned())),
        Err(e) => Event::Moved(Err(e)),
    }
}

impl ResetBranchOps {
    pub(crate) fn new(config_dir: Option<ConfigDir>, prefs: OperationPrefs) -> Self {
        Self {
            session: None,
            config_dir,
            prefs,
        }
    }

    /// The choices the settings dialog saved.
    pub(crate) fn set_prefs(&mut self, prefs: OperationPrefs) {
        self.prefs = prefs;
    }

    pub(crate) fn is_active(&self) -> bool {
        self.session.is_some()
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.loading || s.busy)
    }

    pub(crate) fn retain(&mut self, work_tree: Option<&Path>) {
        if self
            .session
            .as_ref()
            .is_some_and(|s| Some(s.target.work_tree.as_path()) != work_tree)
        {
            self.session = None;
        }
    }

    pub(crate) fn current(&mut self, target: Target, commit: ObjectId) -> Outcome {
        self.open(target, move |runner| current_dialog(runner, commit))
    }

    pub(crate) fn another(&mut self, target: Target, commit: ObjectId) -> Outcome {
        let checkout = self.prefs.reset_checkout;
        self.open(target, move |runner| {
            another_dialog(runner, commit, checkout)
        })
    }

    fn open(
        &mut self,
        target: Target,
        read: impl FnOnce(&GitRunner) -> Result<ResetDialog, String> + Send + 'static,
    ) -> Outcome {
        let mut out = Outcome::default();
        if self.session.is_some() {
            return out;
        }
        let events = mpsc::channel();
        let tx = events.0.clone();
        match target.spawn(tx, move |runner| Event::Loaded(read(runner))) {
            Ok(()) => {
                self.session = Some(Session {
                    target,
                    events,
                    loading: true,
                    busy: false,
                    dialog: None,
                    confirm: None,
                    drawn: false,
                });
            }
            Err(e) => out.message = Some((tr("Reset branch"), e, Icon::Warning)),
        }
        out
    }

    pub(crate) fn poll(&mut self) -> Outcome {
        let mut out = Outcome::default();
        while let Some(session) = &mut self.session
            && let Ok(event) = session.events.1.try_recv()
        {
            session.busy = false;
            match event {
                Event::Loaded(Ok(dialog)) => {
                    session.loading = false;
                    session.dialog = Some(dialog);
                }
                Event::Loaded(Err(e)) => {
                    out.message = Some((tr("Reset branch"), e, Icon::Warning));
                    self.session = None;
                }
                Event::Confirm(confirm) => session.confirm = Some(confirm),
                Event::Moved(Err(e)) => {
                    out.reload = true;
                    out.message = Some((tr("Reset branch"), e, Icon::Warning));
                }
                Event::Moved(Ok(moved)) => {
                    out.reload = true;
                    if let Some(ResetDialog::Another(d)) = &session.dialog
                        && d.checkout
                    {
                        out.branch = Some(BranchCommand::Checkout {
                            branch: moved.branch.clone(),
                            remote: false,
                        });
                    }
                    out.message = report(&moved);
                    self.session = None;
                }
            }
        }
        out
    }

    pub(crate) fn show(&mut self, ctx: &Context) -> Outcome {
        let out = Outcome::default();
        let Some(session) = &mut self.session else {
            return out;
        };
        let Some(dialog) = &mut session.dialog else {
            if session.loading {
                dialogs::progress(ctx, tr("Reading the branch…"));
            }
            return out;
        };
        let covered = session.busy || session.confirm.is_some();
        let (id, title, width) = match dialog {
            ResetDialog::Current(_) => (
                "reset_current_dialog",
                tr("Reset current branch"),
                CURRENT_WIDTH,
            ),
            ResetDialog::Another(_) => ("reset_another_dialog", tr("Reset branch"), ANOTHER_WIDTH),
        };
        let busy = session.busy;
        let (result, close) = dialogs::dialog(ctx, id, title, width, |ui| {
            if covered {
                ui.disable();
            }
            let result = match dialog {
                ResetDialog::Current(d) => d.show(ui),
                ResetDialog::Another(d) => d.show(ui, covered),
            };
            if busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr("Resetting…"));
                });
            }
            result
        });
        let mut hold = !session.drawn;
        session.drawn = true;
        if !covered {
            if result == Button::Ok {
                self.submit();
                ctx.request_repaint();
            } else if close || result == Button::Cancel {
                self.session = None;
                ctx.request_repaint();
            }
            return out;
        }
        if let Some(confirm) = &session.confirm {
            if std::mem::take(&mut hold) {
                ctx.request_repaint();
            } else if let Some(answer) = ask(ctx, confirm) {
                self.answered(answer == Some(0));
                ctx.request_repaint();
            }
        }
        out
    }

    /// OK was clicked.
    fn submit(&mut self) {
        let Some(session) = &mut self.session else {
            return;
        };
        let tx = session.events.0.clone();
        let spawned = match &mut session.dialog {
            Some(ResetDialog::Current(d)) => {
                let (head, target, mode) = (d.head.clone(), d.commit.id, d.mode);
                session.target.spawn(tx, move |runner| {
                    reset_current(runner, &head, target, mode, None)
                })
            }
            Some(ResetDialog::Another(d)) => {
                let name = d.name.trim().to_owned();
                if !d.locals.contains(&name) {
                    d.error = Some(trf(
                        "The entered value '{0}' is not the name of an existing local branch.",
                        &[&name],
                    ));
                    return;
                }
                let checkout = d.checkout;
                if checkout != self.prefs.reset_checkout {
                    let dir = self.config_dir.as_ref();
                    remember(&mut self.prefs, dir, |p| p.reset_checkout = checkout);
                }
                let (target, force) = (d.commit.id, d.force);
                session
                    .target
                    .spawn(tx, move |runner| reset_other(runner, &name, target, force))
            }
            None => return,
        };
        session.busy = spawned.is_ok();
    }

    fn answered(&mut self, yes: bool) {
        let Some(session) = &mut self.session else {
            return;
        };
        let confirm = session.confirm.take();
        if !yes {
            return;
        }
        let tx = session.events.0.clone();
        let spawned = match (confirm, &session.dialog) {
            (Some(Confirm::Cost { cost, .. }), Some(ResetDialog::Current(d))) => {
                let (head, target) = (d.head.clone(), d.commit.id);
                session.target.spawn(tx, move |runner| {
                    reset_current(runner, &head, target, cost.mode, Some(&cost))
                })
            }
            (Some(Confirm::NotForward(name)), Some(ResetDialog::Another(d))) => {
                let target = d.commit.id;
                session
                    .target
                    .spawn(tx, move |runner| reset_other(runner, &name, target, true))
            }
            _ => return,
        };
        session.busy = spawned.is_ok();
    }
}

/// Where the branch was, to go back there.
fn report(moved: &Moved) -> Option<(&'static str, String, Icon)> {
    let old = moved.old.filter(|&old| old != moved.new)?;
    let what = match &moved.branch {
        Some(branch) => format!("{} '{branch}'", tr("Branch")),
        None => tr("The detached HEAD").to_owned(),
    };
    let back = match &moved.branch {
        Some(branch) if !moved.current => format!("git branch --force {branch} {old}"),
        _ => format!("git reset --keep {old}"),
    };
    let text = trf(
        "{0} was reset to {1}.\n\nIt was at {2}\nTo go back: {3}",
        &[&what, &moved.new.short(10), &old, &back],
    );
    Some((tr("Reset branch"), text, Icon::Information))
}

/// At most 20 lines of a list.
fn lines(items: impl ExactSizeIterator<Item = String>) -> String {
    const SHOWN: usize = 20;
    let count = items.len();
    let mut text: String = items.take(SHOWN).map(|i| format!("\n  {i}")).collect();
    if count > SHOWN {
        text += &format!(
            "
  … {}",
            trf("and {0} more", &[&(count - SHOWN)])
        );
    }
    text
}

/// What a reset does to the operation in progress.
fn ends(operation: Operation, remaining: usize, mode: ResetMode) -> String {
    let name = operation.name();
    let discards = matches!(mode, ResetMode::Merge | ResetMode::Hard);
    let mut text = trf(
        "A {0} is in progress, and resetting does not abort it: ",
        &[&name],
    );
    match operation {
        Operation::Merge => {
            text += tr(
                "the merge is forgotten. It will not be recorded as a merge: a commit made \
                     afterwards has one parent only, and the other branch does not count as \
                     merged. ",
            );
            text += if discards {
                tr("The merged changes and your conflict resolutions are discarded.")
            } else {
                tr("The merged changes stay in your files as ordinary uncommitted changes.")
            };
        }
        Operation::CherryPick | Operation::Revert => {
            text += tr(
                "git forgets the commit it is applying, which is then not committed with \
                     its message any more. ",
            );
            text += if discards {
                tr("Its changes are discarded.")
            } else {
                tr("Its changes stay as ordinary uncommitted changes.")
            };
            if remaining > 0 {
                text += &trf(
                    " The {0} commit(s) still to come stay queued.",
                    &[&remaining],
                );
            }
        }
        Operation::Rebase | Operation::Am => {
            text += &trf(
                "the {0} stays in progress and goes on from the commit you reset to. What \
                 it has applied already, and the commit it stopped at, can drop out of the \
                 result.",
                &[&name],
            );
        }
    }
    text + &trf(
        "\n\nThe usual way to give the {0} up is \"Abort\" in the bar above the history.",
        &[&name],
    )
}

fn cost_text(cost: &Cost, changed: bool) -> String {
    let mut text = String::new();
    if changed {
        text += tr("The repository changed meanwhile, look again.\n\n");
    }
    if let Some((operation, remaining)) = cost.operation {
        text += &ends(operation, remaining, cost.mode);
        text += "\n\n";
    }
    let path = |p: &PathBuf| p.display().to_string();
    let mut list = |title: &str, files: &[PathBuf]| {
        if !files.is_empty() {
            text += title;
            text += &lines(files.iter().map(path));
            text += "\n\n";
        }
    };
    list(
        if cost.mode == ResetMode::Merge {
            tr("Staged changes that are thrown away:")
        } else {
            tr("Staged changes that are lost, the files having been changed again since:")
        },
        &cost.staged,
    );
    list(
        tr("Conflicted files whose changes of yours are lost:"),
        &cost.resolved,
    );
    list(tr("Ignored files that are overwritten:"), &cost.ignored);
    let Some(preview) = &cost.hard else {
        return text + tr("Reset anyway?");
    };
    text += tr("You are about to discard ALL local changes, are you sure?");
    if !preview.uncommitted.is_empty() {
        text += tr("\n\nUncommitted changes that are lost:");
        text += &lines(preview.uncommitted.iter().map(path));
    }
    if !preview.overwritten_untracked.is_empty() {
        text += tr("\n\nUntracked files that are overwritten:");
        text += &lines(preview.overwritten_untracked.iter().map(path));
    }
    if !preview.unreachable.is_empty() {
        text += tr("\n\nCommits that no branch or tag keeps any more:");
        let commit =
            |c: &gitext_git::UnreachableCommit| format!("{} {}", c.id.short(10), c.subject);
        text += &lines(preview.unreachable.iter().map(commit));
    }
    text
}

fn ask(ctx: &Context, confirm: &Confirm) -> Option<Option<usize>> {
    let (text, button) = match confirm {
        Confirm::Cost { cost, changed } => {
            let button = if cost.mode == ResetMode::Hard {
                tr("Reset hard")
            } else {
                tr("Reset anyway")
            };
            (cost_text(cost, *changed), button)
        }
        Confirm::NotForward(branch) => (
            trf(
                "Resetting '{0}' to this commit is not a fast-forward: commits of the branch \
                 may be left without any ref.\n\nReset it anyway?",
                &[&branch],
            ),
            tr("Reset anyway"),
        ),
    };
    let buttons = [(button, true), (tr("Cancel"), true)];
    dialogs::choose(
        ctx,
        tr("Reset branch"),
        &text,
        Icon::Warning,
        None,
        &buttons,
        1,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Button {
    None,
    Ok,
    Cancel,
}

/// OK and Cancel, OK being the default.
fn buttons(ui: &mut Ui, ok: bool, dialog: &str) -> Button {
    ui.add_space(8.0);
    let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT);
    let layout = egui::Layout::right_to_left(egui::Align::Center);
    ui.allocate_ui_with_layout(row, layout, |ui| {
        let size = vec2(
            metrics::DIALOG_BUTTON_MIN_WIDTH,
            metrics::DIALOG_BUTTON_HEIGHT,
        );
        let mut clicked = Button::None;
        if ui
            .add(egui::Button::new(tr("Cancel")).min_size(size))
            .clicked()
        {
            clicked = Button::Cancel;
        }
        let response = ui.add_enabled(ok, egui::Button::new(tr("OK")).min_size(size));
        dialogs::default_focus(ui, &response, dialog);
        if response.clicked() {
            clicked = Button::Ok;
        }
        clicked
    })
    .inner
}

impl Current {
    fn show(&mut self, ui: &mut Ui) -> Button {
        let p = palette();
        let name = self.head.branch.as_deref().unwrap_or("HEAD");
        ui.label(trf("Reset branch '{0}' to revision:", &[&name]));
        summary(ui, &self.commit);
        if let Some(operation) = self.operation {
            error_line(
                ui,
                &trf(
                    "A {0} is in progress: resetting can end it and drop what was resolved.",
                    &[&operation.name()],
                ),
            );
        }
        group(ui, tr("Reset type"), |ui| {
            for (mode, text) in MODES {
                // GE's colours: the darker the more that can be lost.
                let fill = match mode {
                    ResetMode::Soft => p.reset_soft_bg,
                    ResetMode::Hard => p.reset_hard_bg,
                    _ => p.reset_mixed_bg,
                };
                Frame::NONE
                    .fill(fill)
                    .inner_margin(Margin::symmetric(4, 2))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let text = egui::RichText::new(tr(text)).color(p.reset_mode_fg);
                        widgets::radio_value(ui, &mut self.mode, mode, text);
                    });
            }
        });
        buttons(ui, true, "reset_current_dialog")
    }
}

impl Another {
    fn show(&mut self, ui: &mut Ui, covered: bool) -> Button {
        const LABEL: f32 = 130.0;
        ui.horizontal(|ui| {
            ui.add(gitext_ui::icons::image(ui.ctx(), Icon::Warning));
            ui.add(
                egui::Label::new(tr(
                    "You can only reset a branch safely if there is a direct path from it to \
                     selected revision.\nForcing a branch to reset if it has not been merged \
                     might leave some commits unreachable.",
                ))
                .wrap(),
            );
        });
        ui.add_space(4.0);
        let width = ui.available_width() - LABEL - ui.spacing().item_spacing.x;
        let mut enter = false;
        labeled(ui, tr("Reset local branch:"), LABEL, |ui, label| {
            let (field, _) = combo_box_with_arrow(
                ui,
                &mut self.name,
                "reset_another_name",
                tr("Branch list"),
                label,
                width,
                &self.offered,
            );
            if std::mem::take(&mut self.focus) && !covered {
                focus_selected(ui, &field, &self.name);
            }
            if field.changed() {
                self.error = None;
            }
            enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        });
        widgets::scroll_area(ui, ScrollArea::vertical().max_height(120.0), |ui| {
            summary(ui, &self.commit);
        });
        ui.checkbox(&mut self.checkout, tr("Checkout branch after reset"));
        ui.checkbox(
            &mut self.force,
            tr("Force reset for a non-fast-forward reset"),
        );
        if let Some(error) = &self.error {
            error_line(ui, error);
        }
        let ok = !self.name.trim().is_empty();
        let clicked = buttons(ui, ok, "reset_another_dialog");
        if enter && ok { Button::Ok } else { clicked }
    }
}
