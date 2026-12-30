//! The layouts of the merge, cherry-pick and revert dialogs: GE's `FormMergeBranch`,
//! `FormCherryPick` and `FormRevertCommit`. [`crate::sequencer_ops`] runs what they ask for.
//! The rebase dialog and its todo list are in [`crate::rebase_dialog`] and
//! [`crate::todo_editor`].
//!
//! GE's merge dialog has no "autostash"; it is offered here among the advanced options. The
//! commit of a cherry-pick or revert is the one the dialog was opened for.

use egui::{Context, DragValue, Frame, Id, Margin, ScrollArea, Stroke, TextEdit, Ui, vec2};
use gitext_git::{
    CherryPickOptions, CommandCache, GitRunner, MergeOptions, ObjectId, RebaseOptions, RefNames,
    RevertOptions, Revision, TodoList, list_branches, read_revision,
};
use gitext_i18n::{tr, tr_in, trf};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::widgets;

use crate::branch_dialogs::{captioned, combo_box, error_line, focus_selected, group, labeled};
use crate::dialogs;
use crate::fmt;
use crate::op_prefs::OperationPrefs;
use crate::rebase_dialog::{RebaseDialog, TodoData};
use crate::sequencer_ops::Job;
use crate::todo_editor::{Purpose, TodoEditor};

const MERGE_WIDTH: f32 = 500.0;
const PICK_WIDTH: f32 = 600.0;
/// `FormMergeBranch`: the strategies of its list.
const STRATEGIES: [&str; 5] = ["resolve", "recursive", "octopus", "ours", "subtree"];

/// What a dialog shows, read off the UI thread.
pub(crate) enum DialogData {
    Merge(MergeDialog),
    Pick(Box<PickDialog>),
    Rebase(Box<RebaseDialog>),
    /// What a stopped rebase has left.
    Remaining(Box<TodoData>),
}

impl DialogData {
    pub(crate) fn merge(
        runner: &GitRunner,
        branch: Option<String>,
        prefs: OperationPrefs,
    ) -> Result<Self, String> {
        let branches = list_branches(runner).map_err(|e| e.to_string())?;
        // git is handed the names: each has to mean the branch it was listed for.
        let names = RefNames::load(runner).map_err(|e| e.to_string())?;
        let head = branches.iter().find(|b| b.is_head);
        // GE proposes the upstream of the current branch.
        let upstream = || {
            let upstream = head?.upstream.as_deref()?;
            // A remote branch, or else a local one.
            let found = branches
                .iter()
                .filter(|b| b.name == upstream)
                .max_by_key(|b| b.is_remote)?;
            Some(names.git_name(&found.full_ref).to_owned())
        };
        let branch = branch.or_else(upstream).unwrap_or_default();
        Ok(Self::Merge(MergeDialog {
            current: head.map(|b| b.name.clone()),
            branches: branches
                .iter()
                .filter(|b| !b.is_head)
                .map(|b| names.git_name(&b.full_ref).to_owned())
                .collect(),
            branch,
            no_ff: prefs.merge_no_ff,
            no_commit: prefs.merge_no_commit,
            advanced: false,
            use_strategy: false,
            strategy: STRATEGIES[0].to_owned(),
            squash: false,
            unrelated: false,
            autostash: false,
            add_log: false,
            log: 20,
            add_message: false,
            message: String::new(),
            error: None,
            focus: true,
        }))
    }

    pub(crate) fn pick(
        runner: &GitRunner,
        id: ObjectId,
        revert: bool,
        prefs: OperationPrefs,
    ) -> Result<Self, String> {
        let cache = CommandCache::default();
        let read = |id: &ObjectId| {
            read_revision(runner, &cache, id, false)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| trf("Commit {0} does not exist.", &[&id]))
        };
        let commit = read(&id)?;
        let parents = if commit.parents.len() > 1 {
            commit
                .parents
                .iter()
                .map(read)
                .collect::<Result<Vec<_>, _>>()?
        } else {
            Vec::new()
        };
        Ok(Self::Pick(Box::new(PickDialog {
            revert,
            commit,
            parents,
            parent: 0,
            make_commit: if revert {
                prefs.revert_commit
            } else {
                prefs.pick_commit
            },
            reference: prefs.pick_reference,
        })))
    }
}

