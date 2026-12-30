//! The start page shown while no repository is open (GE's Dashboard): the Start links, and the
//! recent repositories and the favourite ones in their groups (`UserRepositoriesList`).

use gitext_i18n::{tr, trf};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use egui::{
    Align, Align2, Color32, FontFamily, FontId, Frame, Id, Layout, Margin, Popup, Rect, Response,
    RichText, Role, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};
use gitext_ui::theme::{icon_tint, metrics, palette};
use gitext_ui::{Icon, icons, widgets};

use super::menu_widgets::{context_menu, menu_item, menu_separator, popup_style, submenu};
use super::ui_font;
use crate::desktop::open_url;
use crate::dialogs::{DONATE_URL, ISSUES_URL, REPOSITORY_URL, TRANSLATE_URL};
use crate::external_ops::ExternalCommand;
use crate::repo_ops::RepoCommand;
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

/// One repository of the list: the path, with the dashboard hover blue behind it.
fn repository_row(ui: &mut Ui, icon: Icon, text: &str) -> Response {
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
            icons::texture(ui.ctx(), icon).id(),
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

/// The repositories under one heading.
struct Group {
    /// `None` is the recent repositories.
    category: Option<String>,
    paths: Vec<PathBuf>,
}

impl Group {
    fn title(&self) -> &str {
        self.category
            .as_deref()
            .unwrap_or(tr("Recent repositories"))
    }
}

/// The groups with what of them matches `needle`: the recent repositories, then the categories.
/// Empty ones are left out.
fn groups(app: &GitExtApp, needle: &str) -> Vec<Group> {
    let matches = |path: &&Path| {
        needle.is_empty() || path.display().to_string().to_lowercase().contains(needle)
    };
    let recent = app.recent.paths().iter().map(PathBuf::as_path);
    let favourites = &app.repo_ops.favourites;
    let mut groups = vec![Group {
        category: None,
        paths: recent.filter(matches).map(Path::to_path_buf).collect(),
    }];
    groups.extend(favourites.categories().into_iter().map(|category| {
        Group {
            category: Some(category.to_owned()),
            paths: favourites
                .of(category)
                .filter(matches)
                .map(Path::to_path_buf)
                .collect(),
        }
    }));
    groups.retain(|group| !group.paths.is_empty());
    groups
}

/// The heading of a group, which a click closes and opens, with its "Actions".
fn group_header(ui: &mut Ui, group: &Group, open: bool, actions: &mut Vec<Action>) -> bool {
    let p = palette();
    let title = group.title();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    let link =
        ui.painter()
            .layout_no_wrap(tr("Actions").to_owned(), ui_font(), Color32::PLACEHOLDER);
    let width = link.size().x + 8.0;
    let (name_rect, link_rect) = rect.split_left_right_at_x(rect.right() - width);
    let id = Id::unique(("dashboard_group", &group.category));
    let name = ui.interact(name_rect, id, Sense::click());
    let accessible = trf("Group {0}", &[&title]);
    name.widget_info(|| WidgetInfo::labeled(Role::Button, true, &accessible));
    let actions_of = ui.interact(link_rect, id.with("actions"), Sense::click());
    let accessible = trf("Actions of {0}", &[&title]);
    actions_of.widget_info(|| WidgetInfo::labeled(Role::Button, true, &accessible));
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if name.has_focus() {
            let stroke = Stroke::new(1.0, p.focus_border);
            painter.rect_stroke(name_rect, 0.0, stroke, StrokeKind::Inside);
        }
        // The chevron, in the column of the rows' icons.
        let c = pos2(rect.left() + RECENT_ICON_INSET + 8.0, rect.center().y);
        let points = if open {
            [vec2(-4.0, -2.0), vec2(4.0, -2.0), vec2(0.0, 3.0)]
        } else {
            [vec2(-2.0, -4.0), vec2(3.0, 0.0), vec2(-2.0, 4.0)]
        };
        painter.add(Shape::convex_polygon(
            points.map(|d| c + d).to_vec(),
            p.dash_heading,
            Stroke::NONE,
        ));
        painter.text(
            pos2(rect.left() + 32.0, rect.center().y),
            Align2::LEFT_CENTER,
            title,
            FontId::new(15.0, FontFamily::Proportional),
            p.dash_heading,
        );
        let color = if actions_of.hovered() || actions_of.has_focus() {
            p.dash_link_hover
        } else {
            p.dash_link_text
        };
        let at = pos2(
            link_rect.left() + 4.0,
            rect.center().y - link.size().y / 2.0,
        );
        painter.galley(at, link, color);
    }
    let actions_of = actions_of.on_hover_cursor(egui::CursorIcon::PointingHand);
    Popup::menu(&actions_of).style(popup_style).show(|ui| {
        let mut entry = |ui: &mut Ui, text: &str, command: RepoCommand| {
            if menu_item(ui, None, text, None, true).clicked() {
                actions.push(Action::Repos(command));
                ui.close();
            }
        };
        match &group.category {
            None => entry(
                ui,
                tr("Clear all recent repositories"),
                RepoCommand::ClearRecent,
            ),
            Some(category) => {
                let rename = RepoCommand::RenameCategory(category.clone());
                entry(ui, tr("Rename category"), rename);
                let delete = RepoCommand::DeleteCategory(category.clone());
                entry(ui, tr("Delete category"), delete);
            }
        }
    });
    name.clicked()
}

