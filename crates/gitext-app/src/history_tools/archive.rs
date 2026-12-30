//! GE's `FormArchive`: the revision, what of it, and the format. "Save as..." asks for the file
//! and, unlike the desktop's file chooser, needs its own question before one is replaced.

use gitext_i18n::{tr, trf};
use std::path::PathBuf;

use egui::{Context, Ui, vec2};
use gitext_git::{
    ArchiveFilter, ArchiveFormat, ArchiveOptions, ObjectId, Revision, suggested_archive_name,
};
use gitext_ui::theme::palette;
use gitext_ui::{Icon, widgets};

use super::commit_list::CommitList;
use super::path_field::{Kind, PathField};
use super::{Asked, Work, button, button_row, show_message};
use crate::artificial::is_artificial;
use crate::branch_dialogs::group;
use crate::dialogs;
use crate::repo::RepoView;
use crate::sequencer_dialogs::summary;

const WIDTH: f32 = 620.0;
const PICKER_WIDTH: f32 = 720.0;

/// The "Save archive as" box.
struct Save {
    field: PathField,
    /// The file exists: "Replace it?".
    confirm: Option<PathBuf>,
}

/// Which revision the chooser is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Picking {
    Revision,
    Base,
}

pub(crate) struct ArchiveDialog {
    /// None until the repository says what HEAD is.
    revision: Option<ObjectId>,
    base: Option<ObjectId>,
    specific: bool,
    paths: String,
    since: bool,
    format: ArchiveFormat,
    picking: Option<(Picking, CommitList)>,
    save: Option<Save>,
    message: Option<(&'static str, String, Icon)>,
}

impl ArchiveDialog {
    pub(crate) fn new(revision: Option<ObjectId>, base: Option<ObjectId>) -> Self {
        let base = base.filter(|&id| !is_artificial(id));
        Self {
            revision: revision.filter(|&id| !is_artificial(id)),
            since: base.is_some(),
            base,
            specific: false,
            paths: String::new(),
            format: ArchiveFormat::Zip,
            picking: None,
            save: None,
            message: None,
        }
    }

    pub(super) fn show(&mut self, ctx: &Context, repo: &RepoView, asked: &mut Asked) {
        if self.revision.is_none() {
            self.revision = repo.refs.as_ref().and_then(|r| r.head.id);
        }
        let chosen = self.revision.and_then(|id| commit_of(repo, id));
        let base = self.base.and_then(|id| commit_of(repo, id));
        let mut save = false;
        let ((), close) = dialogs::dialog(ctx, "archive_dialog", tr("Archive"), WIDTH, |ui| {
            ui.label(tr("This revision will be archived:"));
            match chosen {
                Some(commit) => summary(ui, commit),
                None => {
                    ui.label(match self.revision {
                        Some(id) => crate::commit_info::labelled_hash(id),
                        None => tr("No revision").to_owned(),
                    });
                }
            }
            if ui.button(tr("Choose another revision:")).clicked() {
                let selected = self.revision.into_iter().collect();
                self.picking = Some((Picking::Revision, CommitList::new(selected)));
            }
            group(ui, tr("Filter files"), |ui| {
                if ui
                    .checkbox(&mut self.specific, tr("Archive specific paths only"))
                    .changed()
                    && self.specific
                {
                    self.since = false;
                }
                if self.specific {
                    let label = ui
                        .label(tr("Paths, relative to the repository (separate each new path by new line):"))
                        .id;
                    ui.add(
                        egui::TextEdit::multiline(&mut self.paths)
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(label);
                }
                let text = tr(
                    "Take the files that have changed from the revision above to this one \
                            and archive only those",
                );
                if ui.checkbox(&mut self.since, text).changed() && self.since {
                    self.specific = false;
                }
                if self.since {
                    match (self.base, base) {
                        (_, Some(commit)) => base_box(ui, commit),
                        (Some(id), None) => {
                            ui.label(id.short(10));
                        }
                        (None, None) => {
                            ui.label(tr("No revision to compare with"));
                        }
                    }
                    if ui
                        .button(tr("Choose revision to compare with first:"))
                        .clicked()
                    {
                        let selected = self.base.into_iter().collect();
                        self.picking = Some((Picking::Base, CommitList::new(selected)));
                    }
                }
            });
            group(ui, tr("Archive format"), |ui| {
                ui.horizontal(|ui| {
                    widgets::radio_value(ui, &mut self.format, ArchiveFormat::Zip, "zip"); // untranslated
                    widgets::radio_value(ui, &mut self.format, ArchiveFormat::Tar, "tar"); // untranslated
                });
            });
            button_row(ui, |ui| {
                save = button(ui, tr("Save as..."), self.revision.is_some()).clicked();
            });
        });
        let mut busy_above = show_message(ctx, &mut self.message);
        if save && let Some(revision) = self.revision {
            match self.filter() {
                Ok(filter) => {
                    let name = suggested_archive_name(&repo.root(), revision, &filter, self.format);
                    // Beside the repository, not in it: an archive is no change of it.
                    let root = repo.root();
                    let folder = root.parent().unwrap_or(&root);
                    let path = folder.join(name).to_string_lossy().into_owned();
                    self.save = Some(Save {
                        field: PathField::new(path),
                        confirm: None,
                    });
                }
                Err(e) => self.message = Some((tr("Archive"), e.to_owned(), Icon::Warning)),
            }
            ctx.request_repaint();
            busy_above = true;
        }
        busy_above |= self.picker(ctx, repo);
        busy_above |= self.save_box(ctx, repo, asked);
        if !busy_above {
            asked.close |= close;
        }
    }

    /// What of the revision is archived, or why that cannot be.
    fn filter(&self) -> Result<ArchiveFilter, &'static str> {
        if self.specific {
            let paths: Vec<PathBuf> = self
                .paths
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(PathBuf::from)
                .collect();
            return if paths.is_empty() {
                Err(tr("Enter at least one path to archive."))
            } else {
                Ok(ArchiveFilter::Paths(paths))
            };
        }
        if self.since {
            return match self.base {
                Some(base) => Ok(ArchiveFilter::ChangedSince(base.to_hex().to_string())),
                None => Err(tr("You need to choose a target revision.")),
            };
        }
        Ok(ArchiveFilter::All)
    }

