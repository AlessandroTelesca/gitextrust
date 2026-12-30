//! The "Commit" tab: header and message of the selected revision, like GE's `CommitInfo`.
//!
//! Header lines and labels follow `CommitDataHeaderRenderer.Render`: Author, Date (or Author date
//! plus Committer and Commit date when they differ), Commit hash, Children, Parents. Parent and
//! child ids are shown abbreviated and are links that select that commit.
//!
//! Layout values come from `src/app/GitUI.Avalonia/CommitInfo/`:
//!
//! * `CommitInfo.axaml`: the header sits at `Margin="8,8,16,8"`; the message is a `Border`
//!   (`pnlCommitMessage`) with `Padding="8"` on `GitExtensionsCommitMessageBackgroundBrush`, in a
//!   `ScrollViewer` with the horizontal bar disabled (the message wraps).
//! * `CommitInfoHeader.axaml`: `rtbRevisionHeader` has `LineHeight="15"` and `TextWrapping="NoWrap"`.
//!   An `AvatarControl` column (`Margin="0,0,8,0"`) precedes it; it is not ported.
//! * `Compat/AvaloniaThemeResources.cs:127`: the message background is the window colour darkened
//!   by 4 % (white becomes `#F5F5F5`).
//! * `CommitDataHeaderRenderer.Render` + `TabbedHeaderRenderStyleProvider`: captions are left
//!   aligned, the values start at the widest caption plus two spaces, and the hash is plain UI-font
//!   text.

use egui::{Color32, FontId, Frame, Margin, RichText, Sense, Ui, vec2};
use gitext_git::{ObjectId, Revision};
use gitext_i18n::{tr, trf};
use gitext_ui::theme::{metrics, palette};

use crate::artificial::{Artificial, is_artificial};
use crate::fmt;
use crate::repo::RepoView;
use crate::tag_notes::TagNote;

/// Number of hex digits of an abbreviated id in the header (`ObjectId.ToShortString`).
pub const SHORT_ID_LEN: usize = 8;

/// `CommitInfoHeader.axaml`: `LineHeight="15"`.
const LINE_HEIGHT: f32 = 15.0;
/// `CommitInfo.axaml`: header `Margin="8,8,16,8"` (left, top, right, bottom).
const HEADER_MARGIN: Margin = Margin {
    left: 8,
    top: 8,
    right: 16,
    bottom: 8,
};
/// `CommitInfo.axaml`: `pnlCommitMessage` `Padding="8"`.
const MESSAGE_PADDING: i8 = 8;
/// The captions that decide the width of the caption column (`TabbedHeaderRenderStyleProvider`
/// measures every caption, with the plural "Children"/"Parents" as the longest forms).
/// A caption as GE makes it of one of its "{0:Child|Children}" texts.
fn counted(template: &str, count: usize) -> String {
    format!("{}:", trf(template, &[&count]))
}

/// "Commit hash:  <id>", as several dialogs name a commit.
pub(crate) fn labelled_hash(id: ObjectId) -> String {
    format!(
        "{}  {}",
        counted("{0:Commit hash|Commit hashes}", 1),
        id.to_hex()
    )
}

/// Every caption the header can have, in the chosen language.
fn captions() -> [String; 10] {
    [
        tr("Date:").to_owned(),
        counted("{0:Child|Children}", 1),
        counted("{0:Child|Children}", 2),
        counted("{0:Parent|Parents}", 1),
        counted("{0:Parent|Parents}", 2),
        counted("{0:Author|Authors}", 1),
        counted("{0:Author date|Author dates}", 1),
        tr("Committer:").to_owned(),
        counted("{0:Commit date|Commit dates}", 1),
        counted("{0:Commit hash|Commit hashes}", 1),
    ]
}

/// The full message of a commit as GE shows it: `revision.Body ?? revision.Subject`
/// (`CommitInfo.axaml.cs:433`). [`Revision::body`] already holds the whole message (git's `%B`,
/// subject included), so it must not be prefixed with the subject again. It is `None` for
/// single-line messages and for old commits whose body the log reader dropped; the detail loader
/// re-reads the selected commit with all bodies kept.
pub fn full_message(rev: &Revision) -> String {
    match rev.body.as_deref().map(str::trim_end) {
        Some(body) if !body.is_empty() => body.to_owned(),
        _ => rev.subject.clone(),
    }
}

fn person(name: &str, email: &str) -> String {
    format!("{name} <{email}>")
}

/// Width of the caption column: the widest caption, as shown, plus two spaces.
fn caption_width(ui: &Ui) -> f32 {
    let font = FontId::proportional(metrics::UI_FONT_SIZE);
    let measure = |text: &str| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER)
            .size()
            .x
    };
    let widest = captions().iter().map(|c| measure(c)).fold(0.0, f32::max);
    (widest + measure("  ")).ceil()
}

