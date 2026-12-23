//! A mock Git Extensions browse window to eyeball the theme on a real desktop:
//! `scripts/cargo.sh run -p gitext-ui --example gallery`.

use egui::{Align2, FontId, Panel, Rect, Sense, Stroke, Ui, pos2, vec2};
use gitext_ui::{
    Icon, fonts, icons, palette,
    theme::{self, RefKind, metrics},
    widgets::{self, RefLabelOptions},
};

struct Gallery {
    selected: usize,
    fill_labels: bool,
    checked: bool,
}

impl eframe::App for Gallery {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        Panel::top("menu")
            .exact_size(metrics::MENU_BAR_HEIGHT)
            .show(ui, |ui| {
                egui::MenuBar::new().ui(ui, |ui| {
                    ui.menu_button("File", |ui| {
                        let _ = ui.button("Open...");
                        let _ = ui.button("Recent repositories");
                        ui.separator();
                        let _ = ui.button("Exit");
                    });
                    ui.menu_button("Commands", |ui| {
                        let _ = ui.button("Pull");
                        let _ = ui.button("Push");
                    });
                    ui.menu_button("Help", |ui| {
                        let _ = ui.button("About");
                    });
                });
            });
        Panel::top("toolbar")
            .exact_size(metrics::TOOLBAR_HEIGHT)
            .frame(egui::Frame::NONE)
            .show_separator_line(false)
            .show(ui, |ui| {
                widgets::toolbar(ui, |ui| {
                    widgets::toolbar_button(ui, Icon::OpenRepo, "Open repository");
                    widgets::toolbar_button(ui, Icon::Refresh, "Refresh");
                    widgets::toolbar_separator(ui);
                    widgets::toolbar_button_text(ui, Icon::Branch, "master", "Select branch");
                    widgets::toolbar_separator(ui);
                    widgets::toolbar_button(ui, Icon::Pull, "Pull");
                    widgets::toolbar_button(ui, Icon::Push, "Push");
                    widgets::toolbar_button_text(ui, Icon::CommitDirty, "Commit", "Commit changes");
                    widgets::toolbar_button(ui, Icon::Stash, "Manage stashes");
                    widgets::toolbar_separator(ui);
                    if widgets::toolbar_toggle_button(
                        ui,
                        Icon::Filter,
                        Some("Filter"),
                        "Toggle filter",
                        self.checked,
                    )
                    .clicked()
                    {
                        self.checked = !self.checked;
                    }
                    widgets::toolbar_button(ui, Icon::Settings, "Settings");
                });
            });

        egui::CentralPanel::default()
            .frame(widgets::content_frame())
            .show(ui, |ui| {
                widgets::splitter_panel(
                    ui,
                    Panel::left("repo_objects")
                        .default_size(metrics::LEFT_PANEL_WIDTH)
                        .frame(widgets::section_frame()),
                    |ui| {
                        ui.add_space(4.0);
                        for (icon, text) in [
                            (Icon::BranchLocal, "Branches"),
                            (Icon::Remote, "Remotes"),
                            (Icon::Tag, "Tags"),
                            (Icon::Stash, "Stashes"),
                            (Icon::Submodules, "Submodules"),
                        ] {
                            ui.horizontal(|ui| {
                                ui.add(icons::image(ui.ctx(), icon));
                                ui.label(text);
                            });
                        }
                        ui.separator();
                        ui.checkbox(&mut self.fill_labels, "Fill ref labels");
                        ui.add_space(8.0);
                        palette_view(ui);
                    },
                );
                egui::CentralPanel::default()
                    .frame(widgets::section_frame())
                    .show(ui, |ui| {
                        self.grid(ui);
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            for &icon in Icon::ALL {
                                ui.add(icons::image(ui.ctx(), icon))
                                    .on_hover_text(icon.file_stem());
                            }
                        });
                    });
            });
    }
}

