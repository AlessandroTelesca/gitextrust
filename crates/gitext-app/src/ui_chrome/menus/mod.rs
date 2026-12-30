//! The menu bar. Each top-level menu has its own file next to this one: a new entry goes there.

use egui::containers::menu::MenuConfig;
use egui::{Rect, Ui, UiBuilder, Vec2, pos2, vec2};
use gitext_i18n::{tr, tr_in};
use gitext_ui::theme::metrics;

use super::menu_widgets::{bar_menu, bar_style, popup_style};
use crate::{Action, GitExtApp};

mod commands;
mod dashboard;
mod github;
mod help;
mod navigate;
mod plugins;
mod repository;
mod start;
mod tools;
mod view;

use commands::commands_menu;
use dashboard::dashboard_menu;
use github::github_menu;
use help::help_menu;
use navigate::navigate_menu;
use plugins::plugins_menu;
use repository::repository_menu;
pub(super) use start::favourites_menu;
use start::start_menu;
use tools::tools_menu;
use view::view_menu;

/// Gap above the top-level menu items inside the 27 px bar: `Menu#mainMenuStrip > MenuItem` has
/// `Margin="0,4"` (`CommandsDialogs/FormBrowse.axaml:80-84`).
const MENU_BAR_TOP_INSET: f32 = 4.0;
/// Horizontal padding of top-level menu items (`Padding="8,0"`, `FormBrowse.axaml:83`).
const MENU_HEADER_PADDING_X: f32 = 8.0;

/// The menu bar: Start, Dashboard, Repository, Navigate, View, Commands, GitHub, Plugins, Tools,
/// Help.
pub(crate) fn menu_bar(ui: &mut Ui, app: &mut GitExtApp, actions: &mut Vec<Action>) {
    let has_repo = app.repo.is_some();
    // The items are 19 px high and start 4 px below the top of the 27 px bar (`Margin="0,4"`).
    let bar = ui.max_rect();
    let items = Rect::from_min_size(
        pos2(bar.left(), bar.top() + MENU_BAR_TOP_INSET),
        vec2(bar.width(), metrics::MENU_ITEM_HEIGHT),
    );
    ui.scope_builder(UiBuilder::new().max_rect(items), |ui| {
        let spacing = ui.spacing_mut();
        spacing.interact_size.y = metrics::MENU_ITEM_HEIGHT;
        spacing.button_padding = vec2(MENU_HEADER_PADDING_X, 0.0);
        spacing.item_spacing = Vec2::ZERO;
        egui::MenuBar::new()
            .style(bar_style)
            .config(MenuConfig::new().style(popup_style))
            .ui(ui, |ui| {
                bar_menu(ui, tr_in("FormBrowse", "Start"), |ui| {
                    start_menu(ui, app, actions)
                });
                bar_menu(ui, tr("Dashboard"), |ui| dashboard_menu(ui, actions));
                bar_menu(ui, tr("Repository"), |ui| {
                    repository_menu(ui, has_repo, actions);
                });
                bar_menu(ui, tr("Navigate"), |ui| navigate_menu(ui, app, actions));
                bar_menu(ui, tr_in("FormBrowse", "View"), |ui| {
                    view_menu(ui, app, actions)
                });
                bar_menu(ui, tr("Commands"), |ui| commands_menu(ui, app, actions));
                bar_menu(ui, tr("GitHub"), |ui| github_menu(ui, app, actions));
                bar_menu(ui, tr("Plugins"), |ui| plugins_menu(ui, app, actions));
                bar_menu(ui, tr("Tools"), |ui| tools_menu(ui, app, actions));
                bar_menu(ui, tr("Help"), |ui| help_menu(ui, actions));
            });
    });
}
