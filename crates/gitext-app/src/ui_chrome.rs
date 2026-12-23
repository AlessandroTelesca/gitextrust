//! Menu bar, toolbar, tab strip and the start page of the main window.
//!
//! Menu items and toolbar buttons follow `FormBrowse.axaml` and the `Menus/*ToolStripMenuItem.axaml`
//! files. Everything that needs later phases (stash, merge, ...) is shown but inert.
//!
//! Paths in comments are relative to `src/app/GitUI.Avalonia/` of the C# port.

use std::path::PathBuf;
use std::time::Duration;

use egui::containers::menu::{
    MenuButton, MenuConfig, MenuState, SubMenu, SubMenuButton, menu_style,
};
use egui::{
    Align, Align2, Color32, Context, FontFamily, FontId, Frame, Id, LayerId, Layout, Margin, Panel,
    PanelState, Popup, Rect, Response, RichText, Role, Sense, Shape, Stroke, StrokeKind, Style, Ui,
    UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};
use gitext_ui::theme::{icon_tint, metrics, palette};
use gitext_ui::{Icon, icons, widgets};

use crate::artificial::{commit_button, is_artificial};
use crate::branch_menu;
use crate::branch_ops::BranchCommand;
use crate::browse::Tab;
use crate::config::{PullAction, ThemeChoice};
use crate::operation_notice;
use crate::ops::{self, OpCommand};
use crate::rebase_dialog;
use crate::remote_ops::RemoteCommand;
use crate::remotes_menu;
use crate::repo::{LoadState, RepoView, Tracking};
use crate::worktree_menu;
use crate::{APP_TITLE, Action, GitExtApp, commit_info, diff_tab, grid, left_panel, tree_tab};
use crate::{stash_menu, tag_menu};

// ---------------------------------------------------------------------------------------------
// Metrics and colours that are local to the chrome
// ---------------------------------------------------------------------------------------------

/// Gap above the top-level menu items inside the 27 px bar: `Menu#mainMenuStrip > MenuItem` has
/// `Margin="0,4"` (`CommandsDialogs/FormBrowse.axaml:80-84`).
const MENU_BAR_TOP_INSET: f32 = 4.0;
/// Horizontal padding of top-level menu items (`Padding="8,0"`, `FormBrowse.axaml:83`).
const MENU_HEADER_PADDING_X: f32 = 8.0;
/// Height of a dropdown row (`MenuItem` `Height=22`, `Styles/GitExtensionsVisualParity.axaml:2058`).
const MENU_ROW_HEIGHT: f32 = 22.0;
/// X of the icon inside a row (the 24 px image column).
const MENU_ICON_X: f32 = 5.0;
/// X of the caption: the image/check gutter (`NativeMenuSeparatorChrome Margin="28,0,1,0"`,
/// `GitExtensionsVisualParity.axaml:2219` starts the separator where the caption starts).
const MENU_TEXT_X: f32 = 28.0;
/// Space between caption and shortcut / right margin after the shortcut:
/// `MenuInputGestureTextMargin` = `7,0,10,0` (`GitExtensionsVisualParity.axaml:238`).
const MENU_GESTURE_GAP: f32 = 7.0;
const MENU_GESTURE_RIGHT: f32 = 10.0;
/// Room for the submenu arrow: 10 px arrow plus 8 px right padding (`:2147-2151`).
const MENU_ARROW_SPACE: f32 = 18.0;
/// Minimum width of a dropdown.
const MENU_MIN_WIDTH: f32 = 180.0;
/// Height of a dropdown separator (`Separator Height=6`, `:2227`).
const MENU_SEPARATOR_HEIGHT: f32 = 6.0;
/// Width of the drop-down part of a toolbar split button.
pub(crate) const SPLIT_ARROW_WIDTH: f32 = 9.0;
/// Height of the combo/text boxes of the filter strip (`ItemHeight="23"`, `FilterToolBar.axaml`).
const FILTER_BOX_HEIGHT: f32 = 23.0;
/// Width of the filter combo boxes (`Width="100"`, `FilterToolBar.axaml:79,114`).
const FILTER_BOX_WIDTH: f32 = 100.0;

/// Height of the tab headers: 29 px tall with a `-2` bottom margin
/// (`GitExtensionsVisualParity.axaml:1340-1342`, `1411-1417`), so 27 px of the strip.
const TAB_STRIP_HEIGHT: f32 = 27.0;
/// `TabItem` template: `Padding="7,5"`, 1 px border left/top/right, `Margin="0,2,0,0"` (`:1411-1417`).
const TAB_PADDING_X: f32 = 7.0;
const TAB_PADDING_Y: f32 = 5.0;
/// The selected tab is `Margin="-2,0,-2,0" Padding="9,5"`: 2 px wider each side and 2 px higher
/// (`:1431-1436`).
const TAB_SELECTED_OVERSHOOT: f32 = 2.0;

/// The default grid share of the right column: `RowDefinitions="211,6,*"` of `RightSplitContainer`
/// (`FormBrowse.axaml:~3123`) over the 509 px the column has in the default window
/// (573 - menu 27 - toolbar 25 - 2 x 6 margin). The panel's outer size includes the 6 px gap below.
const DEFAULT_SPLIT_FRACTION: f32 = (metrics::REVISION_GRID_HEIGHT + metrics::CONTENT_MARGIN)
    / (metrics::BROWSE_WINDOW_SIZE.1
        - metrics::MENU_BAR_HEIGHT
        - metrics::TOOLBAR_HEIGHT
        - 2.0 * metrics::CONTENT_MARGIN);
/// Panes never get smaller than this when the split is derived from a fraction.
const MIN_SPLIT_PANE: f32 = 60.0;
const GRID_PANEL: &str = "revision_grid";

/// Fixed width of the left strip (`ColumnDefinitions="7.142857*,213,85.71428*,7.142857*"`).
const DASH_STRIP_WIDTH: f32 = 213.0;
const DASH_LOGO_HEIGHT: f32 = 68.0;
/// `pnlHeader Height="73"` and the search box column (`ColumnDefinitions="445"`).
const DASH_LIST_HEADER_HEIGHT: f32 = 73.0;
const DASH_SEARCH_WIDTH: f32 = 445.0;
/// Text inset of the native search input of the Dashboard; it has square corners and no hover
/// state (`GitExtensionsVisualParity.axaml:167-230`).
const DASH_SEARCH_INSET: i8 = 2;
/// Left inset of the icon in a recent repository row.
const RECENT_ICON_INSET: f32 = 8.0;
/// Height of the Contribute block: 20 top padding, caption, four links of 22 + 8, 30 bottom padding.
const DASH_CONTRIBUTE_HEIGHT: f32 = 20.0 + 24.0 + 4.0 * 30.0 + 30.0;
const DASH_REPO_URL: &str = "https://github.com/AlessandroTelesca/gitextrust";
const DASH_ISSUES_URL: &str = "https://github.com/AlessandroTelesca/gitextrust/issues";

fn ui_font() -> FontId {
    FontId::new(metrics::UI_FONT_SIZE, FontFamily::Proportional)
}

/// Tooltip of buttons that are shown but do nothing yet.
fn not_yet(name: &str) -> String {
    format!("{name} (not implemented yet)")
}

/// Open `url` in the default browser. egui's own `open_url` needs a feature that is not enabled,
/// so ask the desktop directly. Best effort: failures are ignored.
fn open_url(url: &'static str) {
    std::thread::spawn(move || {
        let _ = std::process::Command::new("xdg-open").arg(url).status();
    });
}

// ---------------------------------------------------------------------------------------------
// Dropdown menus
// ---------------------------------------------------------------------------------------------

/// Style of the buttons in the menu bar: no frame of their own, the header paints its own
/// hover/open look (see [`bar_menu`]).
fn bar_style(style: &mut Style) {
    let w = &mut style.visuals.widgets;
    for v in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        v.bg_fill = Color32::TRANSPARENT;
        v.weak_bg_fill = Color32::TRANSPARENT;
        v.bg_stroke = Stroke::NONE;
        v.expansion = 0.0;
    }
}

/// Style inside dropdowns: rows are flush (no spacing), the frame only keeps a 2 px top/bottom
/// padding, the border is the 1 px `#808080` window stroke.
pub(crate) fn popup_style(style: &mut Style) {
    menu_style(style);
    // `GitExtensionsMenuRenderedBackgroundBrush` (#FDFDFD), not the white window fill.
    style.visuals.window_fill = palette().menu_popup_bg;
    style.spacing.item_spacing = Vec2::ZERO;
    style.spacing.menu_margin = Margin {
        left: 0,
        right: 0,
        top: 2,
        bottom: 2,
    };
}

