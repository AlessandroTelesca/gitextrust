//! Menu bar, toolbar, tab strip and the start page of the main window.
//!
//! Menu items and toolbar buttons follow `FormBrowse.axaml` and the `Menus/*ToolStripMenuItem.axaml`
//! files. Everything that needs later phases (stash, merge, ...) is shown but inert.
//!
//! Paths in comments are relative to `src/app/GitUI.Avalonia/` of the C# port.
//!
//! | File | Content |
//! | --- | --- |
//! | `menu_widgets.rs` | rows, separators, submenus, context menus and the style of dropdowns |
//! | `menus/mod.rs` | the menu bar |
//! | `menus/<menu>.rs` | the entries of one top-level menu |
//! | `toolbar/mod.rs` | the main toolbar, left to right |
//! | `toolbar/<button>.rs` | one button or group of the toolbar |
//! | `split_button.rs` | the split button of the toolbar and the filter strip |
//! | `filter_strip.rs` | the filter toolbar and its overflow drop-down |
//! | `main_area.rs` | left panel, revision grid and the split above the tabs |
//! | `tabs.rs` | the tab strip and the Commit / Diff / File tree pages |
//! | `dashboard.rs` | the start page |

use egui::{FontFamily, FontId};
use gitext_ui::theme::metrics;

mod dashboard;
mod filter_strip;
mod main_area;
mod menu_widgets;
mod menus;
mod split_button;
mod tabs;
mod toolbar;

pub(crate) use main_area::content;
pub(crate) use menu_widgets::{
    context_menu, disabled_submenu, menu_item, menu_separator, popup_style, restore_menu_focus,
    submenu,
};
pub(crate) use menus::menu_bar;
pub(crate) use split_button::{SPLIT_ARROW_WIDTH, paint_split_button};
pub(crate) use tabs::{join_tab, tab_strip};
pub(crate) use toolbar::toolbar;

fn ui_font() -> FontId {
    FontId::new(metrics::UI_FONT_SIZE, FontFamily::Proportional)
}

/// Tooltip of buttons that are shown but do nothing yet.
fn not_yet(name: &str) -> String {
    format!("{name} (not implemented yet)")
}

/// Open `url` in the default browser. egui's own `open_url` needs a feature that is not enabled,
/// so ask the desktop directly. Best effort: failures are ignored.
pub(crate) fn open_url(url: &'static str) {
    std::thread::spawn(move || {
        let _ = std::process::Command::new("xdg-open").arg(url).status();
    });
}
