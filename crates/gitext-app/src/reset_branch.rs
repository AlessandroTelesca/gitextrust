//! "Reset current branch" and "Reset another branch" (GE's `FormResetCurrentBranch` and
//! `FormResetAnotherBranch`).
//!
//! What can cost the user work:
//!
//! * a hard reset is confirmed with what `reset_preview` says is lost (uncommitted files,
//!   overwritten untracked files, commits without a ref), Cancel being the default; the
//!   preview is read again before the reset, and a new difference is asked about again;
//! * a reset of the current branch is refused if another one was checked out, or a commit was
//!   made, since the dialog opened;
//! * another branch is only moved backwards or sideways after a question (or GE's "Force"
//!   box), and never while it is checked out somewhere;
//! * every move says where the branch was, to go back.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

use egui::{Context, Frame, Margin, ScrollArea, Ui, vec2};
use gitext_git::{
    BranchInfo, CommandCache, GitRunner, ObjectId, Operation, ResetMode, ResetPreview, Revision,
    branch_checked_out_in, is_merged, list_branches, move_branch, operation_state, read_revision,
    reset, reset_preview,
};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, widgets};

use crate::ConfigDir;
use crate::branch_dialogs::{combo_box_with_arrow, error_line, group, labeled};
use crate::branch_ops::BranchCommand;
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
        "Keep: update working directory to the commit (abort if there are local changes), reset \
         index",
    ),
    (
        ResetMode::Merge,
        "Merge: update working directory to the commit and keep local changes (abort if there \
         are conflicts), reset index",
    ),
    (
        ResetMode::Hard,
        "Hard: reset working directory and index (discard ALL local changes, even uncommitted \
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
            branch: line(&["symbolic-ref", "--quiet", "--short", "HEAD"])?,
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
    Hard {
        preview: ResetPreview,
        changed: bool,
    },
    NotForward(String),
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
        .ok_or_else(|| format!("Commit {id} does not exist."))
}