/// The shape behind a top-level header: hover = `#B3D7F2` with a `#0078D4` border, open = the
/// light gradient with a `#808080` border (`GitExtensionsNativeMenu*Brush`).
fn header_shape(rect: Rect, open: bool) -> Shape {
    let p = palette();
    if open {
        let mut mesh = egui::Mesh::default();
        let uv = egui::epaint::WHITE_UV;
        for (pos, color) in [
            (rect.left_top(), p.menu_open_top),
            (rect.right_top(), p.menu_open_top),
            (rect.right_bottom(), p.menu_open_bottom),
            (rect.left_bottom(), p.menu_open_bottom),
        ] {
            mesh.vertices.push(egui::epaint::Vertex { pos, uv, color });
        }
        mesh.indices.extend([0, 1, 2, 0, 2, 3]);
        Shape::Vec(vec![
            Shape::mesh(mesh),
            Shape::rect_stroke(
                rect,
                0.0,
                Stroke::new(1.0, p.menu_open_border),
                StrokeKind::Inside,
            ),
        ])
    } else {
        Shape::Vec(vec![
            Shape::rect_filled(rect, 0.0, p.menu_selected_bg),
            Shape::rect_stroke(
                rect,
                0.0,
                Stroke::new(1.0, p.menu_selected_border),
                StrokeKind::Inside,
            ),
        ])
    }
}

/// A right-click menu in the look of the dropdowns.
///
/// Clicking an entry (or Escape) takes the keyboard from the list whose menu it is, and egui does
/// not give it back, so that list is remembered while the menu is open and
/// [`restore_menu_focus`] focuses it again.
pub(crate) fn context_menu(response: &Response, content: impl FnOnce(&mut Ui)) {
    let ctx = &response.ctx;
    let popup = Popup::default_response_id(response);
    let shown = Popup::context_menu(response)
        .style(popup_style)
        .show(content);
    if shown.is_none() {
        return;
    }
    let key = menu_focus_key(ctx);
    if Popup::is_id_open(ctx, popup) {
        // Not a widget of the menu itself, which its arrow keys can focus.
        let focus = ctx.memory(|m| m.focused()).filter(|&id| {
            ctx.read_response(id)
                .is_some_and(|r| r.layer_id == response.layer_id)
        });
        if let Some(focus) = focus {
            let saved = MenuFocus {
                popup,
                focus,
                layer: response.layer_id,
                passes_after_close: None,
            };
            ctx.data_mut(|d| d.insert_temp(key, saved));
        }
    } else if let Some(mut saved) = ctx.data(|d| d.get_temp::<MenuFocus>(key))
        && saved.popup == popup
    {
        // A dialog that the pick opens is first drawn in the next pass, and counts as modal in
        // the one after that.
        saved.passes_after_close = Some(2);
        ctx.data_mut(|d| d.insert_temp(key, saved));
        ctx.request_repaint();
    }
}

/// Who had the keyboard under the context menu of a window.
#[derive(Clone, Copy)]
struct MenuFocus {
    popup: Id,
    focus: Id,
    layer: LayerId,
    /// `None` while the menu is open, then the passes left before the keyboard is handed back.
    passes_after_close: Option<u8>,
}

fn menu_focus_key(ctx: &Context) -> Id {
    Id::unique(("menu_focus", ctx.viewport_id()))
}

/// Run at the end of every pass: after a context menu has closed, give the keyboard back to the
/// list it belonged to. A dialog the pick opened comes first; the list gets the keyboard when the
/// dialog is gone. Whatever else took the keyboard by then keeps it.
pub(crate) fn restore_menu_focus(ctx: &Context) {
    let key = menu_focus_key(ctx);
    let Some(mut saved) = ctx.data(|d| d.get_temp::<MenuFocus>(key)) else {
        return;
    };
    let Some(passes) = saved.passes_after_close else {
        return;
    };
    if passes > 0 {
        saved.passes_after_close = Some(passes - 1);
        ctx.data_mut(|d| d.insert_temp(key, saved));
        ctx.request_repaint();
        return;
    }
    if !ctx.memory(|m| m.allows_interaction(saved.layer)) {
        // Under a modal dialog. Look again: closing it need not cause the pass that would notice.
        ctx.request_repaint_after(Duration::from_millis(100));
        return;
    }
    ctx.data_mut(|d| d.remove::<MenuFocus>(key));
    if ctx.memory(|m| m.focused()).is_none() {
        ctx.memory_mut(|m| m.request_focus(saved.focus));
        ctx.request_repaint();
    }
}

/// A top-level menu: a 19 px high header with 8 px side padding and a dropdown.
fn bar_menu<R>(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui) -> R) {
    let backdrop = ui.painter().add(Shape::Noop);
    // A menu higher than what is below the bar scrolls: moved up it would cover the bar.
    let below = ui.ctx().content_rect().bottom() - ui.max_rect().bottom() - 6.0;
    let (response, popup) = MenuButton::new(title).ui(ui, |ui| {
        let area = egui::ScrollArea::vertical().max_height(below);
        widgets::scroll_area(ui, area, content).inner
    });
    let open = popup.is_some();
    if open || response.hovered() {
        ui.painter()
            .set(backdrop, header_shape(response.rect, open));
    }
}

/// One dropdown row: a 24 px image column (with the 16 px `icon` if any), the caption, an optional
/// right-aligned `shortcut`, and for submenus an arrow. `hot` forces the hover look (open submenu).
fn menu_row(
    ui: &mut Ui,
    icon: Option<Icon>,
    text: &str,
    shortcut: Option<&str>,
    enabled: bool,
    arrow: bool,
    hot: bool,
) -> Response {
    let p = palette();
    let font = ui_font();
    let caption = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER);
    let gesture = shortcut.map(|s| {
        ui.painter()
            .layout_no_wrap(s.to_owned(), font, Color32::PLACEHOLDER)
    });
    let mut width = MENU_TEXT_X + caption.size().x.ceil();
    if let Some(g) = &gesture {
        width += MENU_GESTURE_GAP + g.size().x.ceil() + MENU_GESTURE_RIGHT;
    } else {
        width += MENU_GESTURE_RIGHT;
    }
    if arrow {
        width += MENU_ARROW_SPACE;
    }
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    // Allocate the content's width, which is what sizes the dropdown, but paint across the
    // justified response rect: highlight, shortcut and arrow belong to the dropdown's right edge.
    let response = ui.allocate_response(vec2(width.max(MENU_MIN_WIDTH), MENU_ROW_HEIGHT), sense);
    let rect = response.rect;
    response.widget_info(|| WidgetInfo::labeled(Role::MenuItem, enabled, text));
    // A menu higher than the window scrolls to what the arrow keys highlight.
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if enabled && (hot || response.hovered() || response.has_focus()) {
            // The selection is inset by `Margin="2,0,1,0"` (GitExtensionsVisualParity.axaml:2084-2086).
            let sel = Rect::from_min_max(rect.min + vec2(2.0, 0.0), rect.max - vec2(1.0, 0.0));
            painter.rect_filled(sel, 0.0, p.menu_selected_bg);
            painter.rect_stroke(
                sel,
                0.0,
                Stroke::new(1.0, p.menu_selected_border),
                StrokeKind::Inside,
            );
        }
        let color = if enabled {
            p.text
        } else {
            p.button_disabled_text
        };
        if let Some(icon) = icon {
            let icon_rect = Rect::from_min_size(
                pos2(
                    rect.left() + MENU_ICON_X,
                    (rect.center().y - metrics::ICON_SIZE / 2.0).round(),
                ),
                Vec2::splat(metrics::ICON_SIZE),
            );
            painter.image(
                icons::texture(ui.ctx(), icon).id(),
                icon_rect,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                icon_tint(enabled),
            );
        }
        let caption_pos = pos2(
            rect.left() + MENU_TEXT_X,
            (rect.center().y - caption.size().y / 2.0).round(),
        );
        painter.galley(caption_pos, caption, color);
        if let Some(g) = gesture {
            let mut right = rect.right() - MENU_GESTURE_RIGHT;
            if arrow {
                right -= MENU_ARROW_SPACE;
            }
            painter.galley(
                pos2(
                    right - g.size().x,
                    (rect.center().y - g.size().y / 2.0).round(),
                ),
                g,
                color,
            );
        }
        if arrow {
            let arrow_rect = Rect::from_center_size(
                pos2(rect.right() - 13.0, rect.center().y),
                vec2(10.0, 12.0),
            );
            painter.add(SubMenuButton::arrow_shape(arrow_rect, color));
        }
    }
    response
}