impl Gallery {
    fn grid(&mut self, ui: &mut Ui) {
        let p = palette();
        let text_height = ui.fonts_mut(|f| {
            f.row_height(&FontId::new(
                metrics::UI_FONT_SIZE,
                egui::FontFamily::Proportional,
            ))
        });
        let row_height = metrics::grid_row_height(text_height);
        let rows: [(&str, &[(&str, RefKind)]); 8] = [
            (
                "Merge branch 'feature'",
                &[
                    ("master", RefKind::Head),
                    ("origin/master", RefKind::RemoteBranch),
                ],
            ),
            ("Fix crash when opening an empty repository", &[]),
            (
                "Add the revision grid",
                &[("feature", RefKind::LocalBranch)],
            ),
            ("Release 1.0", &[("v1.0", RefKind::Tag)]),
            ("On master: wip", &[("stash@{0}", RefKind::Stash)]),
            ("Update dependencies", &[]),
            (
                "Initial commit",
                &[
                    ("origin/dev", RefKind::RemoteBranch),
                    ("refs/notes/x", RefKind::Other),
                ],
            ),
            ("Empty", &[]),
        ];
        for (i, (subject, refs)) in rows.iter().enumerate() {
            let (rect, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), row_height), Sense::click());
            if response.clicked() {
                self.selected = i;
            }
            let selected = self.selected == i;
            let bg = if selected {
                p.grid_row_selected
            } else if i % 2 == 0 {
                p.grid_row_alt
            } else {
                p.panel_bg
            };
            let painter = ui.painter();
            painter.rect_filled(rect, 0.0, bg);
            // Graph lane dot.
            painter.circle_filled(
                pos2(rect.left() + 10.0, rect.center().y),
                4.0,
                theme::lane_color(i),
            );
            painter.line_segment(
                [
                    pos2(rect.left() + 10.0, rect.top()),
                    pos2(rect.left() + 10.0, rect.bottom()),
                ],
                Stroke::new(2.0, theme::lane_color(i)),
            );
            let mut x = rect.left() + 28.0;
            let opts = RefLabelOptions {
                fill: self.fill_labels,
                row_selected: selected,
                ..Default::default()
            };
            for (text, kind) in refs.iter() {
                let cell = Rect::from_min_max(pos2(x, rect.top()), rect.right_bottom());
                x += widgets::paint_ref_label(painter, cell, text, *kind, &opts);
            }
            painter.text(
                pos2(x + 2.0, rect.center().y),
                Align2::LEFT_CENTER,
                subject,
                FontId::new(metrics::UI_FONT_SIZE, egui::FontFamily::Proportional),
                if selected {
                    p.grid_row_selected_text
                } else {
                    p.text
                },
            );
        }
    }
}

fn palette_view(ui: &mut Ui) {
    let p = palette();
    ui.label("Graph lanes");
    ui.horizontal(|ui| {
        for slot in 0..10 {
            let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            ui.painter().rect_filled(rect, 0.0, theme::lane_color(slot));
        }
    });
    ui.label("Diff");
    ui.horizontal(|ui| {
        for (bg, fg, t) in [
            (p.diff_added_bg, p.diff_added_fg, "+ added"),
            (p.diff_removed_bg, p.diff_removed_fg, "- removed"),
        ] {
            ui.label(
                egui::RichText::new(t)
                    .background_color(bg)
                    .color(fg)
                    .monospace(),
            );
        }
    });
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("gitext-ui gallery")
            .with_inner_size([
                metrics::BROWSE_WINDOW_SIZE.0 + 200.0,
                metrics::BROWSE_WINDOW_SIZE.1 + 100.0,
            ]),
        ..Default::default()
    };
    eframe::run_native(
        "gitext-ui gallery",
        options,
        Box::new(|cc| {
            fonts::install(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx, theme::Theme::Light);
            Ok(Box::new(Gallery {
                selected: 1,
                fill_labels: false,
                checked: false,
            }))
        }),
    )
}
