//! Menu bar, toolbar, status bar, tab strip and the start page of the main window.
//!
//! Menu items and toolbar buttons follow `FormBrowse.axaml` and the `Menus/*ToolStripMenuItem.axaml`
//! files. Everything that needs later phases (commit, pull, push, ...) is shown but disabled.

use egui::{
    Align, Align2, Color32, FontFamily, FontId, Layout, Panel, Rect, Response, RichText, Role,
    Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2,
};
use gitext_ui::theme::{self, metrics, palette};
use gitext_ui::{Icon, icons, widgets};

use crate::repo::LoadState;
use crate::{Action, GitExtApp, commit_info, grid, left_panel};

/// Height of the status bar.
pub const STATUS_BAR_HEIGHT: f32 = 22.0;

fn disabled_item(ui: &mut Ui, text: &str) {
    ui.add_enabled(false, egui::Button::new(text));
}

fn disabled_menu(ui: &mut Ui, title: &str, items: &[&str]) {
    ui.menu_button(title, |ui| {
        for item in items {
            if item.is_empty() {
                ui.separator();
            } else {
                disabled_item(ui, item);
            }
        }
    });
}

/// The menu bar: Start, Dashboard, Repository, Commands, Plugins, Tools, Help.
pub(crate) fn menu_bar(ui: &mut Ui, app: &mut GitExtApp, actions: &mut Vec<Action>) {
    let has_repo = app.repo.is_some();
    egui::MenuBar::new().ui(ui, |ui| {
        // Top-level menu items have 8 px side padding in GE (`mainMenuStrip > MenuItem`).
        ui.spacing_mut().button_padding = vec2(8.0, 1.0);
        ui.menu_button("Start", |ui| {
            disabled_item(ui, "Create new repository...");
            if ui
                .add(egui::Button::new("Open...").shortcut_text("Ctrl+O"))
                .clicked()
            {
                actions.push(Action::OpenDialog);
                ui.close();
            }
            ui.add_enabled(false, egui::Button::new("Favorite repositories"));
            ui.menu_button("Recent repositories", |ui| {
                if app.recent.paths().is_empty() {
                    disabled_item(ui, "(none)");
                }
                for path in app.recent.paths() {
                    if ui.button(path.display().to_string()).clicked() {
                        actions.push(Action::OpenPath(path.clone()));
                        ui.close();
                    }
                }
                if !app.recent.paths().is_empty() {
                    ui.separator();
                    if ui.button("Clear list").clicked() {
                        actions.push(Action::ClearRecent);
                        ui.close();
                    }
                }
            });
            ui.separator();
            disabled_item(ui, "Clone repository...");
            ui.separator();
            if ui
                .add(egui::Button::new("Exit").shortcut_text("Ctrl+Q"))
                .clicked()
            {
                actions.push(Action::Exit);
                ui.close();
            }
        });
        disabled_menu(ui, "Dashboard", &["Refresh"]);
        ui.menu_button("Repository", |ui| {
            if ui
                .add_enabled(has_repo, egui::Button::new("Refresh").shortcut_text("F5"))
                .clicked()
            {
                actions.push(Action::Refresh);
                ui.close();
            }
            for item in [
                "File Explorer",
                "Remote repositories...",
                "Manage submodules...",
                "Update all submodules",
                "Synchronize all submodules",
                "Manage worktrees...",
                "Edit .gitignore",
                "Edit .git/info/exclude",
                "Edit .gitattributes",
                "Edit .mailmap",
                "Sparse Working Copy",
                "Git maintenance",
                "Repository settings...",
            ] {
                disabled_item(ui, item);
            }
            ui.separator();
            if ui
                .add_enabled(has_repo, egui::Button::new("Close (go to Dashboard)"))
                .clicked()
            {
                actions.push(Action::CloseRepo);
                ui.close();
            }
        });
        disabled_menu(
            ui,
            "Commands",
            &[
                "Commit...",
                "Undo last commit...",
                "Pull/Fetch...",
                "Push...",
                "Manage stashes...",
                "Reset changes...",
                "Clean working directory...",
                "",
                "Create branch...",
                "Delete branch...",
                "Checkout branch...",
                "Merge branches...",
                "Rebase...",
                "Solve merge conflicts...",
                "",
                "Create tag...",
                "Delete tag...",
                "",
                "Cherry pick...",
                "Archive revision...",
                "Checkout revision...",
                "Bisect...",
                "Show reflog...",
                "",
                "Format patch...",
                "Apply patch...",
                "View patch file...",
            ],
        );
        disabled_menu(ui, "Plugins", &["Plugins settings..."]);
        disabled_menu(
            ui,
            "Tools",
            &[
                "Git bash",
                "Git GUI",
                "GitK",
                "",
                "Git command log",
                "",
                "Settings...",
            ],
        );
        ui.menu_button("Help", |ui| {
            disabled_item(ui, "User manual");
            disabled_item(ui, "Changelog");
            ui.separator();
            disabled_item(ui, "Translate");
            ui.separator();
            disabled_item(ui, "Donate");
            disabled_item(ui, "Report an issue");
            disabled_item(ui, "Check for updates");
            if ui.button("About").clicked() {
                actions.push(Action::About);
                ui.close();
            }
        });
    });
}