/// A dropdown item: `menu_item(ui, Some(Icon::Refresh), "Refresh", Some("F5"), true)`.
pub(crate) fn menu_item(
    ui: &mut Ui,
    icon: Option<Icon>,
    text: &str,
    shortcut: Option<&str>,
    enabled: bool,
) -> Response {
    menu_row(ui, icon, text, shortcut, enabled, false, false)
}

/// A dropdown separator: a 1 px `#BDBDBD` line from the caption column to 1 px short of the right
/// edge (`Margin="28,0,1,0"`).
pub(crate) fn menu_separator(ui: &mut Ui) {
    // Allocate next to no width, or the separator would size the dropdown instead of its widest
    // row. The line is painted beyond that rect, up to the dropdown's edge: egui measures a
    // dropdown in an invisible first pass, so `max_rect` is the measured width once it shows.
    let (rect, _) = ui.allocate_exact_size(vec2(1.0, MENU_SEPARATOR_HEIGHT), Sense::hover());
    if ui.is_rect_visible(rect) {
        let y = rect.center().y.floor() + 0.5;
        ui.painter().line_segment(
            [
                pos2(rect.left() + MENU_TEXT_X, y),
                pos2(ui.max_rect().right() - 1.0, y),
            ],
            Stroke::new(1.0, palette().toolbar_separator),
        );
    }
}

/// A row that opens a submenu on hover.
pub(crate) fn submenu<R>(
    ui: &mut Ui,
    icon: Option<Icon>,
    text: &str,
    content: impl FnOnce(&mut Ui) -> R,
) {
    let id = ui.next_auto_id();
    let open = MenuState::from_ui(ui, |state, _| {
        state.open_item == Some(SubMenu::id_from_widget_id(id))
    });
    let response = menu_row(ui, icon, text, None, true, true, open);
    SubMenu::new().show(ui, &response, content);
}

/// A submenu row whose submenu has nothing to offer.
pub(crate) fn disabled_submenu(ui: &mut Ui, icon: Option<Icon>, text: &str) {
    menu_row(ui, icon, text, None, false, true, false);
}

/// One entry of a stub menu: icon, caption. `SEP` is a separator.
type Entry = (Option<Icon>, &'static str);
const SEP: Entry = (None, "");

/// Entries that need later phases: shown with their GE icon, inert and greyed.
fn stub_entries(ui: &mut Ui, entries: &[Entry]) {
    for &(icon, text) in entries {
        if text.is_empty() {
            menu_separator(ui);
        } else {
            menu_item(ui, icon, text, None, false);
        }
    }
}

/// The menu bar: Start, Dashboard, Repository, Commands, Plugins, Tools, Help.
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
                bar_menu(ui, "Start", |ui| start_menu(ui, app, actions));
                bar_menu(ui, "Dashboard", |ui| {
                    stub_entries(ui, &[(Some(Icon::Refresh), "Refresh")]);
                });
                bar_menu(ui, "Repository", |ui| {
                    repository_menu(ui, has_repo, actions);
                });
                bar_menu(ui, "View", |ui| view_menu(ui, app, actions));
                bar_menu(ui, "Commands", |ui| commands_menu(ui, app, actions));
                bar_menu(ui, "Plugins", |ui| {
                    stub_entries(ui, &[(Some(Icon::Settings), "Plugins settings...")]);
                });
                bar_menu(ui, "Tools", |ui| tools_menu(ui, actions));
                bar_menu(ui, "Help", |ui| help_menu(ui, actions));
            });
    });
}

fn tools_menu(ui: &mut Ui, actions: &mut Vec<Action>) {
    stub_entries(
        ui,
        &[
            (Some(Icon::Console), "Git bash"),
            (None, "Git GUI"),
            (None, "GitK"),
            SEP,
            (None, "Git command log"),
            SEP,
        ],
    );
    let icon = Some(Icon::Settings);
    if menu_item(ui, icon, "Settings...", Some("Ctrl+,"), true).clicked() {
        actions.push(Action::Settings);
        ui.close();
    }
}

fn start_menu(ui: &mut Ui, app: &GitExtApp, actions: &mut Vec<Action>) {
    // `StartToolStripMenuItem.axaml`: Create, Open, Favorite, Recent, -, Clone, -, Exit.
    menu_item(ui, None, "Create new repository...", None, false);
    if menu_item(ui, Some(Icon::OpenRepo), "Open...", Some("Ctrl+O"), true).clicked() {
        actions.push(Action::OpenDialog);
        ui.close();
    }
    menu_row(
        ui,
        Some(Icon::Star),
        "Favorite repositories",
        None,
        false,
        true,
        false,
    );
    submenu(ui, Some(Icon::RecentRepos), "Recent repositories", |ui| {
        if app.recent.paths().is_empty() {
            menu_item(ui, None, "(none)", None, false);
        }
        for path in app.recent.paths() {
            if menu_item(ui, None, &path.display().to_string(), None, true).clicked() {
                actions.push(Action::OpenPath(path.clone()));
                ui.close();
            }
        }
        if !app.recent.paths().is_empty() {
            menu_separator(ui);
            if menu_item(ui, None, "Clear list", None, true).clicked() {
                actions.push(Action::ClearRecent);
                ui.close();
            }
        }
    });
    menu_separator(ui);
    if menu_item(
        ui,
        Some(Icon::CloneRepoGit),
        "Clone repository...",
        None,
        true,
    )
    .clicked()
    {
        actions.push(Action::Clone);
        ui.close();
    }
    menu_separator(ui);
    if menu_item(ui, None, "Exit", Some("Ctrl+Q"), true).clicked() {
        actions.push(Action::Exit);
        ui.close();
    }
}

fn repository_menu(ui: &mut Ui, has_repo: bool, actions: &mut Vec<Action>) {
    if menu_item(ui, Some(Icon::Refresh), "Refresh", Some("F5"), has_repo).clicked() {
        actions.push(Action::Refresh);
        ui.close();
    }
    menu_item(
        ui,
        Some(Icon::FileExplorer),
        "File Explorer",
        Some("Ctrl+Shift+O"),
        false,
    );
    stub_entries(ui, &[SEP]);
    remotes_menu::repository_item(ui, has_repo, actions);
    stub_entries(
        ui,
        &[
            SEP,
            (Some(Icon::Submodules), "Manage submodules..."),
            (None, "Update all submodules"),
            (None, "Synchronize all submodules"),
            SEP,
        ],
    );
    worktree_menu::repository_item(ui, has_repo, actions);
    stub_entries(
        ui,
        &[
            SEP,
            (None, "Edit .gitignore"),
            (None, "Edit .git/info/exclude"),
            (None, "Edit .gitattributes"),
            (None, "Edit .mailmap"),
            (None, "Sparse Working Copy"),
            SEP,
        ],
    );
    menu_row(ui, None, "Git maintenance", None, false, true, false);
    stub_entries(ui, &[(Some(Icon::Settings), "Repository settings...")]);
    menu_separator(ui);
    if menu_item(ui, None, "Close (go to Dashboard)", None, has_repo).clicked() {
        actions.push(Action::CloseRepo);
        ui.close();
    }
}

/// GE's View menu, so far only with the theme (which GE sets in its settings dialog).
fn view_menu(ui: &mut Ui, app: &GitExtApp, actions: &mut Vec<Action>) {
    let chosen = app.appearance.choice();
    for (choice, text) in [
        (ThemeChoice::System, "System theme"),
        (ThemeChoice::Light, "Light theme"),
        (ThemeChoice::Dark, "Dark theme"),
    ] {
        if menu_radio(ui, text, choice == chosen).clicked() {
            actions.push(Action::Theme(choice));
            ui.close();
        }
    }
}

/// A dropdown item of a choice: the chosen one has a dot in the image column.
fn menu_radio(ui: &mut Ui, text: &str, selected: bool) -> Response {
    let response = menu_item(ui, None, text, None, true);
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, selected, text));
    if selected && ui.is_rect_visible(response.rect) {
        let center = pos2(
            response.rect.left() + MENU_ICON_X + metrics::ICON_SIZE / 2.0,
            response.rect.center().y,
        );
        ui.painter().circle_filled(center, 3.0, palette().text);
    }
    response
}

