//! GE's `FormFormatPatch`: a folder, the commits and "Create patch(es)".
//!
//! git overwrites patch files of the same name without a word, so they are written into a
//! folder of their own first, and moved once nothing is in the way or the user agreed to replace
//! what is. GE's "send by mail" needs the mail account's password and is left out.

use gitext_i18n::{tr, trf};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use egui::Context;
use gitext_git::{GitRunner, ObjectId, PatchSelection, format_patch};
use gitext_ui::Icon;

use super::commit_list::CommitList;
use super::path_field::{Kind, PathField};
use super::prefs::PatchPrefs;
use super::{Asked, button, button_row, show_message};
use crate::ConfigDir;
use crate::artificial::is_artificial;
use crate::config::{Prefs, remember};
use crate::dialogs;
use crate::ops::Target;
use crate::repo::RepoView;
use crate::sequencer_ops::error_text;

const WIDTH: f32 = 780.0;

/// A folder of this program's own, removed with everything in it.
struct Staging(PathBuf);

impl Staging {
    fn new() -> io::Result<Self> {
        let base = std::env::temp_dir();
        for n in 0..1000 {
            let dir = base.join(format!("gitextrust-patches-{}-{n}", std::process::id()));
            match fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => return Ok(Self(dir)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Patches made, waiting to go into their folder.
struct Made {
    staging: Staging,
    names: Vec<OsString>,
    folder: PathBuf,
}

impl Made {
    fn new(
        runner: &GitRunner,
        selection: &PatchSelection,
        folder: PathBuf,
    ) -> Result<Self, String> {
        let staging = Staging::new().map_err(|e| e.to_string())?;
        let files = format_patch(runner, selection, &staging.0).map_err(|e| error_text(&e))?;
        let names = files
            .iter()
            .filter_map(|f| f.file_name().map(OsString::from))
            .collect();
        Ok(Self {
            staging,
            names,
            folder,
        })
    }

    /// The names that a file of the folder has already.
    fn taken(&self) -> Vec<String> {
        self.names
            .iter()
            .filter(|name| self.folder.join(name).symlink_metadata().is_ok())
            .map(|name| name.to_string_lossy().into_owned())
            .collect()
    }

    /// Put the patches into the folder, replacing what has their names. Returns their paths.
    fn keep(&self) -> io::Result<Vec<PathBuf>> {
        fs::create_dir_all(&self.folder)?;
        let mut written = Vec::new();
        for name in &self.names {
            let to = self.folder.join(name);
            // Not through a link: it is the name that is replaced.
            if to.symlink_metadata().is_ok() {
                fs::remove_file(&to)?;
            }
            fs::copy(self.staging.0.join(name), &to)?;
            written.push(to);
        }
        Ok(written)
    }
}

pub(crate) struct FormatDialog {
    target: Target,
    config_dir: Option<ConfigDir>,
    prefs: PatchPrefs,
    field: PathField,
    commits: CommitList,
    making: Option<Receiver<Result<Made, String>>>,
    /// Made, and the user is asked about the files in the way.
    confirm: Option<Made>,
    message: Option<(&'static str, String, Icon)>,
    /// Close once the message is read.
    done: bool,
}

impl FormatDialog {
    pub(crate) fn new(
        target: Target,
        config_dir: Option<ConfigDir>,
        selected: Vec<ObjectId>,
    ) -> Self {
        let prefs = config_dir
            .as_ref()
            .map_or_else(PatchPrefs::default, PatchPrefs::load);
        let selected = selected
            .into_iter()
            .filter(|&id| !is_artificial(id))
            .collect();
        Self {
            field: PathField::new(prefs.format_dir.clone()),
            prefs,
            config_dir,
            target,
            commits: CommitList::new(selected),
            making: None,
            confirm: None,
            message: None,
            done: false,
        }
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.making.is_some()
    }

    pub(crate) fn poll(&mut self) {
        let Some(rx) = &self.making else { return };
        let Ok(made) = rx.try_recv() else { return };
        self.making = None;
        match made {
            Ok(made) if made.taken().is_empty() => self.write(&made),
            Ok(made) => self.confirm = Some(made),
            Err(e) => {
                let text = format!("{}\n\n{e}", tr("Unable to create patch file(s)"));
                self.message = Some((tr("Patch error"), text, Icon::Warning));
            }
        }
    }

    fn write(&mut self, made: &Made) {
        match made.keep() {
            Ok(files) => {
                let list: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
                let text = trf("Created:\n{0}", &[&list.join("\n")]);
                self.message = Some((tr("Patch result"), text, Icon::Information));
                self.done = true;
            }
            Err(e) => {
                let text = format!("{}\n\n{e}", tr("Unable to create patch file(s)"));
                self.message = Some((tr("Patch error"), text, Icon::Warning));
            }
        }
    }

    fn create(&mut self, repo: &RepoView) {
        let Some(folder) = self.field.path(&self.target.work_tree) else {
            let text = tr("You need to enter an output path.").to_owned();
            self.message = Some((tr("Patch error"), text, Icon::Warning));
            return;
        };
        let ids = self.commits.oldest_first(repo);
        if ids.is_empty() {
            let text = tr("You need to select at least one revision").to_owned();
            self.message = Some((tr("Patch error"), text, Icon::Warning));
            return;
        }
        let typed = self.field.text.trim().to_owned();
        remember(&mut self.prefs, self.config_dir.as_ref(), |p| {
            p.format_dir.clone_from(&typed);
        });
        let selection =
            PatchSelection::Commits(ids.iter().map(|id| id.to_hex().to_string()).collect());
        let (tx, rx) = mpsc::channel();
        match self
            .target
            .spawn(tx, move |runner| Made::new(runner, &selection, folder))
        {
            Ok(()) => self.making = Some(rx),
            Err(e) => self.message = Some((tr("Patch error"), e, Icon::Warning)),
        }
    }

    pub(super) fn show(&mut self, ctx: &Context, repo: &RepoView, asked: &mut Asked) {
        let busy = self.making.is_some();
        let base = self.target.work_tree.clone();
        let mut create = false;
        let ((), close) = dialogs::dialog(
            ctx,
            "format_patch_dialog",
            tr("Format patch"),
            WIDTH,
            |ui| {
                self.field.show(
                    ui,
                    tr("Patch:"),
                    50.0,
                    Kind::Folder,
                    "patch_folders",
                    &base,
                    tr("Browse for the folder"),
                );
                ui.add_space(4.0);
                self.commits.show(ui, repo, "format_commits", true, 300.0);
                let branch = repo
                    .refs
                    .as_ref()
                    .and_then(|r| r.head.branch_short_name())
                    .map_or_else(|| format!("({})", tr("no branch")), str::to_owned);
                ui.label(format!("{}: {branch}", tr("Current branch")));
                let count = self.commits.selected.len();
                ui.label(match count {
                    2 => tr(
                        "2 revisions selected: the patches of both and of everything between them",
                    )
                    .to_owned(),
                    1 => tr("1 revision selected").to_owned(),
                    n => trf(
                        "{0} revisions selected (Ctrl or Shift click selects more)",
                        &[&n],
                    ),
                });
                button_row(ui, |ui| {
                    if button(ui, tr("Close"), !busy).clicked() {
                        asked.close = true;
                    }
                    create = button(ui, tr("Create patch(es)"), !busy).clicked();
                    if busy {
                        ui.spinner();
                    }
                });
            },
        );
        if create {
            self.create(repo);
            ctx.request_repaint();
        }
        if let Some(made) = &self.confirm {
            let taken = made.taken();
            let text = trf(
                "{0} already has:\n{1}\n\nReplace?",
                &[&made.folder.display(), &taken.join("\n")],
            );
            let answer = dialogs::choose(
                ctx,
                tr("Format patch"),
                &text,
                Icon::Warning,
                None,
                &[(tr("Replace"), true), (tr("Cancel"), true)],
                1,
            );
            if let Some(answer) = answer {
                if let Some(made) = self.confirm.take()
                    && answer == Some(0)
                {
                    self.write(&made);
                }
                ctx.request_repaint();
            }
        } else if !show_message(ctx, &mut self.message) {
            if self.done {
                asked.close = true;
            }
            asked.close |= close && !busy;
        }
    }
}
