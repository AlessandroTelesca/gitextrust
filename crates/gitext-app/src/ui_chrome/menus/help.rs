//! The Help menu. The manual, the translations and the donations are Git Extensions' own; the
//! entries say so.

use egui::Ui;
use gitext_i18n::{tr, trf};
use gitext_ui::Icon;

use crate::Action;
use crate::desktop::open_url;
use crate::dialogs::{DONATE_URL, ISSUES_URL, TRANSLATE_URL};
use crate::ui_chrome::menu_widgets::{menu_item, menu_separator};
use crate::update::RELEASES_PAGE;

/// GE's `AppSettings.DocumentationBaseUrl`.
const MANUAL_URL: &str = "https://git-extensions-documentation.readthedocs.org/en/main/";
/// There is no changelog file and no release yet: the history of the program says what changed.
const CHANGELOG_URL: &str = "https://github.com/AlessandroTelesca/gitextrust/commits";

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
        tr("User manual"),
        tr("Git Extensions' online manual"),
        MANUAL_URL,
    );
    link(
        ui,
        Icon::Changelog,
        tr("Changelog"),
        tr("The commits of GitExtRust on GitHub"),
        CHANGELOG_URL,
    );
    menu_separator(ui);
    link(
        ui,
        Icon::Translate,
        tr("Translate Git Extensions"),
        tr("The translation page of Git Extensions"),
        TRANSLATE_URL,
    );
    menu_separator(ui);
    link(
        ui,
        Icon::DollarSign,
        tr("Donate to Git Extensions"),
        tr("Git Extensions' page for donations to its project"),
        DONATE_URL,
    );
    link(
        ui,
        Icon::BugReport,
        tr("Report an issue"),
        tr("The issues of GitExtRust on GitHub"),
        ISSUES_URL,
    );
    let text = tr("Check for updates");
    let response = menu_item(ui, Some(Icon::CheckForUpdates), text, None, true);
    let tip = trf(
        "Ask GitHub for the latest release of GitExtRust ({0})",
        &[&RELEASES_PAGE],
    );
    if response.on_hover_text(tip).clicked() {
        actions.push(Action::CheckForUpdates);
        ui.close();
    }
    if menu_item(ui, Some(Icon::Information), tr("About"), None, true).clicked() {
        actions.push(Action::About);
        ui.close();
    }
}