fn commands_menu(ui: &mut Ui, app: &GitExtApp, actions: &mut Vec<Action>) {
    let has_repo = app.repo.is_some();
    // The artificial rows cannot be branched from or checked out.
    let selected = app.repo.as_ref().and_then(|r| r.selected);
    let selected = selected.filter(|&id| !is_artificial(id));
    let current = app
        .repo
        .as_ref()
        .and_then(|r| r.refs.as_ref()?.head.branch_short_name().map(str::to_owned));
    let commit = menu_item(
        ui,
        Some(Icon::CommitClean),
        "Commit...",
        Some("Ctrl+Space"),
        has_repo,
    );
    if commit.clicked() {
        actions.push(Action::OpenCommit);
        ui.close();
    }
    menu_item(ui, None, "Undo last commit...", None, false);
    let pull = menu_item(
        ui,
        Some(Icon::Pull),
        "Pull/Fetch...",
        Some("Ctrl+Down"),
        has_repo,
    );
    if pull.clicked() {
        actions.push(Action::Remote(RemoteCommand::PullDialog));
        ui.close();
    }
    let push = menu_item(ui, Some(Icon::Push), "Push...", Some("Ctrl+Up"), has_repo);
    if push.clicked() {
        // As GE: with Shift, push at once.
        let now = ui.input(|i| i.modifiers.shift);
        actions.push(Action::Remote(RemoteCommand::Push { now }));
        ui.close();
    }
    stub_entries(ui, &[SEP]);
    stash_menu::commands_item(ui, has_repo, actions);
    stub_entries(
        ui,
        &[
            (None, "Reset changes..."),
            (None, "Clean working directory..."),
            SEP,
        ],
    );
    let mut branch = |ui: &mut Ui, icon, text, shortcut, command: Option<BranchCommand>| {
        let enabled = has_repo && command.is_some();
        if menu_item(ui, icon, text, shortcut, enabled).clicked()
            && let Some(command) = command
        {
            actions.push(Action::Branch(command));
            ui.close();
        }
    };
    branch(
        ui,
        Some(Icon::BranchCreate),
        "Create branch...",
        Some("Ctrl+B"),
        Some(BranchCommand::Create { start: selected }),
    );
    branch(
        ui,
        Some(Icon::BranchDelete),
        "Delete branch...",
        None,
        Some(BranchCommand::Delete { names: Vec::new() }),
    );
    branch(
        ui,
        Some(Icon::Renamed),
        "Rename branch...",
        None,
        current.map(|name| BranchCommand::Rename { name }),
    );
    branch(
        ui,
        Some(Icon::BranchCheckout),
        "Checkout branch...",
        Some("Ctrl+."),
        Some(BranchCommand::Checkout {
            branch: None,
            remote: false,
        }),
    );
    // `branch` holds `actions`: the operation entries are added at the end.
    let mut picked = Vec::new();
    let merge = has_repo.then_some(OpCommand::Merge { branch: None });
    ops::menu_entry(
        ui,
        Some(Icon::Merge),
        "Merge branches...",
        Some("Ctrl+M"),
        &mut picked,
        merge,
    );
    let rebase = has_repo.then(|| rebase_dialog::dialog_for(selected));
    let (text, keys) = ("Rebase...", Some("Ctrl+Shift+E"));
    ops::menu_entry(ui, Some(Icon::Rebase), text, keys, &mut picked, rebase);
    let resolve = has_repo.then_some(OpCommand::ResolveConflicts);
    let text = "Solve merge conflicts...";
    ops::menu_entry(ui, Some(Icon::SolveMerge), text, None, &mut picked, resolve);
    stub_entries(ui, &[SEP]);
    tag_menu::commands_items(ui, has_repo, selected, &mut picked);
    stub_entries(ui, &[SEP]);
    let pick = selected.map(|commit| OpCommand::CherryPick { commit });
    let text = "Cherry pick...";
    ops::menu_entry(ui, Some(Icon::CherryPick), text, None, &mut picked, pick);
    stub_entries(ui, &[(None, "Archive revision...")]);
    branch(
        ui,
        None,
        "Checkout revision...",
        None,
        Some(BranchCommand::CheckoutRevision { rev: selected }),
    );
    stub_entries(
        ui,
        &[
            (None, "Bisect..."),
            (None, "Show reflog..."),
            SEP,
            (None, "Format patch..."),
            (None, "Apply patch..."),
            (None, "View patch file..."),
        ],
    );
    actions.append(&mut picked);
}

fn help_menu(ui: &mut Ui, actions: &mut Vec<Action>) {
    stub_entries(
        ui,
        &[
            (None, "User manual"),
            (None, "Changelog"),
            SEP,
            (None, "Translate"),
            SEP,
            (None, "Donate"),
            (None, "Report an issue"),
            (None, "Check for updates"),
        ],
    );
    if menu_item(ui, Some(Icon::Information), "About", None, true).clicked() {
        actions.push(Action::About);
        ui.close();
    }
}

// ---------------------------------------------------------------------------------------------
// Toolbar
// ---------------------------------------------------------------------------------------------

/// A toolbar split button (`IconSplitButton`): icon, optional caption and a drop-down part.
/// Icon-only ones are 32 px wide ([`metrics::TOOLBAR_SPLIT_BUTTON_WIDTH`]).
fn split_button(ui: &mut Ui, icon: Icon, text: Option<&str>, tooltip: &str) -> Response {
    let enabled = ui.is_enabled();
    let galley = text.map(|t| {
        ui.painter()
            .layout_no_wrap(t.to_owned(), ui_font(), Color32::PLACEHOLDER)
    });
    // Same geometry as `widgets::toolbar_button_text`: 3 px padding, 16 px icon, 3 px gap, 4 px
    // trailing padding; then the drop-down part.
    let width = match &galley {
        Some(g) => 3.0 + metrics::ICON_SIZE + 3.0 + g.size().x.ceil() + 4.0 + SPLIT_ARROW_WIDTH,
        None => metrics::TOOLBAR_SPLIT_BUTTON_WIDTH,
    };
    let (slot, response) =
        ui.allocate_exact_size(vec2(width, metrics::TOOLBAR_HEIGHT), Sense::click());
    let rect = Rect::from_min_size(
        slot.min + vec2(0.0, 1.0),
        vec2(width, metrics::TOOLBAR_BUTTON_HEIGHT),
    );
    let response = response.on_hover_text(tooltip);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, text.unwrap_or(tooltip)));
    paint_split_button(ui, rect, icon, galley, &response);
    response
}

/// Draw a split button into `rect`; `response` says whether it is hovered or pressed.
pub(crate) fn paint_split_button(
    ui: &Ui,
    rect: Rect,
    icon: Icon,
    galley: Option<std::sync::Arc<egui::Galley>>,
    response: &Response,
) {
    let p = palette();
    let enabled = ui.is_enabled();
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let pressed = response.is_pointer_button_down_on();
        let hot = enabled && (pressed || response.hovered() || response.has_focus());
        if hot {
            painter.rect_filled(
                rect,
                0.0,
                if pressed {
                    p.toolbar_pressed_bg
                } else {
                    p.toolbar_hover_bg
                },
            );
            painter.rect_stroke(
                rect,
                0.0,
                Stroke::new(1.0, p.toolbar_hover_border),
                StrokeKind::Inside,
            );
            let x = (rect.right() - SPLIT_ARROW_WIDTH).floor() + 0.5;
            painter.line_segment(
                [pos2(x, rect.top() + 1.0), pos2(x, rect.bottom() - 1.0)],
                Stroke::new(1.0, p.toolbar_hover_border),
            );
        }
        let color = if enabled {
            p.text
        } else {
            p.button_disabled_text
        };
        let icon_rect = Rect::from_min_size(
            pos2(
                (rect.left() + if galley.is_some() { 3.0 } else { 3.5 }).round(),
                (rect.center().y - metrics::ICON_SIZE / 2.0).round(),
            ),
            Vec2::splat(metrics::ICON_SIZE),
        );
        painter.image(
            icons::texture(ui.ctx(), icon).id(),
            icon_rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            icon_tint(enabled),
        );
        if let Some(galley) = galley {
            painter.galley(
                pos2(
                    icon_rect.right() + 3.0,
                    (rect.center().y - galley.size().y / 2.0).round(),
                ),
                galley,
                color,
            );
        }
        let c = pos2(
            rect.right() - SPLIT_ARROW_WIDTH / 2.0 - 0.5,
            rect.center().y,
        );
        painter.add(Shape::convex_polygon(
            vec![
                pos2(c.x - 2.5, c.y - 1.5),
                pos2(c.x + 2.5, c.y - 1.5),
                pos2(c.x, c.y + 1.5),
            ],
            color,
            Stroke::NONE,
        ));
    }
}

