//! The "Commit" tab: header and message of the selected revision, like GE's `CommitInfo`.
//!
//! Header lines and labels follow `CommitDataHeaderRenderer.Render`: Author, Date (or Author date
//! plus Committer and Commit date when they differ), Commit hash, Children, Parents. Parent and
//! child ids are shown abbreviated and are links that select that commit.

use egui::{Align, Layout, RichText, Sense, Ui, vec2};
use gitext_git::{ObjectId, Revision};
use gitext_ui::theme::{metrics, palette};

use crate::fmt;
use crate::repo::RepoView;

/// Number of hex digits of an abbreviated id in the header (`ObjectId.ToShortString`).
pub const SHORT_ID_LEN: usize = 8;

/// The full message of a commit: subject, blank line, body.
pub fn full_message(rev: &Revision) -> String {
    match rev.body.as_deref().map(str::trim_end) {
        Some(body) if !body.is_empty() => format!("{}\n\n{}", rev.subject, body),
        _ => rev.subject.clone(),
    }
}

fn person(name: &str, email: &str) -> String {
    format!("{name} <{email}>")
}

fn label_cell(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(palette().text));
}

fn id_links(ui: &mut Ui, ids: &[ObjectId], goto: &mut Option<ObjectId>) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for id in ids {
            let r = ui.add(
                egui::Label::new(RichText::new(id.short(SHORT_ID_LEN)).color(palette().link))
                    .sense(Sense::click()),
            );
            if r.on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(id.to_hex())
                .clicked()
            {
                *goto = Some(*id);
            }
        }
    });
}

/// Draw the commit info of the selection. Returns a commit the user asked to go to (parent link).
pub fn show(ui: &mut Ui, view: &RepoView) -> Option<ObjectId> {
    let mut goto = None;
    let Some(rev) = view.selected_revision() else {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.label(RichText::new("No revision selected").color(palette().text_muted));
        });
        return None;
    };
    // The list holds the body only for recent commits; the loader fetches the full message.
    let full = view.detail.full(&rev.id);
    let message = full_message(full.unwrap_or(rev));
    let now = fmt::now_unix();
    let same_author = rev.author == rev.committer && rev.author_email == rev.committer_email;
    let same_date = rev.author_time == rev.commit_time;
    let children = view.children_of(&rev.id);

    egui::ScrollArea::both()
        .id_salt("commit_info_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(4.0);
            egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(8, 0))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(12.0, 2.0);
                    egui::Grid::new("commit_header")
                        .num_columns(2)
                        .spacing(vec2(12.0, 2.0))
                        .show(ui, |ui| {
                            label_cell(ui, "Author:");
                            ui.label(person(&rev.author, &rev.author_email));
                            ui.end_row();

                            label_cell(ui, if same_date { "Date:" } else { "Author date:" });
                            ui.label(fmt::relative_and_full(now, rev.author_time));
                            ui.end_row();

                            if !same_author {
                                label_cell(ui, "Committer:");
                                ui.label(person(&rev.committer, &rev.committer_email));
                                ui.end_row();
                            }
                            if !same_date {
                                label_cell(ui, "Commit date:");
                                ui.label(fmt::relative_and_full(now, rev.commit_time));
                                ui.end_row();
                            }

                            label_cell(ui, "Commit hash:");
                            ui.label(RichText::new(rev.id.to_hex()).monospace());
                            ui.end_row();

                            if !children.is_empty() {
                                label_cell(
                                    ui,
                                    if children.len() == 1 {
                                        "Child:"
                                    } else {
                                        "Children:"
                                    },
                                );
                                id_links(ui, &children, &mut goto);
                                ui.end_row();
                            }
                            if !rev.parents.is_empty() {
                                label_cell(
                                    ui,
                                    if rev.parents.len() == 1 {
                                        "Parent:"
                                    } else {
                                        "Parents:"
                                    },
                                );
                                id_links(ui, &rev.parents, &mut goto);
                                ui.end_row();
                            }
                        });
                    ui.add_space(8.0);
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.label(RichText::new(message).size(metrics::UI_FONT_SIZE));
                    });
                });
        });
    goto
}