pub(crate) struct MergeDialog {
    current: Option<String>,
    branches: Vec<String>,
    branch: String,
    no_ff: bool,
    no_commit: bool,
    advanced: bool,
    use_strategy: bool,
    strategy: String,
    squash: bool,
    unrelated: bool,
    autostash: bool,
    add_log: bool,
    log: u32,
    add_message: bool,
    message: String,
    error: Option<&'static str>,
    focus: bool,
}

pub(crate) struct PickDialog {
    revert: bool,
    commit: Revision,
    /// Of a merge commit.
    parents: Vec<Revision>,
    parent: usize,
    make_commit: bool,
    reference: bool,
}

/// An open dialog.
pub(crate) enum OpDialog {
    Merge(MergeDialog),
    Pick(Box<PickDialog>),
    Rebase(Box<RebaseDialog>),
    Todo(Box<TodoEditor>),
}

/// What a dialog asks for after a frame.
pub(crate) enum DialogResult {
    Open,
    Close,
    Submit(Job),
    /// "Rebase": read what decides whether it can start.
    Prepare(RebaseOptions),
    /// The todo list is ready; `pushed` commits that are on a remote get rewritten.
    Start {
        options: RebaseOptions,
        todo: TodoList,
        pushed: usize,
    },
    /// Replace the steps left of the stopped rebase.
    SaveTodo(TodoList),
}

impl OpDialog {
    pub(crate) fn new(data: DialogData) -> Self {
        match data {
            DialogData::Merge(d) => Self::Merge(d),
            DialogData::Pick(d) => Self::Pick(d),
            DialogData::Rebase(d) => Self::Rebase(d),
            DialogData::Remaining(data) => {
                Self::Todo(Box::new(TodoEditor::new(data, Purpose::Remaining)))
            }
        }
    }

    /// Draw the dialog. While it is `covered` it takes no input.
    pub(crate) fn show(&mut self, ctx: &Context, covered: bool) -> DialogResult {
        let (id, title, width) = match self {
            // These draw their own boxes.
            Self::Rebase(d) => return d.show(ctx, covered),
            Self::Todo(d) => return d.show(ctx, covered),
            Self::Merge(_) => ("merge_dialog", tr("Merge branches"), MERGE_WIDTH),
            Self::Pick(d) if d.revert => ("revert_dialog", tr("Revert commit"), PICK_WIDTH),
            Self::Pick(_) => ("cherry_pick_dialog", tr("Cherry pick commit"), PICK_WIDTH),
        };
        // "Show advanced options" makes the merge dialog taller.
        let (result, close) = dialogs::steady_dialog(ctx, id, title, width, true, |ui| {
            if covered {
                ui.disable();
            }
            match self {
                Self::Merge(d) => d.show(ui, covered),
                Self::Pick(d) => d.show(ui),
                Self::Rebase(_) | Self::Todo(_) => DialogResult::Close,
            }
        });
        if covered {
            DialogResult::Open
        } else if close && !matches!(result, DialogResult::Submit(_)) {
            DialogResult::Close
        } else {
            result
        }
    }
}

/// The default button of a form: it has the keyboard unless a field took it.
fn submit_button(ui: &mut Ui, text: &str, enabled: bool, dialog: &str) -> bool {
    ui.add_space(8.0);
    let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT);
    let layout = egui::Layout::right_to_left(egui::Align::Center);
    ui.allocate_ui_with_layout(row, layout, |ui| {
        let size = vec2(
            metrics::DIALOG_BUTTON_MIN_WIDTH,
            metrics::DIALOG_BUTTON_HEIGHT,
        );
        let response = ui.add_enabled(enabled, egui::Button::new(text).min_size(size));
        dialogs::default_focus(ui, &response, dialog);
        response.clicked()
    })
    .inner
}