/// The icon and tooltip of the Pull button for its default action (`RefreshDefaultPullAction`).
fn pull_button_look(action: PullAction) -> (Icon, &'static str) {
    match action {
        PullAction::OpenDialog => (Icon::Pull, "Open pull dialog (F8)"),
        PullAction::Merge => (Icon::PullMerge, "Pull - merge (F8)"),
        PullAction::Rebase => (Icon::PullRebase, "Pull - rebase (F8)"),
        PullAction::Fetch => (Icon::Fetch, "Fetch (F8)"),
        PullAction::FetchAll => (Icon::FetchAll, "Fetch all (F8)"),
        PullAction::FetchPruneAll => (Icon::FetchAll, "Fetch and prune all (F8)"),
    }
}

/// The entries of the Pull button's drop-down; `None` is the pull dialog.
const PULL_ENTRIES: [(PullAction, &str); 6] = [
    (PullAction::OpenDialog, "Open pull dialog..."),
    (PullAction::Merge, "Pull - merge"),
    (PullAction::Rebase, "Pull - rebase"),
    (PullAction::Fetch, "Fetch"),
    (PullAction::FetchAll, "Fetch all"),
    (PullAction::FetchPruneAll, "Fetch and prune all"),
];

/// GE's Pull split button: the button runs the default action, the arrow opens the choices.
fn pull_button(ui: &mut Ui, default: PullAction, one_remote: bool, actions: &mut Vec<Action>) {
    let enabled = ui.is_enabled();
    let (icon, tooltip) = pull_button_look(default);
    let width = metrics::TOOLBAR_SPLIT_BUTTON_WIDTH;
    let (slot, _) = ui.allocate_exact_size(vec2(width, metrics::TOOLBAR_HEIGHT), Sense::hover());
    let rect = Rect::from_min_size(
        slot.min + vec2(0.0, 1.0),
        vec2(width, metrics::TOOLBAR_BUTTON_HEIGHT),
    );
    let (main_rect, arrow_rect) = rect.split_left_right_at_x(rect.right() - SPLIT_ARROW_WIDTH);
    let id = ui.scope_id().with("pull_button");
    let main = ui
        .interact(main_rect, id, Sense::click())
        .on_hover_text(tooltip);
    main.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, tooltip));
    let arrow = ui
        .interact(arrow_rect, id.with("arrow"), Sense::click())
        .on_hover_text("Pull options");
    arrow.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, "Pull options"));
    let shown = if arrow.hovered() || arrow.is_pointer_button_down_on() {
        &arrow
    } else {
        &main
    };
    paint_split_button(ui, rect, icon, None, shown);
    if main.clicked() {
        actions.push(Action::Remote(RemoteCommand::PullDefault));
    }
    // With a single remote "Fetch all" is the same as "Fetch" (`UpdateFetchAllVisibility`).
    let entries = || {
        PULL_ENTRIES
            .iter()
            .filter(move |(a, _)| !(one_remote && *a == PullAction::FetchAll))
    };
    let entry_icon = |action| match action {
        PullAction::OpenDialog => Icon::Pull,
        other => pull_button_look(other).0,
    };
    Popup::menu(&arrow).style(popup_style).show(|ui| {
        for &(action, text) in entries() {
            if menu_item(ui, Some(entry_icon(action)), text, None, true).clicked() {
                actions.push(Action::Remote(RemoteCommand::Pull(action)));
                ui.close();
            }
            if action == PullAction::OpenDialog {
                menu_separator(ui);
            }
        }
        menu_separator(ui);
        submenu(ui, None, "Set default Pull button action", |ui| {
            for &(action, text) in entries() {
                let mark = (action == default).then_some("✓");
                if menu_item(ui, Some(entry_icon(action)), text, mark, true).clicked() {
                    actions.push(Action::Remote(RemoteCommand::SetDefaultPull(action)));
                    ui.close();
                }
            }
        });
    });
}

/// GE's `ToolStripPushButton`: the counts of the checked-out branch next to the icon.
fn push_button(ui: &mut Ui, tracking: Option<&Tracking>, actions: &mut Vec<Action>) {
    let response = match tracking {
        None => widgets::toolbar_button(ui, Icon::Push, "Push (Ctrl+Up)"),
        Some(tracking) => {
            let (ahead, behind) = tracking.ahead_behind.unwrap_or_default();
            let mut tooltip = String::new();
            if tracking.ahead_behind.is_some() {
                tooltip = format!("{ahead} new commit(s) will be pushed\n");
            }
            if behind > 0 {
                tooltip += &format!(
                    "{behind} commit(s) should be integrated (or will be lost if force pushed)\n"
                );
            }
            tooltip += "Push (Ctrl+Up)";
            let icon = if behind > 0 {
                Icon::Unstage
            } else {
                Icon::Push
            };
            widgets::toolbar_button_text(ui, icon, &tracking.display(false), &tooltip)
        }
    };
    if response.clicked() {
        let now = ui.input(|i| i.modifiers.shift);
        actions.push(Action::Remote(RemoteCommand::Push { now }));
    }
}

/// A combo-box look-alike of the filter strip (white, 1 px grey border, chevron at the right).
fn filter_box(ui: &mut Ui, tooltip: &str) -> Response {
    let p = palette();
    let enabled = ui.is_enabled();
    let (slot, response) = ui.allocate_exact_size(
        vec2(FILTER_BOX_WIDTH, metrics::TOOLBAR_HEIGHT),
        Sense::hover(),
    );
    let rect = Rect::from_min_size(
        slot.min + vec2(0.0, 1.0),
        vec2(FILTER_BOX_WIDTH, FILTER_BOX_HEIGHT),
    );
    let response = response.on_hover_text(tooltip);
    response.widget_info(|| WidgetInfo::labeled(Role::TextInput, enabled, tooltip));
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, 0.0, p.window_bg);
        painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(
                1.0,
                // The disabled border cannot be seen on the dark window.
                if enabled || p.dark {
                    p.control_border
                } else {
                    p.button_disabled_border
                },
            ),
            StrokeKind::Inside,
        );
        let c = pos2(rect.right() - 10.0, rect.center().y);
        painter.add(Shape::line(
            vec![
                pos2(c.x - 3.0, c.y - 1.5),
                pos2(c.x, c.y + 1.5),
                pos2(c.x + 3.0, c.y - 1.5),
            ],
            Stroke::new(
                1.0,
                if enabled {
                    p.text_muted
                } else {
                    p.button_disabled_text
                },
            ),
        ));
    }
    response
}

/// A caption of the filter strip ("Branches:", "Filter:").
fn filter_label(ui: &mut Ui, text: &str) {
    ui.add_space(3.0);
    ui.label(text);
    ui.add_space(3.0);
}

/// The items of the filter toolbar's two groups, as the overflow drop-down lists them.
const BRANCH_ITEMS: [(Icon, &str); 5] = [
    (Icon::Filter, "Advanced filter"),
    (Icon::File, "Show reflog"),
    (Icon::BranchLocal, "Show branches"),
    (Icon::BranchLocal, "Branch filter"),
    (Icon::Filter, "Branch type"),
];
const TEXT_ITEMS: [(Icon, &str); 3] = [
    (Icon::Filter, "Revision filter"),
    (Icon::Filter, "Filter type"),
    (Icon::Merge, "Show only first parent"),
];

