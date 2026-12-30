//! The "Copy to clipboard" submenu of a revision (GE's `CopyContextMenuItem`) and the "Copy
//! path(s)" one of a file (`CopyPathsToolStripMenuItem`).

use gitext_i18n::{tr, trf};
use std::path::Path;

use egui::Ui;
use gitext_git::{RefKind, Revision};
use gitext_ui::Icon;

use crate::commit_info::SHORT_ID_LEN;
use crate::fmt;
use crate::ui_chrome::{menu_item, menu_separator, submenu};

/// GE cuts the value shown beside a caption at this many characters.
const SHOWN: usize = 40;

/// A row that puts `value` on the clipboard.
fn copy_item(ui: &mut Ui, icon: Option<Icon>, text: &str, hint: Option<&str>, value: &str) {
    if menu_item(ui, icon, text, hint, true).clicked() {
        ui.ctx().copy_text(value.to_owned());
        ui.close();
    }
}

/// A caption with the start of its value beside it.
fn field(ui: &mut Ui, caption: &str, value: &str) {
    let line = value.lines().next().unwrap_or_default();
    let mut shown: String = line.chars().take(SHOWN).collect();
    if shown.len() < value.len() {
        shown.push('…');
    }
    copy_item(ui, None, caption, Some(&shown), value);
}

/// "Copy to clipboard" of `rev`, whose full commit message is `message`.
pub(crate) fn revision_submenu(ui: &mut Ui, rev: &Revision, message: &str) {
    submenu(ui, None, tr("Copy to clipboard"), |ui| {
        let names = |wanted: &[RefKind]| -> Vec<&str> {
            rev.refs
                .iter()
                .filter(|r| wanted.contains(&r.kind) && !r.is_remote_head())
                .map(|r| r.short_name())
                .collect()
        };
        let branches = names(&[RefKind::LocalBranch, RefKind::RemoteBranch]);
        let tags = names(&[RefKind::Tag]);
        for (heading, icon, names) in [
            (tr("Branches"), Icon::BranchLocal, &branches),
            (tr("Tags"), Icon::Tag, &tags),
        ] {
            if names.is_empty() {
                continue;
            }
            menu_item(ui, None, heading, None, false);
            for name in names {
                copy_item(ui, Some(icon), name, None, name);
            }
        }
        if !branches.is_empty() || !tags.is_empty() {
            menu_separator(ui);
        }
        let one = |template: &str| trf(template, &[&1]);
        field(ui, &one("{0:Commit hash|Commit hashes}"), &rev.id.to_hex());
        field(ui, tr("Short hash"), &rev.id.short(SHORT_ID_LEN));
        field(ui, &one("{0:Message|Messages}"), message);
        field(
            ui,
            &one("{0:Author|Authors}"),
            &format!("{} <{}>", rev.author, rev.author_email),
        );
        if rev.author_time == rev.commit_time {
            field(ui, tr("Date"), &fmt::full_date(rev.author_time));
        } else {
            field(
                ui,
                &one("{0:Author date|Author dates}"),
                &fmt::full_date(rev.author_time),
            );
            field(
                ui,
                &one("{0:Commit date|Commit dates}"),
                &fmt::full_date(rev.commit_time),
            );
        }
    });
}

/// "Copy path(s)" of the file `path` of the work tree at `work_tree`; a bare repository has
/// none, so there is no full path.
pub(crate) fn paths_submenu(ui: &mut Ui, work_tree: Option<&Path>, path: &Path) {
    submenu(ui, None, tr("Copy path(s)"), |ui| {
        if let Some(work_tree) = work_tree {
            let full = work_tree.join(path).display().to_string();
            copy_item(ui, None, tr("Copy full path"), None, &full);
        }
        let relative = path.display().to_string();
        copy_item(ui, None, tr("Copy relative path"), None, &relative);
    });
}
