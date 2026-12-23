//! The bar above the history while a merge, rebase, cherry-pick or revert is in progress,
//! files are in conflict or an autostash waits to be saved (GE's `InteractiveGitActionControl`),
//! however it was started. Its
//! buttons follow the table of `OperationState`; [`crate::sequencer_ops`] carries them out.

use egui::{Align, Frame, Layout, Margin, Ui, vec2};
use gitext_git::{Operation, OperationState};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, icons};

use crate::Action;
use crate::ops::{OpCommand, operation_title};
use crate::repo::RepoView;

/// What the bar says about `state`.
fn headline(state: Option<&OperationState>, conflicts: bool) -> String {
    let Some(state) = state else {
        return "There are unresolved merge conflicts.".to_owned();
    };
    let mut text = format!(
        "{} is currently in progress",
        operation_title(state.operation)
    );
    if conflicts {
        text += " with merge conflicts";
    }
    if let Some(progress) = &state.rebase {
        text += &format!(" (step {} of {})", progress.done, progress.total);
    } else if state.remaining > 0 {
        text += &format!(" ({} more to come)", state.remaining);
    }
    text + "."
}

/// What the state needs said besides.
fn note(state: &OperationState) -> Option<&'static str> {
    Some(match state {
        OperationState {
            operation: Operation::Am,
            ..
        } => "Continue or abort it with \"git am\" in a terminal.",
        OperationState {
            unstarted: true,
            partly_changed: true,
            ..
        } => {
            "It never started, but the work tree may be partly changed. Abort only forgets it: \
             look at the changes before you go on."
        }
        OperationState {
            unstarted: true, ..
        } => "It never started. Abort only forgets it.",
        OperationState {
            not_applied: true, ..
        } => {
            "git could not start this step, because files were in the way. Move them away, then \
             continue."
        }
        OperationState {
            conflicts: true, ..
        } => return None,
        OperationState { empty: true, .. } => {
            "The commit would be empty. Skip it, or continue to record it anyway."
        }
        OperationState { editing: true, .. } => "Stopped to edit the commit.",
        OperationState {
            no_commit: true, ..
        } => "Nothing is committed (--no-commit): the changes are left staged.",
        _ => return None,
    })
}

/// What is said about changes an autostash set aside: with a merge in progress or, `pending`,
/// with nothing in progress that would apply them.
fn autostash_note(state: Option<&OperationState>, pending: bool) -> Option<&'static str> {
    if pending {
        return Some(
            "Your changes were stashed before the merge: they are neither in your files nor in \
             the stash list. Committing the merge (the next commit) applies them again.",
        );
    }
    state
        .is_some_and(|s| s.operation == Operation::Merge && s.autostash)
        .then_some(
            "Your uncommitted changes are stashed (autostash): committing the merge applies them \
             again.",
        )
}

/// Draw the bar, if there is something to say.
pub(crate) fn show(ui: &mut Ui, repo: &RepoView, actions: &mut Vec<Action>) {
    let state = repo.operation();
    let conflicts = repo.status().is_some_and(|s| s.has_conflicts());
    let pending = repo.pending_autostash();
    if state.is_none() && !conflicts && !pending {
        return;
    }
    let p = palette();
    let (fill, color, icon) = if conflicts {
        (p.notice_conflict_bg, p.notice_conflict_fg, Icon::SolveMerge)
    } else {
        (p.notice_bg, p.notice_fg, Icon::Information)
    };
    let headline = if state.is_none() && !conflicts {
        "Changes of yours are set aside (autostash).".to_owned()
    } else {
        headline(state, conflicts)
    };
    Frame::NONE
        .fill(fill)
        .inner_margin(Margin::symmetric(6, 3))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(6.0, 2.0);
            let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT + 2.0);
            ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                // Right to left, so the buttons read in GE's order.
                if let Some(state) = state {
                    buttons(ui, state, actions);
                }
                if pending && ui.button("Save to stash list").clicked() {
                    actions.push(Action::Operation(OpCommand::SaveAutostash));
                }
                if conflicts && ui.button("Resolve...").clicked() {
                    actions.push(Action::Operation(OpCommand::ResolveConflicts));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(icons::image(ui.ctx(), icon));
                    let text = egui::RichText::new(headline).color(color);
                    let label = ui.add(egui::Label::new(text).truncate());
                    if let Some(subject) = state.and_then(|s| s.subject.as_deref()) {
                        label.on_hover_text(subject);
                    }
                });
            });
            let notes = [state.and_then(note), autostash_note(state, pending)];
            for note in notes.into_iter().flatten() {
                ui.add(egui::Label::new(egui::RichText::new(note).color(color)).wrap());
            }
        });
}

fn buttons(ui: &mut Ui, state: &OperationState, actions: &mut Vec<Action>) {
    let operation = state.operation;
    if operation == Operation::Am {
        return;
    }
    let mut button = |ui: &mut Ui, text: &str, command: OpCommand| {
        if ui.button(text).clicked() {
            actions.push(Action::Operation(command));
        }
    };
    if operation != Operation::Rebase && !state.unstarted {
        button(ui, "End and keep...", OpCommand::EndAndKeep(operation));
    }
    button(ui, "Abort", OpCommand::Abort(operation));
    if operation != Operation::Merge && !state.unstarted {
        button(ui, "Skip", OpCommand::Skip(operation));
    }
    if !state.conflicts && !state.unstarted {
        button(ui, "Continue", OpCommand::Continue(operation));
    }
}