/// Placeholder for GE's second toolbar, `UserControls/FilterToolBar.axaml` (inert in phase A):
/// advanced filter, reflog, branch filter, text filter. Groups that do not fit are listed by the
/// `»` overflow button, like the C# `NativeToolStrip` does.
fn filter_strip(ui: &mut Ui) {
    const GROUP_BRANCH: f32 = 32.0 + 23.0 + 32.0 + 60.0 + FILTER_BOX_WIDTH + 32.0;
    const GROUP_TEXT: f32 = 6.0 + 40.0 + FILTER_BOX_WIDTH + 32.0 + 23.0;
    const OVERFLOW_WIDTH: f32 = 20.0;
    // Items past the edge widen `max_rect`, not what is visible.
    let edge = ui.max_rect().right().min(ui.clip_rect().right());
    // The `»` button takes its room from the groups once it is needed.
    let reserved = if ui.available_width() >= GROUP_BRANCH + GROUP_TEXT {
        0.0
    } else {
        OVERFLOW_WIDTH
    };
    let branch_fits = ui.available_width() >= GROUP_BRANCH + reserved;
    if branch_fits {
        split_button(ui, Icon::Filter, None, &not_yet("Advanced filter"));
        widgets::toolbar_button(ui, Icon::File, &not_yet("Show reflog"));
        split_button(ui, Icon::BranchLocal, None, &not_yet("Show branches"));
        filter_label(ui, "Branches:");
        filter_box(ui, &not_yet("Branch filter"));
        split_button(ui, Icon::Filter, None, &not_yet("Branch type"));
    }
    let text_fits = branch_fits && ui.available_width() >= GROUP_TEXT + reserved;
    if text_fits {
        widgets::toolbar_separator(ui);
        filter_label(ui, "Filter:");
        filter_box(ui, &not_yet("Revision filter"));
        split_button(ui, Icon::Filter, None, &not_yet("Filter type"));
        widgets::toolbar_button(ui, Icon::Merge, &not_yet("Show only first parent"));
    }
    if text_fits {
        return;
    }
    // At the right end. In a narrow window it takes the place of the button cut off there.
    let rect = Rect::from_min_size(
        pos2(
            edge - OVERFLOW_WIDTH,
            ui.max_rect().center().y - metrics::TOOLBAR_BUTTON_HEIGHT / 2.0,
        ),
        vec2(OVERFLOW_WIDTH, metrics::TOOLBAR_BUTTON_HEIGHT),
    );
    let button = ui.interact(rect, ui.scope_id().with("overflow"), Sense::click());
    let enabled = ui.is_enabled();
    button.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, "More toolbar items"));
    let p = palette();
    let hot = enabled && (button.hovered() || button.has_focus());
    let bg = if hot { p.toolbar_hover_bg } else { p.window_bg };
    ui.painter().rect_filled(rect, 0.0, bg);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        "»",
        ui_font(),
        if enabled {
            p.text
        } else {
            p.button_disabled_text
        },
    );
    Popup::menu(&button).style(popup_style).show(|ui| {
        let branch: &[(Icon, &str)] = if branch_fits { &[] } else { &BRANCH_ITEMS };
        let entry = |ui: &mut Ui, &(icon, text): &(Icon, &str)| {
            menu_item(ui, Some(icon), text, None, false).on_hover_text(not_yet(text));
        };
        branch.iter().for_each(|item| entry(ui, item));
        if !branch.is_empty() {
            menu_separator(ui);
        }
        TEXT_ITEMS.iter().for_each(|item| entry(ui, item));
    });
}

/// The drop-down of the working directory button (GE's `WorkingDirectoryToolStripSplitButton`):
/// the recent repositories and the open dialog.
fn work_dir_dropdown(ui: &mut Ui, recent: &[PathBuf], actions: &mut Vec<Action>) {
    for path in recent {
        let text = path.display().to_string();
        if menu_item(ui, Some(Icon::RecentRepos), &text, None, true).clicked() {
            actions.push(Action::OpenPath(path.clone()));
            ui.close();
        }
    }
    if !recent.is_empty() {
        menu_separator(ui);
    }
    if menu_item(ui, Some(Icon::FolderOpen), "Open...", None, true).clicked() {
        actions.push(Action::OpenDialog);
        ui.close();
    }
}

/// The toolbar, in the order of `FormBrowse.axaml` (Refresh, layout toggles, submodules,
/// worktrees, working directory, branch, pull, push, commit, stash, explorer, shell, settings),
/// followed by the placeholder of the filter toolbar.
pub(crate) fn toolbar(ui: &mut Ui, app: &mut GitExtApp, actions: &mut Vec<Action>) {
    let has_repo = app.repo.is_some();
    let work_dir = app.repo.as_ref().map(|r| {
        let tree = &r.info.work_tree;
        let short = tree.file_name().map_or_else(
            || tree.display().to_string(),
            |n| n.to_string_lossy().into(),
        );
        (short, tree.display().to_string())
    });
    let branch = app.repo.as_ref().and_then(|r| r.branch_name());
    widgets::toolbar(ui, |ui| {
        ui.add_enabled_ui(has_repo, |ui| {
            if widgets::toolbar_button(ui, Icon::Refresh, "Refresh").clicked() {
                actions.push(Action::Refresh);
            }
        });
        widgets::toolbar_separator(ui);
        if widgets::toolbar_toggle_button(
            ui,
            Icon::FileTree,
            None,
            "Toggle left panel",
            app.show_left_panel,
        )
        .clicked()
        {
            actions.push(Action::ToggleLeftPanel);
        }
        // Everything below is drawn like GE draws it with a repository open (enabled), but does
        // nothing yet: clicks are ignored and the tooltip says so.
        ui.add_enabled_ui(has_repo, |ui| {
            widgets::toolbar_button(ui, Icon::Diff, &not_yet("Toggle split view layout"));
            split_button(
                ui,
                Icon::CommitSummary,
                None,
                &not_yet("Commit info position"),
            );
        });
        widgets::toolbar_separator(ui);
        ui.add_enabled_ui(has_repo, |ui| {
            split_button(ui, Icon::Submodules, None, &not_yet("Submodules"));
            let worktrees = app.repo.as_ref().map(|r| r.info.work_tree.as_path());
            let worktrees = worktrees.and_then(|w| app.manage.worktrees.list(w));
            worktree_menu::toolbar_button(ui, worktrees, actions);
            if let Some((short, full)) = work_dir.as_ref() {
                let button = split_button(ui, Icon::FolderOpen, Some(short), full);
                Popup::menu(&button)
                    .style(popup_style)
                    .show(|ui| work_dir_dropdown(ui, app.recent.paths(), actions));
            }
            if let Some(branch) = branch.as_deref() {
                let tooltip = "Change current branch (Ctrl+.)";
                let button = split_button(ui, Icon::Branch, Some(branch), tooltip);
                if button.secondary_clicked() {
                    actions.push(Action::Branch(BranchCommand::Checkout {
                        branch: None,
                        remote: false,
                    }));
                }
                let refs = app.repo.as_ref().and_then(|r| r.refs.clone());
                if let Some(refs) = refs {
                    Popup::menu(&button)
                        .style(popup_style)
                        .show(|ui| branch_menu::branch_dropdown(ui, &refs.refs, actions));
                }
            }
        });
        widgets::toolbar_separator(ui);
        ui.add_enabled_ui(has_repo, |ui| {
            let upstreams = app.repo.as_ref().and_then(|r| r.upstreams.as_ref());
            let one_remote = upstreams.is_some_and(|u| u.remotes <= 1);
            pull_button(ui, app.remotes.prefs.default_pull, one_remote, actions);
            let tracking = app.repo.as_ref().and_then(RepoView::current_tracking);
            push_button(ui, tracking, actions);
            let tooltip = "Commit (Ctrl+Space)";
            let (icon, text) = commit_button(app.repo.as_ref().and_then(RepoView::status));
            if widgets::toolbar_button_text(ui, icon, &text, tooltip).clicked() {
                actions.push(Action::OpenCommit);
            }
            let count = app.stash.prefs().show_count;
            let count = app.repo.as_ref().filter(|_| count).map(|r| r.stashes.len());
            stash_menu::toolbar_button(ui, count, actions);
        });
        widgets::toolbar_separator(ui);
        ui.add_enabled_ui(has_repo, |ui| {
            widgets::toolbar_button(ui, Icon::FileExplorer, &not_yet("Browse in file explorer"));
            split_button(ui, Icon::Console, None, &not_yet("Git bash"));
        });
        if widgets::toolbar_button(ui, Icon::Settings, "Settings (Ctrl+,)").clicked() {
            actions.push(Action::Settings);
        }
        ui.add_space(6.0);
        ui.add_enabled_ui(has_repo, filter_strip);
    });
}

// ---------------------------------------------------------------------------------------------
// Main area
// ---------------------------------------------------------------------------------------------

/// Temp-memory key of the grid's share of the right column.
fn split_fraction_key() -> egui::Id {
    egui::Id::unique("gitext_right_split_fraction")
}

/// "Loading... N commits" (or the failure) in the grid's bottom-right corner while the history is
/// not complete. GE has no status bar (`lblStatus IsVisible="False"`, `FormBrowse.axaml:480`).
fn load_note(ui: &mut Ui, view: &RepoView) {
    let text = match &view.state {
        LoadState::Loading => format!("Loading… {} commits", view.commit_count()),
        LoadState::Failed(e) => {
            format!("Loading failed after {} commits: {e}", view.commit_count())
        }
        LoadState::Finished { .. } => return,
    };
    let rect = ui.max_rect().shrink2(vec2(24.0, 4.0));
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::right_to_left(Align::Max)),
        |ui| {
            ui.add(
                egui::Label::new(RichText::new(text).color(palette().text_muted)).selectable(false),
            );
        },
    );
}