/// The context menu of a repository in the group `group`.
fn row_menu(ui: &mut Ui, app: &GitExtApp, group: &Group, path: &Path, actions: &mut Vec<Action>) {
    let mut entry = |ui: &mut Ui, text: &str, enabled: bool, action: Action| {
        if menu_item(ui, None, text, None, enabled).clicked() {
            actions.push(action);
            ui.close();
        }
    };
    let favourites = &app.repo_ops.favourites;
    let show = ExternalCommand::FileExplorer(Some(path.to_owned()));
    entry(ui, tr("Show in folder"), true, Action::External(show));
    menu_separator(ui);
    let current = favourites.category_of(path);
    submenu(ui, Some(Icon::Star), tr("Categories"), |ui| {
        let assign = |category: Option<&str>| {
            let category = category.map(str::to_owned);
            Action::Repos(RepoCommand::Assign(path.to_owned(), category))
        };
        entry(ui, tr("(none)"), current.is_some(), assign(None));
        for category in favourites.categories() {
            let other = current != Some(category);
            entry(ui, category, other, assign(Some(category)));
        }
        menu_separator(ui);
        let new = RepoCommand::NewCategory(path.to_owned());
        entry(ui, tr("Add new..."), true, Action::Repos(new));
    });
    menu_separator(ui);
    let remove = if group.category.is_some() {
        RepoCommand::Assign(path.to_owned(), None)
    } else {
        RepoCommand::RemoveRecent(path.to_owned())
    };
    let text = tr("Remove project from the list");
    entry(ui, text, true, Action::Repos(remove));
    if !app.missing_repositories().is_empty() {
        let text = tr("Remove missing projects from the list");
        entry(ui, text, true, Action::Repos(RepoCommand::RemoveMissing));
    }
}

/// The groups of the list and their repositories.
fn repositories(ui: &mut Ui, app: &GitExtApp, groups: &[Group], actions: &mut Vec<Action>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let closed_key = Id::unique("dashboard_closed_groups");
    let mut closed: HashSet<Option<String>> =
        ui.data(|d| d.get_temp(closed_key)).unwrap_or_default();
    for group in groups {
        let open = !closed.contains(&group.category);
        if group_header(ui, group, open, actions) {
            if !closed.remove(&group.category) {
                closed.insert(group.category.clone());
            }
            ui.data_mut(|d| d.insert_temp(closed_key, closed.clone()));
            ui.ctx().request_repaint();
        }
        if !open {
            continue;
        }
        for path in &group.paths {
            let icon = if !app.repo_ops.is_there(path) {
                Icon::Warning
            } else if app.repo_ops.favourites.category_of(path).is_some() {
                Icon::Star
            } else {
                Icon::RecentRepos
            };
            let text = path.display().to_string();
            // The same folder can be in two groups.
            let response = ui
                .push_id((&group.category, path), |ui| {
                    repository_row(ui, icon, &text)
                })
                .inner;
            if response.clicked() {
                actions.push(Action::Repos(RepoCommand::Open(path.clone())));
            }
            context_menu(&response, |ui| row_menu(ui, app, group, path, actions));
        }
    }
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

    // Start: create / open / clone.
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(start.shrink(20.0))
            .layout(Layout::top_down(Align::Min)),
        |ui| {
            let icon = Some(Icon::RepoCreate);
            if dashboard_link(ui, icon, tr("Create new repository..."), true).clicked() {
                actions.push(Action::Repos(RepoCommand::Create));
            }
            if dashboard_link(ui, Some(Icon::OpenRepo), tr("Open repository..."), true).clicked() {
                actions.push(Action::OpenDialog);
            }
            if dashboard_link(
                ui,
                Some(Icon::CloneRepoGit),
                tr("Clone repository..."),
                true,
            )
            .clicked()
            {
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
            ui.label(RichText::new(tr("Contribute")).color(palette().dash_caption));
            ui.add_space(8.0);
            if dashboard_link(ui, Some(Icon::Branch), tr("Develop"), true).clicked() {
                open_url(ui.ctx(), REPOSITORY_URL);
            }
            if dashboard_link(ui, None, tr("Donate"), true).clicked() {
                open_url(ui.ctx(), DONATE_URL);
            }
            if dashboard_link(ui, None, tr("Translate"), true).clicked() {
                open_url(ui.ctx(), TRANSLATE_URL);
            }
            if dashboard_link(ui, Some(Icon::Warning), tr("Issues"), true).clicked() {
                open_url(ui.ctx(), ISSUES_URL);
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
                RichText::new(tr("Recent repositories"))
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
        edit = edit.hint_text(tr("Search repositories..."));
    }
    let mut search_ui = ui.new_child(UiBuilder::new().max_rect(search_rect));
    let resp = search_ui
        .add(edit)
        .accessible_name(tr("Search repositories"));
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
    let shown = groups(app, &needle);
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(Rect::from_min_max(
                pos2(list.left() + 20.0, body_top + 45.0 + 3.0),
                list.max - vec2(20.0, 3.0),
            ))
            .layout(Layout::top_down(Align::Min)),
        |ui| {
            let none =
                app.recent.paths().is_empty() && app.repo_ops.favourites.entries().is_empty();
            let empty = if none {
                Some(tr("No recent repositories"))
            } else if shown.is_empty() {
                Some(tr("No matching repositories"))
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
                |ui| repositories(ui, app, &shown, actions),
            );
        },
    );
}
