//! The main toolbar, left to right. Buttons with more than a line or two have their own file next
//! to this one.

use egui::Ui;
use gitext_i18n::tr;
use gitext_ui::{Icon, widgets};

use super::filter_strip::filter_strip;
use crate::artificial::commit_button;
use crate::bare;
use crate::repo::RepoView;
use crate::{Action, GitExtApp, stash_menu, worktree_menu};

mod branch;
mod layout_buttons;
mod pull;
mod push;
mod shell;
mod submodules;
mod work_dir;

use branch::branch_button;
use layout_buttons::layout_buttons;
use pull::pull_button;
use push::push_button;
use shell::shell_buttons;
use submodules::submodules_button;
use work_dir::work_dir_button;

/// The toolbar, in the order of `FormBrowse.axaml` (Refresh, layout toggles, submodules,
/// worktrees, working directory, branch, pull, push, commit, stash, explorer, shell, settings),
/// followed by the filter toolbar.
pub(crate) fn toolbar(ui: &mut Ui, app: &mut GitExtApp, actions: &mut Vec<Action>) {
    let has_repo = app.repo.is_some();
    let work_dir = app.repo.as_ref().map(|r| {
        let tree = r.info.root();
        let short = tree.file_name().map_or_else(
            || tree.display().to_string(),
            |n| n.to_string_lossy().into(),
        );
        (short, tree.display().to_string())
    });
    let branch = app.repo.as_ref().and_then(|r| r.branch_name());
    // git's word for a detached head.
    let branch = branch.map(|b| match b.as_str() {
        "(no branch)" => format!("({})", tr("no branch")),
        _ => b,
    });
    widgets::toolbar(ui, |ui| {
        ui.add_enabled_ui(has_repo, |ui| {
            if widgets::toolbar_button(ui, Icon::Refresh, tr("Refresh")).clicked() {
                actions.push(Action::Refresh);
            }
        });
        widgets::toolbar_separator(ui);
        layout_buttons(ui, has_repo, app.layout, actions);
        widgets::toolbar_separator(ui);
        ui.add_enabled_ui(has_repo, |ui| {
            let submodules = app.repo.as_ref().map(|r| &r.submodules);
            submodules_button(ui, submodules, actions);
            let worktrees = app.repo.as_ref().map(|r| r.info.root());
            let worktrees = worktrees.and_then(|w| app.manage.worktrees.list(w));
            worktree_menu::toolbar_button(ui, worktrees, actions);
            if let Some((short, full)) = work_dir.as_ref() {
                let favourites = &app.repo_ops.favourites;
                work_dir_button(ui, short, full, app.recent.paths(), favourites, actions);
            }
            if let Some(branch) = branch.as_deref() {
                branch_button(ui, app, branch, actions);
            }
        });
        widgets::toolbar_separator(ui);
        ui.add_enabled_ui(has_repo, |ui| {
            let upstreams = app.repo.as_ref().and_then(|r| r.upstreams.as_ref());
            let one_remote = upstreams.is_some_and(|u| u.remotes <= 1);
            pull_button(ui, app.remotes.prefs.default_pull, one_remote, actions);
            let tracking = app.repo.as_ref().and_then(RepoView::current_tracking);
            push_button(ui, tracking, actions);
            // Commit and stash need the working directory.
            let bare = app.repo.as_ref().is_some_and(RepoView::is_bare);
            ui.add_enabled_ui(has_repo && !bare, |ui| {
                let tooltip = tr("Commit (Ctrl+Space)");
                let (icon, text) = commit_button(app.repo.as_ref().and_then(RepoView::status));
                let commit = widgets::toolbar_button_text(ui, icon, &text, tooltip);
                if commit.clicked() {
                    actions.push(Action::OpenCommit);
                }
                if bare {
                    commit.on_disabled_hover_text(tr(bare::REASON));
                }
                let count = app.stash.prefs().show_count;
                let count = app.repo.as_ref().filter(|_| count).map(|r| r.stashes.len());
                stash_menu::toolbar_button(ui, count, actions);
            });
        });
        widgets::toolbar_separator(ui);
        ui.add_enabled_ui(has_repo, |ui| shell_buttons(ui, app, actions));
        if widgets::toolbar_button(ui, Icon::Settings, tr("Settings (Ctrl+,)")).clicked() {
            actions.push(Action::Settings);
        }
        ui.add_space(6.0);
        let refs = app.repo.as_ref().and_then(|r| r.refs.as_deref());
        ui.add_enabled_ui(has_repo, |ui| {
            filter_strip(ui, &mut app.filter, refs, actions);
        });
    });
}
