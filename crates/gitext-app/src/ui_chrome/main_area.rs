//! The main area: the start page, or left panel, revision grid and tabs.

use egui::{Align, Layout, Panel, PanelState, Rect, RichText, Ui, UiBuilder, pos2, vec2};
use gitext_i18n::trf;
use gitext_ui::theme::{metrics, palette};
use gitext_ui::widgets;

use super::dashboard::start_page;
use super::tabs::tabs;
use crate::config::CommitInfoPosition;
use crate::repo::{LoadState, RepoView};
use crate::{Action, GitExtApp, build_server, commit_info, grid, left_panel, operation_notice};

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
/// Width of the commit info beside the grid (GE's `_commitInfoWidth`, 490 and a scroll bar),
/// and the largest share of the column it starts with.
const COMMIT_INFO_WIDTH: f32 = 507.0;
const COMMIT_INFO_SHARE: f32 = 0.45;
const GRID_PANEL: &str = "revision_grid";

/// Temp-memory key of the grid's share of the right column.
fn split_fraction_key() -> egui::Id {
    egui::Id::unique("gitext_right_split_fraction")
}

/// "Loading... N commits" (or the failure) in the grid's bottom-right corner while the history is
/// not complete. GE has no status bar (`lblStatus IsVisible="False"`, `FormBrowse.axaml:480`).
fn load_note(ui: &mut Ui, view: &RepoView) {
    let text = match &view.state {
        LoadState::Loading => trf("Loading… {0} commits", &[&view.commit_count()]),
        LoadState::Failed(e) => trf(
            "Loading failed after {0} commits: {1}",
            &[&view.commit_count(), &e],
        ),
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
    if app.layout.show_left_panel {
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
            if !app.layout.split_view {
                history(ui, app, actions);
                return;
            }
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
                    .frame(egui::Frame::NONE.outer_margin(egui::Margin {
                        bottom: metrics::CONTENT_MARGIN as i8,
                        ..Default::default()
                    })),
                |ui| history(ui, app, actions),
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

/// The revision grid, with the commit info beside it if that is where it goes.
fn history(ui: &mut Ui, app: &mut GitExtApp, actions: &mut Vec<Action>) {
    let gap = metrics::CONTENT_MARGIN as i8;
    let side = match app.layout.commit_info {
        CommitInfoPosition::Below => None,
        CommitInfoPosition::Left => Some((
            Panel::left("commit_info_left"),
            egui::Margin {
                right: gap,
                ..Default::default()
            },
        )),
        CommitInfoPosition::Right => Some((
            Panel::right("commit_info_right"),
            egui::Margin {
                left: gap,
                ..Default::default()
            },
        )),
    };
    if let Some((panel, margin)) = side {
        let width = COMMIT_INFO_WIDTH.min(ui.available_width() * COMMIT_INFO_SHARE);
        widgets::splitter_panel(
            ui,
            panel
                .default_size(width)
                .frame(widgets::section_frame().outer_margin(margin)),
            |ui| {
                if let Some(r) = &app.repo
                    && let Some(id) = commit_info::show(ui, r)
                {
                    actions.push(Action::GoTo(id));
                }
            },
        );
    }
    egui::CentralPanel::default()
        .frame(widgets::section_frame())
        .show(ui, |ui| {
            if let Some(r) = &mut app.repo {
                operation_notice::show(ui, r, actions);
                grid::show(ui, r, &mut app.grid, actions);
                load_note(ui, r);
            }
            build_server::notice(ui, app, actions);
        });
}