/// Reset the current branch, unless `head` is not where the dialog saw it, or (for a hard
/// reset) what is lost is not what `shown` said.
fn reset_current(
    runner: &GitRunner,
    head: &Head,
    target: ObjectId,
    mode: ResetMode,
    shown: Option<&ResetPreview>,
) -> Event {
    let moved = (|| {
        if Head::read(runner)? != *head {
            return Err("The current branch changed meanwhile, nothing was reset.".to_owned());
        }
        if let Some(shown) = shown {
            let now = reset_preview(runner, &target.to_hex()).map_err(|e| error_text(&e))?;
            if now != *shown {
                return Ok(Err(now));
            }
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
        Ok(Err(preview)) => Event::Confirm(Confirm::Hard {
            preview,
            changed: true,
        }),
        Err(e) => Event::Moved(Err(e)),
    }
}

/// Move `branch`; without `force` only forwards, and then it is asked about.
fn reset_other(runner: &GitRunner, branch: &str, target: ObjectId, force: bool) -> Event {
    let moved = (|| {
        if let Some(tree) = branch_checked_out_in(runner, branch).map_err(|e| error_text(&e))? {
            let tree: PathBuf = tree;
            return Err(format!(
                "Branch '{branch}' is checked out in '{}'.",
                tree.display()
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
            Err(e) => out.message = Some(("Reset branch", e, Icon::Warning)),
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
                    out.message = Some(("Reset branch", e, Icon::Warning));
                    self.session = None;
                }
                Event::Confirm(confirm) => session.confirm = Some(confirm),
                Event::Moved(Err(e)) => {
                    out.reload = true;
                    out.message = Some(("Reset branch", e, Icon::Warning));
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
                dialogs::progress(ctx, "Reading the branch…");
            }
            return out;
        };
        let covered = session.busy || session.confirm.is_some();
        let (id, title, width) = match dialog {
            ResetDialog::Current(_) => (
                "reset_current_dialog",
                "Reset current branch",
                CURRENT_WIDTH,
            ),
            ResetDialog::Another(_) => ("reset_another_dialog", "Reset branch", ANOTHER_WIDTH),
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
                    ui.label("Resetting…");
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
                    if mode != ResetMode::Hard {
                        return reset_current(runner, &head, target, mode, None);
                    }
                    match reset_preview(runner, &target.to_hex()) {
                        Ok(preview) => Event::Confirm(Confirm::Hard {
                            preview,
                            changed: false,
                        }),
                        Err(e) => Event::Moved(Err(error_text(&e))),
                    }
                })
            }
            Some(ResetDialog::Another(d)) => {
                let name = d.name.trim().to_owned();
                if !d.locals.contains(&name) {
                    d.error = Some(format!(
                        "The entered value '{name}' is not the name of an existing local branch."
                    ));
                    return;
                }
                if d.checkout != self.prefs.reset_checkout {
                    self.prefs.reset_checkout = d.checkout;
                    if let Some(dir) = &self.config_dir {
                        let mut saved = OperationPrefs::load(dir);
                        saved.reset_checkout = d.checkout;
                        saved.save(dir);
                    }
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
            (Some(Confirm::Hard { preview, .. }), Some(ResetDialog::Current(d))) => {
                let (head, target) = (d.head.clone(), d.commit.id);
                session.target.spawn(tx, move |runner| {
                    reset_current(runner, &head, target, ResetMode::Hard, Some(&preview))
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
        Some(branch) => format!("Branch '{branch}'"),
        None => "The detached HEAD".to_owned(),
    };
    let back = match &moved.branch {
        Some(branch) if !moved.current => format!("git branch --force {branch} {old}"),
        _ => format!("git reset --keep {old}"),
    };
    let text = format!(
        "{what} was reset to {}.\n\nIt was at {old}\nTo go back: {back}",
        moved.new.short(10)
    );
    Some(("Reset branch", text, Icon::Information))
}

/// At most 20 lines of a list.
fn lines(items: impl ExactSizeIterator<Item = String>) -> String {
    const SHOWN: usize = 20;
    let count = items.len();
    let mut text: String = items.take(SHOWN).map(|i| format!("\n  {i}")).collect();
    if count > SHOWN {
        text += &format!("\n  … and {} more", count - SHOWN);
    }
    text
}

fn hard_warning(preview: &ResetPreview, changed: bool) -> String {
    let mut text = String::new();
    if changed {
        text += "The repository changed meanwhile, look again.\n\n";
    }
    text += "You are about to discard ALL local changes, are you sure?";
    let path = |p: &PathBuf| p.display().to_string();
    if !preview.uncommitted.is_empty() {
        text += "\n\nUncommitted changes that are lost:";
        text += &lines(preview.uncommitted.iter().map(path));
    }
    if !preview.overwritten_untracked.is_empty() {
        text += "\n\nUntracked files that are overwritten:";
        text += &lines(preview.overwritten_untracked.iter().map(path));
    }
    if !preview.unreachable.is_empty() {
        text += "\n\nCommits that no branch or tag keeps any more:";
        let commit =
            |c: &gitext_git::UnreachableCommit| format!("{} {}", c.id.short(10), c.subject);
        text += &lines(preview.unreachable.iter().map(commit));
    }
    text
}

fn ask(ctx: &Context, confirm: &Confirm) -> Option<Option<usize>> {
    let (text, button) = match confirm {
        Confirm::Hard { preview, changed } => (hard_warning(preview, *changed), "Reset hard"),
        Confirm::NotForward(branch) => (
            format!(
                "Resetting '{branch}' to this commit is not a fast-forward: commits of the branch \
                 may be left without any ref.\n\nReset it anyway?"
            ),
            "Reset anyway",
        ),
    };
    let buttons = [(button, true), ("Cancel", true)];
    dialogs::choose(ctx, "Reset branch", &text, Icon::Warning, None, &buttons, 1)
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
        if ui.add(egui::Button::new("Cancel").min_size(size)).clicked() {
            clicked = Button::Cancel;
        }
        let response = ui.add_enabled(ok, egui::Button::new("OK").min_size(size));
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
        ui.label(format!("Reset branch '{name}' to revision:"));
        summary(ui, &self.commit);
        if let Some(operation) = self.operation {
            error_line(
                ui,
                &format!(
                    "A {} is in progress: resetting can end it and drop what was resolved.",
                    operation.name()
                ),
            );
        }
        group(ui, "Reset type", |ui| {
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
                        let text = egui::RichText::new(text).color(p.reset_mode_fg);
                        ui.radio_value(&mut self.mode, mode, text);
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
                egui::Label::new(
                    "You can only reset a branch safely if there is a direct path from it to \
                     selected revision.\nForcing a branch to reset if it has not been merged \
                     might leave some commits unreachable.",
                )
                .wrap(),
            );
        });
        ui.add_space(4.0);
        let width = ui.available_width() - LABEL - ui.spacing().item_spacing.x;
        let mut enter = false;
        labeled(ui, "Reset local branch:", LABEL, |ui, label| {
            let (field, _) = combo_box_with_arrow(
                ui,
                &mut self.name,
                "reset_another_name",
                "Branch list",
                label,
                width,
                &self.offered,
            );
            if std::mem::take(&mut self.focus) && !covered {
                field.request_focus();
            }
            if field.changed() {
                self.error = None;
            }
            enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        });
        widgets::scroll_area(ui, ScrollArea::vertical().max_height(120.0), |ui| {
            summary(ui, &self.commit);
        });
        ui.checkbox(&mut self.checkout, "Checkout branch after reset");
        ui.checkbox(&mut self.force, "Force reset for a non-fast-forward reset");
        if let Some(error) = &self.error {
            error_line(ui, error);
        }
        let ok = !self.name.trim().is_empty();
        let clicked = buttons(ui, ok, "reset_another_dialog");
        if enter && ok { Button::Ok } else { clicked }
    }
}