    /// The chooser of a revision. Returns whether it is up.
    fn picker(&mut self, ctx: &Context, repo: &RepoView) -> bool {
        let Some((picking, list)) = &mut self.picking else {
            return false;
        };
        let picking = *picking;
        let mut done = None;
        let ((), close) = dialogs::dialog(
            ctx,
            "choose_commit_dialog",
            tr("Choose revision"),
            PICKER_WIDTH,
            |ui| {
                let double = list.show(ui, repo, "choose_commit", false, 320.0);
                button_row(ui, |ui| {
                    if button(ui, tr("Cancel"), true).clicked() {
                        done = Some(None);
                    }
                    let picked = list.selected.first().copied();
                    if button(ui, tr("OK"), picked.is_some()).clicked() || double {
                        done = Some(picked);
                    }
                });
            },
        );
        if let Some(chosen) = done.or_else(|| close.then_some(None)) {
            if let Some(id) = chosen {
                match picking {
                    Picking::Revision => self.revision = Some(id),
                    Picking::Base => self.base = Some(id),
                }
            }
            self.picking = None;
            ctx.request_repaint();
        }
        true
    }

    /// "Save archive as". Returns whether it is up.
    fn save_box(&mut self, ctx: &Context, repo: &RepoView, asked: &mut Asked) -> bool {
        let Some(save) = &mut self.save else {
            return false;
        };
        let root = repo.root();
        let confirming = save.confirm.clone();
        let mut chosen = None;
        let mut cancel = false;
        let ((), close) = dialogs::dialog(
            ctx,
            "save_archive_dialog",
            tr("Save archive as"),
            WIDTH,
            |ui| {
                let field = save.field.show(
                    ui,
                    tr("File:"),
                    40.0,
                    Kind::Save,
                    "archive_folders",
                    &root,
                    tr("Browse for the folder"),
                );
                button_row(ui, |ui| {
                    cancel = button(ui, tr("Cancel"), true).clicked();
                    let path = save.field.path(&root);
                    if button(ui, tr("Save"), path.is_some()).clicked() || field.picked {
                        chosen = path;
                    }
                });
            },
        );
        let mut write = None;
        if let Some(path) = chosen
            && confirming.is_none()
        {
            if path.is_dir() {
                self.message = Some((
                    tr("Archive"),
                    trf("{0} is a folder.", &[&path.display()]),
                    Icon::Warning,
                ));
            } else if path.exists() {
                save.confirm = Some(path);
            } else {
                write = Some(path);
            }
            ctx.request_repaint();
        }
        if let Some(path) = confirming {
            let text = trf("{0} already exists. Replace it?", &[&path.display()]);
            let answer = dialogs::choose(
                ctx,
                tr("Archive"),
                &text,
                Icon::Warning,
                None,
                &[(tr("Replace"), true), (tr("Cancel"), true)],
                1,
            );
            if let Some(answer) = answer {
                save.confirm = None;
                if answer == Some(0) {
                    write = Some(path);
                }
                ctx.request_repaint();
            }
        } else if cancel || close {
            self.save = None;
            ctx.request_repaint();
        }
        if let Some(output) = write {
            self.save = None;
            if let (Some(revision), Ok(filter)) = (self.revision, self.filter()) {
                asked.work = Some(Work::Archive(ArchiveOptions {
                    revision: revision.to_hex().to_string(),
                    format: self.format,
                    filter,
                    output,
                }));
            }
        }
        true
    }
}

fn commit_of(repo: &RepoView, id: ObjectId) -> Option<&Revision> {
    repo.index_of(&id).map(|i| &repo.revisions[i])
}

/// The revision to compare with, as GE shows it.
fn base_box(ui: &mut Ui, commit: &Revision) {
    egui::Frame::NONE
        .fill(palette().panel_bg)
        .stroke(egui::Stroke::new(1.0, palette().border))
        .inner_margin(egui::Margin::same(6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(6.0, 2.0);
            ui.label(commit.id.short(10));
            ui.add(egui::Label::new(commit.subject.as_str()).truncate());
            ui.label(crate::branch_dialogs::captioned(
                tr("Author:"),
                &commit.author,
            ));
            let date = crate::fmt::relative_date(crate::fmt::now_unix(), commit.commit_time);
            let caption = trf("{0:Commit date|Commit dates}", &[&1]);
            ui.label(format!("{caption}:  {date}"));
        });
}