/// One header row, exactly [`LINE_HEIGHT`] tall: the caption at the left edge and the value
/// starting at `value_x`.
fn header_row(ui: &mut Ui, value_x: f32, caption: &str, value: impl FnOnce(&mut Ui)) {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), LINE_HEIGHT), Sense::hover());
    let cell = |ui: &mut Ui, x0: f32, x1: f32, content: &mut dyn FnMut(&mut Ui)| {
        let rect = egui::Rect::from_min_max(
            egui::pos2(row.left() + x0, row.top()),
            egui::pos2(
                (row.left() + x1).min(row.right()).max(row.left() + x0),
                row.bottom(),
            ),
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
                content(ui);
            },
        );
    };
    cell(ui, 0.0, value_x, &mut |ui| {
        ui.add(egui::Label::new(RichText::new(caption).color(palette().text)).extend());
    });
    let mut value = Some(value);
    cell(ui, value_x, f32::MAX, &mut |ui| {
        if let Some(v) = value.take() {
            v(ui);
        }
    });
}

/// A plain text value.
fn text_value(ui: &mut Ui, text: impl Into<String>) {
    ui.add(egui::Label::new(RichText::new(text.into()).color(palette().text)).extend());
}

/// How a link names a commit: its abbreviated id, or the name of an artificial one.
fn link_text(id: ObjectId) -> String {
    Artificial::of(id).map_or_else(|| id.short(SHORT_ID_LEN), |a| a.subject().to_owned())
}

/// Abbreviated ids as links, separated by a space (`RenderObjectIds`).
fn id_links(ui: &mut Ui, ids: &[ObjectId], goto: &mut Option<ObjectId>) {
    for id in ids {
        let mut r = ui.add(
            egui::Label::new(
                RichText::new(link_text(*id))
                    .color(palette().link)
                    .underline(),
            )
            .extend()
            .sense(Sense::click()),
        );
        r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
        if !is_artificial(*id) {
            r = r.on_hover_text(id.to_hex());
        }
        if r.clicked() {
            *goto = Some(*id);
        }
    }
}

/// Draw the commit info of the selection. Returns a commit the user asked to go to (parent link).
pub fn show(ui: &mut Ui, view: &RepoView) -> Option<ObjectId> {
    let Some(rev) = view.selected_revision() else {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.label(RichText::new(tr("No revision selected")).color(palette().text_muted));
        });
        return None;
    };
    // The list holds the body only for recent commits; the loader fetches the full message.
    let full = view.detail.full(&rev.id);
    let message = full_message(full.unwrap_or(rev));
    let children = view.children_of(&rev.id);
    if is_artificial(rev.id) {
        // It would be committed by the configured user.
        let (name, email) = view.user();
        let mut rev = rev.clone();
        (rev.author, rev.author_email) = (name.into(), email.into());
        (rev.committer, rev.committer_email) = (name.into(), email.into());
        return show_revision(ui, &rev, message, &children);
    }
    show_with_tags(ui, rev, message, &children, view.tag_notes.notes())
}

/// Draw the header and `message` of `rev`. Returns a commit the user asked to go to. An
/// artificial commit has no date and no hash (`CommitDataHeaderRenderer`).
pub(crate) fn show_revision(
    ui: &mut Ui,
    rev: &Revision,
    message: String,
    children: &[ObjectId],
) -> Option<ObjectId> {
    show_with_tags(ui, rev, message, children, &[])
}