/// The toolbar, in the order of `FormBrowse.axaml` (Refresh, layout toggles, submodules,
/// worktrees, working directory, branch, pull, push, commit, stash, explorer, shell, settings).
pub(crate) fn toolbar(ui: &mut Ui, app: &mut GitExtApp, actions: &mut Vec<Action>) {
    let has_repo = app.repo.is_some();
    let work_dir = app
        .repo
        .as_ref()
        .map(|r| r.info.work_tree.display().to_string());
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
        ui.add_enabled_ui(false, |ui| {
            widgets::toolbar_button(ui, Icon::Diff, "Toggle split view layout");
            widgets::toolbar_button(ui, Icon::CommitSummary, "Commit info position");
        });
        widgets::toolbar_separator(ui);
        ui.add_enabled_ui(false, |ui| {
            widgets::toolbar_button(ui, Icon::Submodules, "Submodules");
            widgets::toolbar_button(ui, Icon::Worktree, "Worktrees");
        });
        if let Some(dir) = work_dir.as_deref() {
            ui.add_enabled_ui(false, |ui| {
                widgets::toolbar_button_text(ui, Icon::FolderOpen, dir, "Working directory");
            });
        }
        if let Some(branch) = branch.as_deref() {
            ui.add_enabled_ui(false, |ui| {
                widgets::toolbar_button_text(ui, Icon::Branch, branch, "Current branch");
            });
        }
        widgets::toolbar_separator(ui);
        ui.add_enabled_ui(false, |ui| {
            widgets::toolbar_button(ui, Icon::Pull, "Pull");
            widgets::toolbar_button(ui, Icon::Push, "Push");
            widgets::toolbar_button_text(ui, Icon::CommitClean, "Commit", "Commit changes");
            widgets::toolbar_button(ui, Icon::Stash, "Manage stashes");
        });
        widgets::toolbar_separator(ui);
        ui.add_enabled_ui(false, |ui| {
            widgets::toolbar_button(ui, Icon::FileExplorer, "Browse in file explorer");
            widgets::toolbar_button(ui, Icon::Console, "Git bash");
            widgets::toolbar_button(ui, Icon::Settings, "Settings");
        });
    });
}

/// A one-line status bar: loading progress on the left, the working tree on the right.
pub(crate) fn status_bar(ui: &mut Ui, app: &GitExtApp) {
    ui.horizontal_centered(|ui| {
        ui.add_space(6.0);
        let text = match app.repo.as_ref().map(|r| (&r.state, r.commit_count())) {
            None => "Ready".to_owned(),
            Some((LoadState::Loading, n)) => format!("Loading… {n} commits"),
            Some((LoadState::Finished { count, .. }, _)) => {
                if *count == 1 {
                    "1 commit".to_owned()
                } else {
                    format!("{count} commits")
                }
            }
            Some((LoadState::Failed(e), n)) => format!("Loading failed after {n} commits: {e}"),
        };
        ui.label(text);
        if let Some(r) = &app.repo {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(r.info.work_tree.display().to_string())
                        .color(palette().text_muted),
                );
            });
        }
    });
}

/// The main area: start page, or repository tree + grid + tabs.
pub(crate) fn content(ui: &mut Ui, app: &mut GitExtApp, actions: &mut Vec<Action>) {
    if app.repo.is_none() {
        start_page(ui, app, actions);
        return;
    }
    let show_left = app.show_left_panel;
    if show_left {
        widgets::splitter_panel(
            ui,
            Panel::left("repo_objects")
                .default_size(metrics::LEFT_PANEL_WIDTH)
                .frame(widgets::section_frame().outer_margin(egui::Margin {
                    right: metrics::CONTENT_MARGIN as i8,
                    ..Default::default()
                })),
            |ui| {
                if let Some(r) = &app.repo
                    && let Some(id) = left_panel::show(ui, r)
                {
                    actions.push(Action::GoTo(id));
                }
            },
        );
    }
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(ui, |ui| {
            let default_h = (ui.available_height() * 0.5).max(metrics::REVISION_GRID_HEIGHT);
            widgets::splitter_panel(
                ui,
                Panel::top("revision_grid")
                    .default_size(default_h)
                    .size_range(60.0..=f32::INFINITY)
                    .frame(widgets::section_frame().outer_margin(egui::Margin {
                        bottom: metrics::CONTENT_MARGIN as i8,
                        ..Default::default()
                    })),
                |ui| {
                    if let Some(r) = &mut app.repo {
                        grid::show(ui, r, &mut app.grid);
                    }
                },
            );
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| tabs(ui, app, actions));
        });
}

