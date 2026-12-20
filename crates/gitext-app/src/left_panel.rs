//! The left panel: a read-only tree of the repository's branches, remotes and tags
//! (GE's `RepoObjectsTree`, reduced to what phase A can show).

use egui::{Align2, FontFamily, FontId, Rect, Role, Sense, Ui, WidgetInfo, pos2, vec2};
use gitext_git::{GitRef, ObjectId};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, fonts, icons};

use crate::repo::{RefNode, RepoView};

const ROW_HEIGHT: f32 = 20.0;

struct Ctx<'a> {
    selected: Option<ObjectId>,
    clicked: &'a mut Option<ObjectId>,
}

fn leaf(ui: &mut Ui, node: &RefNode, r: &GitRef, icon: Icon, c: &mut Ctx) {
    let (rect, resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    let full = r.full_name.clone();
    resp.widget_info(|| WidgetInfo::labeled(Role::TreeItem, true, full.clone()));
    let p = palette();
    let selected = c.selected == Some(r.target);
    if selected {
        ui.painter()
            .rect_filled(rect, 0.0, p.grid_row_selected_inactive);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 0.0, p.toolbar_hover_bg);
    }
    let icon_rect = Rect::from_min_size(
        pos2(rect.left() + 2.0, rect.center().y - 8.0),
        vec2(16.0, 16.0),
    );
    icons::image(ui.ctx(), icon).paint_at(ui, icon_rect);
    let family = if r.is_checked_out {
        fonts::bold_family()
    } else {
        FontFamily::Proportional
    };
    ui.painter().text(
        pos2(icon_rect.right() + 4.0, rect.center().y),
        Align2::LEFT_CENTER,
        &node.name,
        FontId::new(metrics::UI_FONT_SIZE, family),
        p.text,
    );
    if resp.on_hover_text(&r.full_name).clicked() {
        *c.clicked = Some(r.target);
    }
}

fn nodes(ui: &mut Ui, list: &[RefNode], icon: Icon, c: &mut Ctx) {
    for node in list {
        match &node.leaf {
            Some(r) => leaf(ui, node, r, icon, c),
            None => {
                let id = ui.make_persistent_id(("ref_folder", &node.name, node.leaf_count()));
                egui::collapsing_header::CollapsingState::load_with_default_open(
                    ui.ctx(),
                    id,
                    true,
                )
                .show_header(ui, |ui| {
                    ui.add(icons::image(ui.ctx(), Icon::FolderClosed));
                    ui.label(&node.name);
                })
                .body(|ui| nodes(ui, &node.children, icon, c));
            }
        }
    }
}

fn section(ui: &mut Ui, title: &str, icon: Icon, root: &RefNode, leaf_icon: Icon, c: &mut Ctx) {
    let id = ui.make_persistent_id(("ref_section", title));
    egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
        .show_header(ui, |ui| {
            ui.add(icons::image(ui.ctx(), icon));
            ui.label(format!("{title} ({})", root.leaf_count()));
        })
        .body(|ui| nodes(ui, &root.children, leaf_icon, c));
}

/// Draw the tree. Returns the commit of a branch or tag the user clicked.
pub fn show(ui: &mut Ui, view: &RepoView) -> Option<ObjectId> {
    let mut clicked = None;
    egui::ScrollArea::both()
        .id_salt("left_panel_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(4.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut c = Ctx {
                selected: view.selected,
                clicked: &mut clicked,
            };
            let t = &view.ref_tree;
            section(
                ui,
                "Branches",
                Icon::BranchLocal,
                &t.branches,
                Icon::BranchLocal,
                &mut c,
            );
            section(
                ui,
                "Remotes",
                Icon::Remote,
                &t.remotes,
                Icon::BranchRemote,
                &mut c,
            );
            section(ui, "Tags", Icon::Tag, &t.tags, Icon::Tag, &mut c);
        });
    clicked
}
