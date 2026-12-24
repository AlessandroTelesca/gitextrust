//! The start page shown while no repository is open (GE's Dashboard).

use egui::{
    Align, Align2, Color32, FontFamily, FontId, Frame, Id, Layout, Margin, Rect, Response,
    RichText, Role, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};
use gitext_ui::theme::{icon_tint, metrics, palette};
use gitext_ui::{Icon, icons, widgets};

use super::{open_url, ui_font};
use crate::{APP_TITLE, Action, GitExtApp};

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
pub(super) fn start_page(ui: &mut Ui, app: &mut GitExtApp, actions: &mut Vec<Action>) {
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