/// One tab header (icon and text), 23 high.
fn tab_header(ui: &mut Ui, icon: Icon, text: &str, selected: bool) -> Response {
    let p = palette();
    let font = FontId::new(metrics::UI_FONT_SIZE, FontFamily::Proportional);
    let enabled = ui.is_enabled();
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, p.text);
    let width = 8.0 + 16.0 + 4.0 + galley.size().x.ceil() + 8.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 23.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Tab, enabled, selected, text));
    let painter = ui.painter();
    let body = if selected {
        rect
    } else {
        Rect::from_min_max(rect.min + vec2(0.0, 2.0), rect.max)
    };
    let fill = if selected {
        p.panel_bg
    } else {
        theme::lerp(p.window_bg, Color32::BLACK, 0.04)
    };
    painter.rect_filled(body, 0.0, fill);
    painter.rect_stroke(body, 0.0, Stroke::new(1.0, p.border), StrokeKind::Inside);
    if selected {
        // The selected tab joins the page frame below.
        painter.line_segment(
            [
                body.left_bottom() + vec2(1.0, 0.0),
                body.right_bottom() - vec2(1.0, 0.0),
            ],
            Stroke::new(1.0, p.panel_bg),
        );
    }
    let icon_rect = Rect::from_min_size(
        pos2(body.left() + 8.0, body.center().y - 8.0),
        vec2(16.0, 16.0),
    );
    painter.image(
        icons::texture(ui.ctx(), icon).id(),
        icon_rect,
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        if enabled {
            Color32::WHITE
        } else {
            Color32::from_white_alpha(90)
        },
    );
    painter.galley(
        pos2(
            icon_rect.right() + 4.0,
            body.center().y - galley.size().y / 2.0,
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

/// Tab strip (Commit, Diff, File tree) and the page of the selected tab.
fn tabs(ui: &mut Ui, app: &mut GitExtApp, actions: &mut Vec<Action>) {
    Panel::top("tab_strip")
        .exact_size(24.0)
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(2.0);
                tab_header(ui, Icon::CommitSummary, "Commit", true);
                ui.add_enabled_ui(false, |ui| {
                    tab_header(ui, Icon::Diff, "Diff", false);
                    tab_header(ui, Icon::FileTree, "File tree", false);
                });
            });
        });
    egui::CentralPanel::default()
        .frame(widgets::section_frame())
        .show(ui, |ui| {
            if let Some(r) = &app.repo
                && let Some(id) = commit_info::show(ui, r)
            {
                actions.push(Action::GoTo(id));
            }
        });
}

/// The start page shown while no repository is open.
fn start_page(ui: &mut Ui, app: &GitExtApp, actions: &mut Vec<Action>) {
    egui::Frame::NONE
        .fill(palette().panel_bg)
        .stroke(Stroke::new(1.0, palette().border))
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.label(RichText::new("Git Extensions").size(20.0));
            ui.add_space(12.0);
            let open = ui
                .horizontal(|ui| {
                    ui.add(icons::image(ui.ctx(), Icon::OpenRepo));
                    ui.link("Open repository...")
                })
                .inner;
            if open.clicked() {
                actions.push(Action::OpenDialog);
            }
            ui.add_space(16.0);
            ui.label(RichText::new("Recent repositories").strong());
            ui.add_space(4.0);
            if app.recent.paths().is_empty() {
                ui.label(RichText::new("No recent repositories").color(palette().text_muted));
            }
            for path in app.recent.paths() {
                let text = path.display().to_string();
                let r = ui
                    .horizontal(|ui| {
                        ui.add(icons::image(ui.ctx(), Icon::RecentRepos));
                        ui.link(&text)
                    })
                    .inner;
                if r.clicked() {
                    actions.push(Action::OpenPath(path.clone()));
                }
            }
            let _ = Align2::LEFT_TOP;
        });
}
