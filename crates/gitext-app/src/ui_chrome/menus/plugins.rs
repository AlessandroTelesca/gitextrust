//! The Plugins menu: the built-in plugins (`crate::plugins`), what the background fetch failed
//! with, and the settings of them all.

use egui::Ui;
use gitext_i18n::{tr, trf};
use gitext_ui::Icon;

use crate::bare;
use crate::plugins::{PLUGINS, PluginCommand, PluginId};
use crate::ui_chrome::menu_widgets::{menu_item, menu_separator};
use crate::{Action, GitExtApp};

/// As long as a failure is written in the menu; the whole of it is in its tooltip.
const SHOWN: usize = 60;

pub(super) fn plugins_menu(ui: &mut Ui, app: &GitExtApp, actions: &mut Vec<Action>) {
    let has_repo = app.repo.is_some();
    for plugin in &PLUGINS {
        let command = PluginCommand::Run(plugin.id);
        let why = plugin.unavailable(has_repo);
        let response = bare::menu_item(
            ui,
            Some(plugin.icon),
            tr(plugin.name),
            None,
            why.is_none(),
            command.needs_work_tree(),
        );
        if response.clicked() {
            actions.push(Action::Plugin(command));
        }
        if let Some(why) = why {
            response.on_hover_text(why);
        }
        if plugin.id == PluginId::BackgroundFetch
            && let Some(error) = app.plugins.fetch.error()
        {
            let mut shown: String = error.chars().take(SHOWN).collect();
            if shown != error {
                shown.push('…');
            }
            let text = trf("Last fetch failed: {0}", &[&shown]);
            menu_item(ui, Some(Icon::Warning), &text, None, false).on_hover_text(error);
        }
    }
    menu_separator(ui);
    if menu_item(
        ui,
        Some(Icon::Settings),
        tr("Plugins settings..."),
        None,
        true,
    )
    .clicked()
    {
        actions.push(Action::Plugin(PluginCommand::Settings(None)));
    }
}