/// The main area: start page, or repository tree + grid + tabs.
pub(crate) fn content(ui: &mut Ui, app: &mut GitExtApp, actions: &mut Vec<Action>) {
    if app.repo.is_none() {
        start_page(ui, app, actions);
        return;
    }
    if app.show_left_panel {
        // The visible pane is 260 wide: the panel's outer size also holds the 6 px right margin.
        widgets::splitter_panel(
            ui,
            Panel::left("repo_objects")
                .default_size(metrics::LEFT_PANEL_WIDTH + metrics::CONTENT_MARGIN)
                .frame(widgets::section_frame().outer_margin(egui::Margin {
                    right: metrics::CONTENT_MARGIN as i8,
                    ..Default::default()
                })),
            |ui| {
                if let Some(r) = &app.repo
                    && let Some(id) = left_panel::show(ui, r, actions)
                {
                    actions.push(Action::GoTo(id));
                }
            },
        );
    }
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(ui, |ui| {
            // The grid/tabs split is proportional, like GE's `RightSplitContainer` (no fixed
            // panel): the share is stored as a fraction of the column height, re-applied every
            // frame, and only replaced when the user lets go of the splitter.
            let ctx = ui.ctx().clone();
            let total_h = ui.available_height();
            let panel_id = ui.scope_id().with(GRID_PANEL);
            let resize_id = panel_id.with("__resize");
            let dragging = ctx
                .read_response(resize_id)
                .is_some_and(|r| r.dragged() || r.drag_stopped());
            let fraction = ctx
                .data(|d| d.get_temp::<f32>(split_fraction_key()))
                .unwrap_or(DEFAULT_SPLIT_FRACTION);
            let max_h = (total_h - MIN_SPLIT_PANE).max(MIN_SPLIT_PANE);
            if !dragging && total_h > 0.0 {
                let h = (fraction * total_h).clamp(MIN_SPLIT_PANE, max_h);
                let width = ui.available_width();
                ctx.data_mut(|d| {
                    d.insert_persisted(
                        panel_id,
                        PanelState {
                            outer_rect: Rect::from_min_size(pos2(0.0, 0.0), vec2(width, h)),
                        },
                    );
                });
            }
            widgets::splitter_panel(
                ui,
                Panel::top(GRID_PANEL)
                    .default_size(fraction * total_h)
                    .size_range(MIN_SPLIT_PANE..=f32::INFINITY)
                    .frame(widgets::section_frame().outer_margin(egui::Margin {
                        bottom: metrics::CONTENT_MARGIN as i8,
                        ..Default::default()
                    })),
                |ui| {
                    if let Some(r) = &mut app.repo {
                        operation_notice::show(ui, r, actions);
                        grid::show(ui, r, &mut app.grid, actions);
                        load_note(ui, r);
                    }
                },
            );
            // egui stores the released size on the frame the drag stops: remember it as the new
            // share.
            if total_h > 0.0
                && ctx
                    .read_response(resize_id)
                    .is_some_and(|r| r.drag_stopped())
                && let Some(state) = PanelState::load(&ctx, panel_id)
            {
                let f = (state.size().y / total_h).clamp(0.0, 1.0);
                ctx.data_mut(|d| d.insert_temp(split_fraction_key(), f));
            }
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| tabs(ui, app, actions));
        });
}

/// One tab header (icon and text). Its response rect is the tab's slot in the strip.
fn tab_header(ui: &mut Ui, icon: Icon, text: &str, selected: bool) -> Response {
    let p = palette();
    let enabled = ui.is_enabled();
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), ui_font(), Color32::PLACEHOLDER);
    let width = 1.0
        + TAB_PADDING_X
        + metrics::ICON_SIZE
        + 4.0
        + galley.size().x.ceil()
        + TAB_PADDING_X
        + 1.0;
    let (slot, resp) = ui.allocate_exact_size(vec2(width, TAB_STRIP_HEIGHT), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Tab, enabled, selected, text));
    let painter = ui.painter();
    // Unselected tabs start 2 px lower (`Margin="0,2,0,0"`); the selected one is 2 px wider each
    // side and starts at the top of the strip.
    let body = if selected {
        Rect::from_min_max(
            slot.min - vec2(TAB_SELECTED_OVERSHOOT, 0.0),
            slot.max + vec2(TAB_SELECTED_OVERSHOOT, 0.0),
        )
    } else {
        Rect::from_min_max(slot.min + vec2(0.0, 2.0), slot.max)
    };
    painter.rect_filled(
        body,
        0.0,
        if selected {
            p.tab_selected_bg
        } else {
            p.tab_unselected_bg
        },
    );
    // Border on the left, top and right only (`BorderThickness="1,1,1,0"`).
    let stroke = Stroke::new(1.0, p.tab_border);
    painter.line_segment(
        [
            pos2(body.left() + 0.5, body.top()),
            pos2(body.left() + 0.5, body.bottom()),
        ],
        stroke,
    );
    painter.line_segment(
        [
            pos2(body.right() - 0.5, body.top()),
            pos2(body.right() - 0.5, body.bottom()),
        ],
        stroke,
    );
    painter.line_segment(
        [
            pos2(body.left(), body.top() + 0.5),
            pos2(body.right(), body.top() + 0.5),
        ],
        stroke,
    );
    let icon_rect = Rect::from_min_size(
        pos2(
            slot.left() + 1.0 + TAB_PADDING_X,
            body.top() + 1.0 + TAB_PADDING_Y,
        ),
        Vec2::splat(metrics::ICON_SIZE),
    );
    painter.image(
        icons::texture(ui.ctx(), icon).id(),
        icon_rect,
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        icon_tint(enabled),
    );
    painter.galley(
        pos2(
            icon_rect.right() + 4.0,
            icon_rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        if enabled {
            p.text
        } else {
            p.button_disabled_text
        },
    );
    resp
}

/// A strip of tab headers at the top of `ui`; the page goes into the rest, then [`join_tab`].
/// Returns the tab clicked (or `current`) and the slot of the current one.
pub(crate) fn tab_strip<T: Copy + PartialEq>(
    ui: &mut Ui,
    tabs: &[(T, Icon, &str)],
    current: T,
) -> (T, Rect) {
    let mut selected_slot = Rect::NOTHING;
    let mut clicked = current;
    Panel::top("tab_strip")
        .exact_size(TAB_STRIP_HEIGHT)
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(TAB_SELECTED_OVERSHOOT);
                for &(page, icon, text) in tabs {
                    let header = tab_header(ui, icon, text, current == page);
                    if current == page {
                        selected_slot = header.rect;
                    }
                    if header.clicked() {
                        clicked = page;
                    }
                }
            });
        });
    (clicked, selected_slot)
}

/// The selected tab joins the page: cover the page border under it.
pub(crate) fn join_tab(ui: &Ui, slot: Rect) {
    let join = Rect::from_min_max(
        pos2(slot.left() + 1.0, slot.bottom()),
        pos2(slot.right() - 1.0, slot.bottom() + 1.0),
    );
    ui.painter()
        .rect_filled(join, 0.0, palette().tab_selected_bg);
}

/// Tab strip (Commit, Diff, File tree) and the page of the selected tab.
fn tabs(ui: &mut Ui, app: &mut GitExtApp, actions: &mut Vec<Action>) {
    let (tab, selected_slot) = tab_strip(
        ui,
        &[
            (Tab::Commit, Icon::CommitSummary, "Commit"),
            (Tab::Diff, Icon::Diff, "Diff"),
            (Tab::FileTree, Icon::FileTree, "File tree"),
        ],
        app.tab,
    );
    egui::CentralPanel::default()
        .frame(widgets::section_frame())
        .show(ui, |ui| {
            let Some(r) = &mut app.repo else { return };
            match app.tab {
                Tab::Commit => {
                    if let Some(id) = commit_info::show(ui, r) {
                        actions.push(Action::GoTo(id));
                    }
                }
                Tab::Diff => diff_tab::show(ui, &mut r.browse, r.selected, &r.info.work_tree),
                Tab::FileTree => {
                    tree_tab::show(ui, &mut r.browse, r.selected, &r.info.work_tree);
                }
            }
        });
    if tab != app.tab {
        app.tab = tab;
        ui.ctx().request_repaint();
    }
    join_tab(ui, selected_slot);
}

// ---------------------------------------------------------------------------------------------
// Start page (Dashboard)
// ---------------------------------------------------------------------------------------------