impl MergeDialog {
    fn show(&mut self, ui: &mut Ui, covered: bool) -> DialogResult {
        const LABEL: f32 = 140.0;
        let width = ui.available_width() - LABEL - ui.spacing().item_spacing.x;
        let mut submit = false;
        group(ui, tr_in("FormMergeBranch", "Merge"), |ui| {
            let width = width - 16.0;
            labeled(ui, tr("Merge branch"), LABEL, |ui, label| {
                let field = combo_box(
                    ui,
                    &mut self.branch,
                    "merge_branch",
                    tr("Branch list"),
                    label,
                    width,
                    &self.branches,
                );
                if std::mem::take(&mut self.focus) && !covered {
                    focus_selected(ui, &field, &self.branch);
                }
                if field.changed() {
                    self.error = None;
                }
                submit |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            });
            labeled(ui, tr("Into current branch"), LABEL, |ui, _| {
                let name = self.current.as_deref().unwrap_or(tr("(detached HEAD)"));
                ui.strong(name);
            });
            ui.add_space(4.0);
            widgets::radio_value(
                ui,
                &mut self.no_ff,
                false,
                tr("Keep a single branch line if possible (fast forward)"),
            );
            widgets::radio_value(
                ui,
                &mut self.no_ff,
                true,
                tr("Always create a new merge commit"),
            );
            ui.checkbox(&mut self.no_commit, tr("Do not commit"));
            if ui
                .checkbox(&mut self.advanced, tr("Show advanced options"))
                .changed()
                && !self.advanced
            {
                // As GE: hidden options do nothing.
                self.use_strategy = false;
                self.squash = false;
                self.unrelated = false;
                self.autostash = false;
                self.add_message = false;
                self.add_log = false;
            }
            if self.advanced {
                self.advanced_options(ui);
            }
        });
        if let Some(error) = self.error {
            error_line(ui, error);
        }
        submit |= submit_button(ui, tr_in("FormMergeBranch", "Merge"), true, "merge_dialog");
        if !submit {
            return DialogResult::Open;
        }
        let branch = self.branch.trim();
        if branch.is_empty() {
            self.error = Some(tr("Choose the branch to merge."));
            return DialogResult::Open;
        }
        DialogResult::Submit(Job::Merge(MergeOptions {
            branch: branch.to_owned(),
            fast_forward: !self.no_ff,
            squash: self.squash && !self.no_ff,
            no_commit: self.no_commit,
            strategy: self.use_strategy.then(|| self.strategy.clone()),
            allow_unrelated_histories: self.unrelated,
            autostash: self.autostash,
            message: self.add_message.then(|| self.message.clone()),
            log: self.add_log.then_some(self.log),
        }))
    }

    fn advanced_options(&mut self, ui: &mut Ui) {
        ui.indent("merge_advanced", |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.use_strategy, tr("Use non-default merge strategy"));
                ui.add_enabled_ui(self.use_strategy, |ui| {
                    let label = ui.label(tr("Strategy")).id;
                    let items = STRATEGIES.map(str::to_owned);
                    combo_box(
                        ui,
                        &mut self.strategy,
                        "merge_strategy",
                        tr("Strategy list"),
                        label,
                        120.0,
                        &items,
                    );
                });
            });
            // git cannot squash into a merge commit.
            ui.add_enabled(
                !self.no_ff,
                egui::Checkbox::new(&mut self.squash, tr("Squash commits")),
            );
            ui.checkbox(&mut self.unrelated, tr("Allow unrelated histories"));
            ui.checkbox(
                &mut self.autostash,
                tr("Stash and reapply local changes (autostash)"),
            );
            ui.horizontal(|ui| {
                let label = ui.checkbox(&mut self.add_log, tr("Add log messages")).id;
                ui.add_enabled(self.add_log, DragValue::new(&mut self.log).range(1..=999))
                    .labelled_by(label);
            });
            ui.checkbox(&mut self.add_message, tr("Specify merge message"));
            if self.add_message {
                let label = ui.label(tr("Merge message")).id;
                ui.add(
                    TextEdit::multiline(&mut self.message)
                        .id(Id::unique("merge_message"))
                        .desired_rows(4)
                        .desired_width(f32::INFINITY),
                )
                .labelled_by(label);
            }
        });
    }
}

