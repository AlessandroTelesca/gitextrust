//! "Create local tracking branches" (GE's `CreateLocalBranchesForm`): a local branch for every
//! branch of a remote that has none of its name. What GE does unseen, this shows before.

use egui::{Context, Ui, vec2};
use gitext_git::{branches_without_local, create_tracking_branch, list_remotes};
use gitext_i18n::{tr, trf};
use gitext_ui::theme::metrics;
use gitext_ui::{Icon, widgets};

use super::{Outcome, PluginId, PluginSettings, PluginTarget, PluginWindow};
use crate::GitExtApp;
use crate::branch_dialogs::{DropDown, default_button, error_line, labeled};
use crate::dialogs;
use crate::process_dialog::End;
use crate::process_runner::{CommandResult, CommandRunner};

pub(super) fn run(app: &mut GitExtApp, ctx: &Context) {
    let window = TrackingWindow::new(app.plugin_target(ctx));
    app.open_plugin_window(ctx, Box::new(window));
}

pub(super) fn settings(ui: &mut Ui, _: &mut PluginSettings) -> bool {
    ui.label(tr("This plugin has no settings."));
    false
}

/// What would be done for `remote`.
struct Preview {
    remotes: Vec<String>,
    remote: String,
    /// The branches without a local one.
    missing: Vec<String>,
    /// How many have one.
    present: usize,
}

enum Done {
    Read(Result<Preview, String>),
    Created { count: usize, failed: Vec<String> },
}

impl CommandResult for Done {
    fn end(&self) -> End {
        End::Succeeded
    }
}

struct TrackingWindow {
    target: PluginTarget,
    job: CommandRunner<Done>,
    preview: Option<Preview>,
    error: Option<String>,
    report: Option<String>,
    changed: bool,
}

impl TrackingWindow {
    fn new(target: PluginTarget) -> Self {
        let mut window = Self {
            target,
            job: CommandRunner::new(),
            preview: None,
            error: None,
            report: None,
            changed: false,
        };
        window.read(None);
        window
    }

    fn start(&mut self, job: impl FnOnce() -> Done + Send + 'static) {
        let wake = self.target.wake.clone();
        let started = self
            .job
            .start("git-tracking-branches", None, wake, |_, _| job());
        self.error = started.err();
    }

    /// Look at `remote`, else at "origin" or the first one.
    fn read(&mut self, remote: Option<String>) {
        let runner = self.target.runner.clone();
        self.start(move || {
            let read = || -> gitext_git::Result<Preview> {
                let remotes: Vec<String> =
                    list_remotes(&runner)?.into_iter().map(|r| r.name).collect();
                let remote = remote
                    .or_else(|| remotes.iter().find(|r| *r == "origin").cloned())
                    .or_else(|| remotes.first().cloned())
                    .unwrap_or_default();
                let (missing, present) = branches_without_local(&runner, &remote)?;
                Ok(Preview {
                    remotes,
                    remote,
                    missing,
                    present: present.len(),
                })
            };
            Done::Read(read().map_err(|e| e.to_string()))
        });
    }

    fn create(&mut self) {
        let Some(preview) = &self.preview else {
            return;
        };
        let (remote, missing) = (preview.remote.clone(), preview.missing.clone());
        let runner = self.target.runner.clone();
        self.start(move || {
            let mut failed = Vec::new();
            let mut count = 0;
            for branch in missing {
                match create_tracking_branch(&runner, &remote, &branch) {
                    Ok(()) => count += 1,
                    Err(e) => failed.push(format!("{branch}: {e}")),
                }
            }
            Done::Created { count, failed }
        });
    }
}

impl PluginWindow for TrackingWindow {
    fn poll(&mut self) -> Outcome {
        let mut outcome = Outcome::default();
        match self.job.poll() {
            Some(Done::Read(Ok(preview))) => self.preview = Some(preview),
            Some(Done::Read(Err(error))) => self.error = Some(error),
            Some(Done::Created { count, failed }) => {
                let plural = if count == 1 { " has" } else { tr("es have") };
                let mut report = trf(
                    "{0} local tracking branch{1} been created.",
                    &[&count, &plural],
                );
                if !failed.is_empty() {
                    report += &trf("\n\nNot created:\n{0}", &[&failed.join("\n")]);
                }
                self.report = Some(report);
                self.changed = true;
                outcome.changed = true;
            }
            None => {}
        }
        outcome
    }

    fn is_busy(&self) -> bool {
        self.job.is_running()
    }

    fn report(&self) -> Option<&str> {
        self.report.as_deref()
    }

    fn show(&mut self, ctx: &Context, _: bool) -> Outcome {
        let mut outcome = Outcome::default();
        let title = tr(PluginId::CreateLocalBranches.plugin().name);
        let busy = self.job.is_running();
        let mut create = false;
        let mut chosen = None;
        let ((), close) = dialogs::dialog(ctx, "tracking_branches", title, 480.0, |ui| {
            let Some(preview) = &self.preview else {
                if let Some(error) = &self.error {
                    error_line(ui, error);
                } else {
                    ui.spinner();
                }
                return;
            };
            let current = preview.remotes.iter().position(|r| *r == preview.remote);
            labeled(
                ui,
                tr("Remote to create tracking branches for"),
                240.0,
                |ui, label| {
                    let (response, picked) = DropDown {
                        id: ui.make_persistent_id("tracking_remote"),
                        size: vec2(ui.available_width(), metrics::TEXT_BOX_HEIGHT),
                        name: "",
                        shown: &preview.remote,
                        current,
                        focusable: true,
                    }
                    .show(ui, &preview.remotes);
                    response.labelled_by(label);
                    chosen = picked.filter(|&at| Some(at) != current);
                },
            );
            ui.add_space(6.0);
            if preview.remotes.is_empty() {
                ui.label(tr("No remote branches found."));
            } else if preview.missing.is_empty() {
                ui.label(trf(
                    "Every branch of {0} has a local branch already.",
                    &[&preview.remote],
                ));
            } else {
                ui.label(trf(
                    "To be created ({0} there already):",
                    &[&preview.present],
                ));
                let area = egui::ScrollArea::vertical()
                    .max_height(220.0)
                    .auto_shrink([false, true]);
                widgets::scroll_area(ui, area, |ui| {
                    for branch in &preview.missing {
                        ui.label(trf("{0}  (tracks {1}/{0})", &[&branch, &preview.remote]));
                    }
                });
            }
            if let Some(error) = &self.error {
                error_line(ui, error);
            }
            let enabled = !busy && self.report.is_none() && !preview.missing.is_empty();
            create = default_button(
                ui,
                Some(Icon::PluginCreateLocalBranches),
                tr("Create local tracking branches"),
                280.0,
                enabled,
            );
        });
        if let Some(at) = chosen
            && !busy
        {
            let remote = self.preview.as_ref().map(|p| p.remotes[at].clone());
            self.read(remote);
        }
        if create {
            self.create();
        }
        if let Some(report) = &self.report {
            if dialogs::message(ctx, title, report, Icon::Information) {
                outcome.close = true;
            }
        } else if close && !(busy && self.changed) {
            outcome.close = true;
        }
        outcome
    }
}
