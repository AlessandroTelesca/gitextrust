//! The tab strip, and the Commit / Diff / File tree / Build Report pages below the grid.

use egui::{Color32, Panel, Rect, Response, Role, Sense, Stroke, Ui, Vec2, WidgetInfo, pos2, vec2};
use gitext_i18n::{tr, tr_in};
use gitext_ui::theme::{icon_tint, metrics, palette};
use gitext_ui::{Icon, icons, widgets};

use super::ui_font;
use crate::browse::Tab;
use crate::build_server::report;
use crate::config::CommitInfoPosition;
use crate::{Action, GitExtApp, commit_info, diff_tab, tree_tab};

/// Height of the tab headers: 29 px tall with a `-2` bottom margin
/// (`GitExtensionsVisualParity.axaml:1340-1342`, `1411-1417`), so 27 px of the strip.
const TAB_STRIP_HEIGHT: f32 = 27.0;
/// `TabItem` template: `Padding="7,5"`, 1 px border left/top/right, `Margin="0,2,0,0"` (`:1411-1417`).
const TAB_PADDING_X: f32 = 7.0;
const TAB_PADDING_Y: f32 = 5.0;
/// The selected tab is `Margin="-2,0,-2,0" Padding="9,5"`: 2 px wider each side and 2 px higher
/// (`:1431-1436`).
const TAB_SELECTED_OVERSHOOT: f32 = 2.0;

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

/// Tab strip (Commit, Diff, File tree, Build Report) and the page of the selected tab. With the
/// commit info beside the grid there is no Commit tab, and without a build of the selected
/// commit no Build Report tab.
pub(super) fn tabs(ui: &mut Ui, app: &mut GitExtApp, actions: &mut Vec<Action>) {
    let pages = [
        (Tab::Commit, Icon::CommitSummary, tr("Commit")),
        (Tab::Diff, Icon::Diff, tr_in("FormBrowse", "Diff")),
        (Tab::FileTree, Icon::FileTree, tr("File tree")),
        (Tab::BuildReport, Icon::Information, tr("Build Report")),
    ];
    let below = app.layout.commit_info == CommitInfoPosition::Below;
    let build = app
        .repo
        .as_ref()
        .filter(|_| app.builds.show_report())
        .and_then(|r| app.grid.builds.get(&r.selected?))
        .filter(|b| b.url.is_some())
        .cloned();
    let pages = &pages[usize::from(!below)..3 + usize::from(build.is_some())];
    // The report of a commit without a build: the first page stands in for it.
    let current = if app.tab == Tab::BuildReport && build.is_none() {
        pages[0].0
    } else {
        app.tab
    };
    let (tab, selected_slot) = tab_strip(ui, pages, current);
    egui::CentralPanel::default()
        .frame(widgets::section_frame())
        .show(ui, |ui| {
            let Some(r) = &mut app.repo else { return };
            match current {
                Tab::BuildReport => {
                    if let Some(build) = &build {
                        report::show(ui, build);
                    }
                }
                Tab::Commit => {
                    if let Some(id) = commit_info::show(ui, r) {
                        actions.push(Action::GoTo(id));
                    }
                }
                Tab::Diff => {
                    diff_tab::show(ui, &mut r.browse, r.selected, r.info.work_tree.as_deref())
                }
                Tab::FileTree => {
                    tree_tab::show(ui, &mut r.browse, r.selected, r.info.work_tree.as_deref());
                }
            }
        });
    if tab != current {
        app.tab = tab;
        ui.ctx().request_repaint();
    }
    join_tab(ui, selected_slot);
}