/// Who, when and what a commit is.
pub(crate) fn summary(ui: &mut Ui, commit: &Revision) {
    Frame::NONE
        .fill(palette().panel_bg)
        .stroke(Stroke::new(1.0, palette().border))
        .inner_margin(Margin::same(6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(captioned(tr("Author:"), &commit.author));
            let date = fmt::relative_date(fmt::now_unix(), commit.author_time);
            ui.label(captioned(tr("Date:"), &date));
            ui.label(crate::commit_info::labelled_hash(commit.id));
            let message = captioned(tr("Message:"), &commit.subject);
            ui.add(egui::Label::new(message).truncate());
        });
}

impl PickDialog {
    fn show(&mut self, ui: &mut Ui) -> DialogResult {
        ui.label(if self.revert {
            tr("Revert this commit:")
        } else {
            tr("Cherry pick this commit:")
        });
        summary(ui, &self.commit);
        if !self.parents.is_empty() {
            self.parent_list(ui);
        }
        ui.add_space(4.0);
        ui.checkbox(&mut self.make_commit, tr("Automatically create a commit"));
        if !self.revert {
            ui.checkbox(
                &mut self.reference,
                tr("Add commit reference to commit message"),
            );
        }
        let text = if self.revert {
            tr("Revert this commit")
        } else {
            tr("Cherry pick")
        };
        let mut abort = false;
        ui.add_space(8.0);
        let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT);
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        let submit = ui
            .allocate_ui_with_layout(row, layout, |ui| {
                let size = vec2(
                    metrics::DIALOG_BUTTON_MIN_WIDTH,
                    metrics::DIALOG_BUTTON_HEIGHT,
                );
                // GE's cancel button is named "Abort".
                abort = ui
                    .add(egui::Button::new(tr("Abort")).min_size(size))
                    .clicked();
                let response = ui.add(egui::Button::new(text).min_size(size));
                dialogs::default_focus(ui, &response, "pick_dialog");
                response.clicked()
            })
            .inner;
        if abort {
            return DialogResult::Close;
        }
        if !submit {
            return DialogResult::Open;
        }
        let commits = vec![self.commit.id.to_hex()];
        let mainline = (!self.parents.is_empty()).then(|| self.parent as u32 + 1);
        DialogResult::Submit(if self.revert {
            Job::Revert(RevertOptions {
                commits,
                commit: self.make_commit,
                mainline,
            })
        } else {
            Job::CherryPick(CherryPickOptions {
                commits,
                commit: self.make_commit,
                add_reference: self.reference,
                mainline,
            })
        })
    }

    fn parent_list(&mut self, ui: &mut Ui) {
        ui.add_space(4.0);
        ui.label(tr("This commit is a merge, select parent:"));
        widgets::scroll_area(ui, ScrollArea::vertical().max_height(90.0), |ui| {
            for (i, parent) in self.parents.iter().enumerate() {
                let date = fmt::relative_date(fmt::now_unix(), parent.commit_time);
                let text = format!(
                    "{}   {}   ({}, {date})",
                    i + 1,
                    parent.subject,
                    parent.author
                );
                widgets::radio_value(ui, &mut self.parent, i, text);
            }
        });
    }
}