/// [`show_revision`] with the messages of the commit's annotated tags below its message.
fn show_with_tags(
    ui: &mut Ui,
    rev: &Revision,
    message: String,
    children: &[ObjectId],
    tags: &[TagNote],
) -> Option<ObjectId> {
    let mut goto = None;
    let now = fmt::now_unix();
    let same_author = rev.author == rev.committer && rev.author_email == rev.committer_email;
    let same_date = rev.author_time == rev.commit_time;
    let real = !is_artificial(rev.id);
    let value_x = caption_width(ui);
    // `CommitInfo.axaml:42-46`: the grid is `HorizontalAlignment="Left"`, so the message panel is
    // only as wide as the wider of the header and the (wrapped) message.
    let font = FontId::proportional(metrics::UI_FONT_SIZE);
    let painter = ui.painter().clone();
    let measure = |text: &str, wrap: f32| {
        painter
            .layout(text.to_owned(), font.clone(), Color32::PLACEHOLDER, wrap)
            .size()
            .x
    };
    let mut value_w = measure(&person(&rev.author, &rev.author_email), f32::INFINITY);
    if real {
        value_w = value_w
            .max(measure(&rev.id.to_hex(), f32::INFINITY))
            .max(measure(
                &fmt::relative_and_full(now, rev.author_time),
                f32::INFINITY,
            ));
    }
    if !same_author {
        value_w = value_w.max(measure(
            &person(&rev.committer, &rev.committer_email),
            f32::INFINITY,
        ));
    }
    if !same_date {
        value_w = value_w.max(measure(
            &fmt::relative_and_full(now, rev.commit_time),
            f32::INFINITY,
        ));
    }
    for ids in [children, &rev.parents[..]] {
        // Abbreviated ids with a 4 px gap each (`header_row` item spacing).
        let w: f32 = ids
            .iter()
            .map(|&id| measure(&link_text(id), f32::INFINITY) + 4.0)
            .sum();
        value_w = value_w.max(w);
    }
    let header_w =
        f32::from(HEADER_MARGIN.left) + value_x + value_w.ceil() + f32::from(HEADER_MARGIN.right);

    let area = egui::ScrollArea::vertical()
        .id_salt("commit_info_scroll")
        .auto_shrink([false, false]);
    gitext_ui::widgets::scroll_area(ui, area, |ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        Frame::NONE.inner_margin(HEADER_MARGIN).show(ui, |ui| {
            header_row(ui, value_x, &counted("{0:Author|Authors}", 1), |ui| {
                text_value(ui, person(&rev.author, &rev.author_email));
            });
            if real {
                header_row(
                    ui,
                    value_x,
                    &if same_date {
                        tr("Date:").to_owned()
                    } else {
                        counted("{0:Author date|Author dates}", 1)
                    },
                    |ui| text_value(ui, fmt::relative_and_full(now, rev.author_time)),
                );
            }
            if !same_author {
                header_row(ui, value_x, tr("Committer:"), |ui| {
                    text_value(ui, person(&rev.committer, &rev.committer_email));
                });
            }
            if !same_date {
                header_row(
                    ui,
                    value_x,
                    &counted("{0:Commit date|Commit dates}", 1),
                    |ui| {
                        text_value(ui, fmt::relative_and_full(now, rev.commit_time));
                    },
                );
            }
            if real {
                header_row(
                    ui,
                    value_x,
                    &counted("{0:Commit hash|Commit hashes}", 1),
                    |ui| {
                        text_value(ui, rev.id.to_hex());
                    },
                );
            }
            if !children.is_empty() {
                let caption = counted("{0:Child|Children}", children.len());
                header_row(ui, value_x, &caption, |ui| {
                    id_links(ui, children, &mut goto);
                });
            }
            if !rev.parents.is_empty() {
                let caption = counted("{0:Parent|Parents}", rev.parents.len());
                header_row(ui, value_x, &caption, |ui| {
                    id_links(ui, &rev.parents, &mut goto);
                });
            }
        });
        let pad = 2.0 * f32::from(MESSAGE_PADDING);
        let max_inner = (ui.available_width() - pad).max(0.0);
        let message_w = measure(&message, max_inner).ceil();
        let inner_width = (header_w - pad).max(message_w).min(max_inner);
        Frame::NONE
            .fill(palette().commit_message_bg)
            .inner_margin(Margin::same(MESSAGE_PADDING))
            .show(ui, |ui| {
                ui.set_width(inner_width);
                ui.add(
                    egui::Label::new(
                        RichText::new(message)
                            .size(metrics::UI_FONT_SIZE)
                            .color(palette().text),
                    )
                    .wrap(),
                );
            });
        for (name, text) in tags {
            Frame::NONE
                .inner_margin(Margin::same(MESSAGE_PADDING))
                .show(ui, |ui| {
                    ui.add(egui::Label::new(format!("{name}: {text}")).wrap());
                });
        }
    });
    goto
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rev(subject: &str, body: Option<&str>) -> Revision {
        Revision {
            id: ObjectId::from_hex(&[b'a'; 40]).unwrap(),
            tree: ObjectId::from_hex(&[b'b'; 40]).unwrap(),
            parents: Vec::new(),
            rewritten_parents: None,
            author_time: 0,
            commit_time: 0,
            author: "A".into(),
            author_email: "a@x".into(),
            committer: "A".into(),
            committer_email: "a@x".into(),
            subject: subject.to_owned(),
            body: body.map(str::to_owned),
            has_multiline_message: body.is_some(),
            refs: Vec::new(),
            is_head: false,
        }
    }

    #[test]
    fn body_already_contains_the_subject_and_is_shown_alone() {
        let r = rev("Add readme", Some("Add readme\n\nExplains the project.\n"));
        assert_eq!(full_message(&r), "Add readme\n\nExplains the project.");
    }

    #[test]
    fn single_line_and_dropped_bodies_fall_back_to_the_subject() {
        assert_eq!(full_message(&rev("Just a subject", None)), "Just a subject");
        assert_eq!(full_message(&rev("Subject", Some("  \n"))), "Subject");
    }
}