/// A link of the dashboard's left strip: 16 px icon, caption indented 24 px, 3 px padding, 8 px
/// gap below (`Button.dashboard-link`, `Dashboard.axaml:44-58`). Hover turns the caption
/// goldenrod; disabled links are grey.
fn dashboard_link(ui: &mut Ui, icon: Option<Icon>, text: &str, enabled: bool) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), ui_font(), Color32::PLACEHOLDER);
    let size = vec2(24.0 + galley.size().x.ceil() + 3.0, 22.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    response.widget_info(|| WidgetInfo::labeled(Role::Link, enabled, text));
    if ui.is_rect_visible(rect) {
        let color = if !enabled {
            palette().text_muted
        } else if response.hovered() || response.has_focus() {
            palette().dash_link_hover
        } else {
            palette().dash_link_text
        };
        let painter = ui.painter();
        if let Some(icon) = icon {
            painter.image(
                icons::texture(ui.ctx(), icon).id(),
                Rect::from_min_size(
                    pos2(rect.left() + 3.0, rect.center().y - 8.0),
                    Vec2::splat(metrics::ICON_SIZE),
                ),
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                icon_tint(enabled),
            );
        }
        painter.galley(
            pos2(rect.left() + 24.0, rect.center().y - galley.size().y / 2.0),
            galley,
            color,
        );
    }
    ui.add_space(8.0);
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

/// One row of "Recent repositories": the path, with the dashboard hover blue behind it.
fn recent_row(ui: &mut Ui, text: &str) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), ui_font(), Color32::PLACEHOLDER);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Link, true, text));
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        // `DashboardRepositoryHoverBrush` (`UserRepositoriesList.axaml:12`).
        if response.hovered() || response.has_focus() {
            painter.rect_filled(rect, 0.0, palette().dash_row_hover_bg);
        }
        painter.image(
            icons::texture(ui.ctx(), Icon::RecentRepos).id(),
            Rect::from_min_size(
                pos2(rect.left() + RECENT_ICON_INSET, rect.center().y - 8.0),
                Vec2::splat(metrics::ICON_SIZE),
            ),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            icon_tint(true),
        );
        painter.galley(
            pos2(rect.left() + 32.0, rect.center().y - galley.size().y / 2.0),
            galley,
            palette().dash_link_text,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The start page shown while no repository is open, laid out like GE's Dashboard: a 213 px
/// branded strip (logo, Start links, Contribute links) and the recent repositories next to it.
fn start_page(ui: &mut Ui, app: &mut GitExtApp, actions: &mut Vec<Action>) {
    let area = ui.available_rect_before_wrap();
    ui.allocate_rect(area, Sense::hover());
    // `ColumnDefinitions="7.142857*,213,85.71428*,7.142857*"`.
    let spare = (area.width() - DASH_STRIP_WIDTH).max(0.0);
    let strip = Rect::from_min_size(
        pos2(area.left() + spare * 0.071_428_57, area.top()),
        vec2(DASH_STRIP_WIDTH, area.height()),
    );
    let list = Rect::from_min_max(
        pos2(strip.right(), area.top()),
        pos2(strip.right() + spare * 0.857_142_8, area.bottom()),
    );

    let logo = Rect::from_min_size(strip.min, vec2(strip.width(), DASH_LOGO_HEIGHT));
    let contribute_top = (strip.bottom() - DASH_CONTRIBUTE_HEIGHT).max(logo.bottom());
    let start = Rect::from_min_max(logo.left_bottom(), pos2(strip.right(), contribute_top));
    let contribute = Rect::from_min_max(pos2(strip.left(), contribute_top), strip.max);
    let painter = ui.painter();
    let p = palette();
    painter.rect_filled(logo, 0.0, p.dash_logo_bg);
    painter.rect_filled(start, 0.0, p.dash_start_bg);
    painter.rect_filled(contribute, 0.0, p.dash_contribute_bg);
    painter.text(
        pos2(logo.left() + 20.0, logo.center().y - 4.0),
        Align2::LEFT_CENTER,
        APP_TITLE,
        FontId::new(22.0, FontFamily::Proportional),
        p.dash_logo_fg,
    );

    // Start: create / open / clone (creating does not work yet).
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(start.shrink(20.0))
            .layout(Layout::top_down(Align::Min)),
        |ui| {
            dashboard_link(ui, None, "Create new repository...", false);
            if dashboard_link(ui, Some(Icon::OpenRepo), "Open repository...", true).clicked() {
                actions.push(Action::OpenDialog);
            }
            if dashboard_link(ui, Some(Icon::CloneRepoGit), "Clone repository...", true).clicked() {
                actions.push(Action::Clone);
            }
        },
    );
    // Contribute: links to the project.
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(Rect::from_min_max(
                contribute.min + vec2(20.0, 20.0),
                contribute.max - vec2(20.0, 30.0),
            ))
            .layout(Layout::top_down(Align::Min)),
        |ui| {
            ui.label(RichText::new("Contribute").color(palette().dash_caption));
            ui.add_space(8.0);
            if dashboard_link(ui, Some(Icon::Branch), "Develop", true).clicked() {
                open_url(DASH_REPO_URL);
            }
            dashboard_link(ui, None, "Donate", false);
            dashboard_link(ui, None, "Translate", false);
            if dashboard_link(ui, Some(Icon::Warning), "Issues", true).clicked() {
                open_url(DASH_ISSUES_URL);
            }
        },
    );

    // Recent repositories. `UserRepositoriesList.axaml`: a 73 px header (`Padding="20,0,20,11"`,
    // title bottom-aligned), then a body (`Padding="20,18,20,3"`) with the 445 px search box
    // (`Margin="3"`, 23 high) in a 45 px row above the list.
    let header = Rect::from_min_size(list.min, vec2(list.width(), DASH_LIST_HEADER_HEIGHT));
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(Rect::from_min_max(
                header.min + vec2(20.0, 0.0),
                header.max - vec2(20.0, 11.0),
            ))
            .layout(Layout::left_to_right(Align::Max)),
        |ui| {
            ui.label(
                RichText::new("Recent repositories")
                    .size(22.0)
                    .color(palette().dash_heading),
            );
        },
    );
    let body_top = header.bottom() + 18.0;
    let search_rect = Rect::from_min_size(
        pos2(list.left() + 20.0 + 3.0, body_top + 3.0),
        vec2(
            (DASH_SEARCH_WIDTH - 6.0).min((list.width() - 46.0).max(0.0)),
            metrics::TEXT_BOX_HEIGHT,
        ),
    );
    let p = palette();
    ui.painter().rect_filled(search_rect, 0.0, p.input_bg);
    let search_id = Id::unique("dashboard_search");
    let mut edit = widgets::text_box_frameless(&mut app.dashboard_search)
        .frame(Frame::NONE.inner_margin(Margin::same(DASH_SEARCH_INSET)))
        .id(search_id)
        .min_size(search_rect.size());
    // A native cue banner, hidden while the box has focus (`UserRepositoriesList.axaml.cs:165-167`).
    // egui paints hint text in the muted `GrayText` colour.
    if !ui.memory(|m| m.has_focus(search_id)) {
        edit = edit.hint_text("Search repositories...");
    }
    let mut search_ui = ui.new_child(UiBuilder::new().max_rect(search_rect));
    let resp = search_ui.add(edit).accessible_name("Search repositories");
    for (rect, rim) in [
        (search_rect, p.dash_search_rim),
        (search_rect.shrink(1.0), p.dash_search_inner_rim),
    ] {
        ui.painter()
            .rect_stroke(rect, 0.0, Stroke::new(1.0, rim), StrokeKind::Inside);
    }
    let (underline, height) = if resp.has_focus() {
        (p.dash_search_underline_focus, 2.0)
    } else {
        (p.dash_search_underline, 1.0)
    };
    ui.painter().rect_filled(
        Rect::from_min_max(
            pos2(search_rect.left(), search_rect.bottom() - height),
            search_rect.max,
        ),
        0.0,
        underline,
    );

    let needle = app.dashboard_search.trim().to_lowercase();
    let shown: Vec<&std::path::PathBuf> = app
        .recent
        .paths()
        .iter()
        .filter(|path| {
            needle.is_empty() || path.display().to_string().to_lowercase().contains(&needle)
        })
        .collect();
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(Rect::from_min_max(
                pos2(list.left() + 20.0, body_top + 45.0 + 3.0),
                list.max - vec2(20.0, 3.0),
            ))
            .layout(Layout::top_down(Align::Min)),
        |ui| {
            let empty = if app.recent.paths().is_empty() {
                Some("No recent repositories")
            } else if shown.is_empty() {
                Some("No matching repositories")
            } else {
                None
            };
            // GE has no such label; it lines up with the icons of the list entries.
            if let Some(empty) = empty {
                ui.horizontal(|ui| {
                    ui.add_space(RECENT_ICON_INSET);
                    ui.label(RichText::new(empty).color(palette().text_muted));
                });
            }
            widgets::scroll_area(
                ui,
                egui::ScrollArea::vertical().auto_shrink([false, false]),
                |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for path in shown {
                        if recent_row(ui, &path.display().to_string()).clicked() {
                            actions.push(Action::OpenPath(path.clone()));
                        }
                    }
                },
            );
        },
    );
}
