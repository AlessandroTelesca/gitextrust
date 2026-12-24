//! The Help menu. The manual, the translations and the donations are Git Extensions' own; the
//! entries say so.

use egui::Ui;
use gitext_ui::Icon;

use crate::Action;
use crate::desktop::open_url;
use crate::dialogs::ISSUES_URL;
use crate::ui_chrome::menu_widgets::{menu_item, menu_separator};
use crate::update::RELEASES_PAGE;

/// GE's `AppSettings.DocumentationBaseUrl`.
const MANUAL_URL: &str = "https://git-extensions-documentation.readthedocs.org/en/main/";
/// There is no changelog file and no release yet: the history of the program says what changed.
const CHANGELOG_URL: &str = "https://github.com/AlessandroTelesca/gitextrust/commits";
const TRANSLATE_URL: &str = "https://github.com/gitextensions/gitextensions/wiki/Translations";
const DONATE_URL: &str = "https://opencollective.com/gitextensions";

/// An entry that opens `url` in the browser.
fn link(ui: &mut Ui, icon: Icon, text: &str, tooltip: &str, url: &str) {
    let response = menu_item(ui, Some(icon), text, None, true);
    if response.on_hover_text(tooltip).clicked() {
        open_url(ui.ctx(), url);
        ui.close();
    }
}

pub(super) fn help_menu(ui: &mut Ui, actions: &mut Vec<Action>) {
    link(
        ui,
        Icon::GotoManual,
        "User manual",
        "Git Extensions' online manual",
        MANUAL_URL,
    );
    link(
        ui,
        Icon::Changelog,
        "Changelog",
        "The commits of GitExtRust on GitHub",
        CHANGELOG_URL,
    );
    menu_separator(ui);
    link(
        ui,
        Icon::Translate,
        "Translate Git Extensions",
        "The translation page of Git Extensions",
        TRANSLATE_URL,
    );
    menu_separator(ui);
    link(
        ui,
        Icon::DollarSign,
        "Donate to Git Extensions",
        "Git Extensions' page for donations to its project",
        DONATE_URL,
    );
    link(
        ui,
        Icon::BugReport,
        "Report an issue",
        "The issues of GitExtRust on GitHub",
        ISSUES_URL,
    );
    let text = "Check for updates";
    let response = menu_item(ui, Some(Icon::CheckForUpdates), text, None, true);
    let tip = format!("Ask GitHub for the latest release of GitExtRust ({RELEASES_PAGE})");
    if response.on_hover_text(tip).clicked() {
        actions.push(Action::CheckForUpdates);
        ui.close();
    }
    if menu_item(ui, Some(Icon::Information), "About", None, true).clicked() {
        actions.push(Action::About);
        ui.close();
    }
}
