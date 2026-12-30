//! The View menu: GE's `RevisionGridMenuCommands`, what the revision grid shows and in which
//! order, and the theme.

use egui::{Role, Ui};
use gitext_git::SortOrder;
use gitext_i18n::tr;
use gitext_ui::Icon;

use crate::config::ThemeChoice;
use crate::filter_ops::FilterCommand;
use crate::revision_filter::BranchMode;
use crate::ui_chrome::menu_widgets::{menu_item, menu_mark, menu_radio, menu_separator};
use crate::view_ops::{GridFlag, ViewCommand};
use crate::{Action, GitExtApp};

/// An entry that is ticked while a setting of the grid is on.
fn toggle(
    ui: &mut Ui,
    app: &GitExtApp,
    text: &str,
    shortcut: Option<&str>,
    flag: GridFlag,
    actions: &mut Vec<Action>,
) {
    let mut prefs = app.grid_prefs;
    let on = *flag(&mut prefs);
    if menu_mark(ui, text, shortcut, Role::CheckBox, on, true).clicked() {
        actions.push(Action::View(ViewCommand::Toggle(flag)));
        ui.close();
    }
}

/// The entries of the branch and revision filters (GE's "Branches" group).
fn filter_entries(ui: &mut Ui, app: &GitExtApp, actions: &mut Vec<Action>) {
    let has_repo = app.repo.is_some();
    let filters = &app.filter.filters;
    let mode = filters.branch_mode();
    let entries = [
        (BranchMode::All, tr("Show all branches"), "Ctrl+Shift+A"),
        (
            BranchMode::Current,
            tr("Show current branch only"),
            "Ctrl+Shift+U",
        ),
        (
            BranchMode::Filtered,
            tr("Show filtered branches"),
            "Ctrl+Shift+T",
        ),
    ];
    let mut command = None;
    for (of, text, shortcut) in entries {
        let on = has_repo && of == mode;
        if menu_mark(ui, text, Some(shortcut), Role::RadioButton, on, has_repo).clicked() {
            command = Some(FilterCommand::Branches(of));
        }
    }
    let text = tr("Show reflog references");
    let on = has_repo && filters.reflog;
    let shortcut = Some("Ctrl+Shift+L");
    if menu_mark(ui, text, shortcut, Role::CheckBox, on, has_repo).clicked() {
        command = Some(FilterCommand::ToggleReflog);
    }
    let text = tr("Advanced filter...");
    let icon = Some(Icon::EditFilter);
    if menu_item(ui, icon, text, Some("Ctrl+I"), has_repo).clicked() {
        command = Some(FilterCommand::Dialog);
    }
    if let Some(command) = command {
        actions.push(Action::Filter(command));
        ui.close();
    }
}

pub(super) fn view_menu(ui: &mut Ui, app: &GitExtApp, actions: &mut Vec<Action>) {
    let has_repo = app.repo.is_some();
    filter_entries(ui, app, actions);
    menu_separator(ui);
    toggle(
        ui,
        app,
        tr("Draw non relatives gray"),
        None,
        |p| &mut p.draw_non_relatives_gray,
        actions,
    );
    let text = tr("Highlight selected branch (until refresh)");
    if menu_item(ui, None, text, Some("Ctrl+Shift+B"), has_repo).clicked() {
        actions.push(Action::View(ViewCommand::HighlightSelectedBranch));
        ui.close();
    }
    menu_separator(ui);
    let artificial: GridFlag = |p| &mut p.show_artificial_commits;
    toggle(
        ui,
        app,
        tr("Show artificial commits"),
        None,
        artificial,
        actions,
    );
    let stashes: GridFlag = |p| &mut p.show_stashes;
    toggle(ui, app, tr("Show stashes"), None, stashes, actions);
    menu_separator(ui);
    let remotes: GridFlag = |p| &mut p.show_remote_branches;
    let text = tr("Show remote branches");
    toggle(ui, app, text, Some("Ctrl+Shift+R"), remotes, actions);
    let tags: GridFlag = |p| &mut p.show_tags;
    toggle(ui, app, tr("Show tags"), Some("Ctrl+Alt+T"), tags, actions);
    menu_separator(ui);
    let author_date: GridFlag = |p| &mut p.show_author_date;
    toggle(ui, app, tr("Show author date"), None, author_date, actions);
    let relative: GridFlag = |p| &mut p.relative_date;
    toggle(ui, app, tr("Show relative date"), None, relative, actions);
    menu_separator(ui);
    let columns: [(&str, GridFlag); 6] = [
        (tr("Show revision graph column"), |p| {
            &mut p.show_graph_column
        }),
        (tr("Show author name column"), |p| &mut p.show_author_column),
        (tr("Show date column"), |p| &mut p.show_date_column),
        (tr("Show SHA-1 column"), |p| &mut p.show_id_column),
        (tr("Show build status icon"), |p| &mut p.show_build_icon),
        (tr("Show build status text"), |p| &mut p.show_build_text),
    ];
    for (text, flag) in columns {
        toggle(ui, app, text, None, flag, actions);
    }
    menu_separator(ui);
    for (sort, text) in [
        (SortOrder::AuthorDate, tr("Sort commits by author date")),
        (
            SortOrder::Topology,
            tr("Arrange commits by topo order (ancestor order)"),
        ),
    ] {
        let on = app.grid_prefs.sort == sort;
        if menu_mark(ui, text, None, Role::CheckBox, on, true).clicked() {
            actions.push(Action::View(ViewCommand::ToggleSort(sort)));
            ui.close();
        }
    }
    menu_separator(ui);
    // GE sets the theme in its settings dialog.
    let chosen = app.appearance.choice();
    for (choice, text) in [
        (ThemeChoice::System, tr("System theme")),
        (ThemeChoice::Light, tr("Light theme")),
        (ThemeChoice::Dark, tr("Dark theme")),
    ] {
        if menu_radio(ui, text, choice == chosen).clicked() {
            actions.push(Action::Theme(choice));
            ui.close();
        }
    }
}
