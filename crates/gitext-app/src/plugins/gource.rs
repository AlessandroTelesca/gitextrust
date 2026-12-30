//! "Gource" (GE's `GourceStart`): start the program that animates a repository's history, if it
//! is installed. GE offers to download a build for Windows and fetches the authors' avatars from
//! a server; neither is done here. `$(AVATARS)` in the arguments stands for a folder of the
//! user's own pictures (`<author>.png`), and without one it goes with `--user-image-dir`.

use gitext_i18n::{tr, trf};
use std::path::{Path, PathBuf};

use egui::{Context, Ui, vec2};
use gitext_ui::theme::metrics;
use gitext_ui::widgets;

use super::{Outcome, PluginId, PluginSettings, PluginWindow, arguments};
use crate::GitExtApp;
use crate::branch_dialogs::{error_line, group, labeled};
use crate::config::{ConfigDir, Line, Prefs, remember};
use crate::desktop::{Desktop, Launch, open_url};
use crate::dialogs;

const AVATARS: &str = "$(AVATARS)";
const CAPTION: f32 = 110.0;
const PROJECT: &str = "https://github.com/acaudwell/Gource/";
const MANUAL: &str = "https://github.com/acaudwell/Gource#readme";

/// The plugin's settings, under GE's defaults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GourcePrefs {
    /// The program; empty: `gource` of the `PATH`.
    pub(crate) path: String,
    pub(crate) arguments: String,
    /// What `$(AVATARS)` stands for; empty: nothing.
    pub(crate) avatars: String,
}

impl Default for GourcePrefs {
    fn default() -> Self {
        Self {
            path: String::new(),
            arguments: format!("--hide filenames --user-image-dir \"{AVATARS}\""),
            avatars: String::new(),
        }
    }
}

impl Prefs for GourcePrefs {
    const FILE: &'static str = "plugin_gource.txt";

    fn parse(text: &str) -> Self {
        let mut prefs = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key {
                "path" => value.clone_into(&mut prefs.path),
                "arguments" => value.clone_into(&mut prefs.arguments),
                "avatars" => value.clone_into(&mut prefs.avatars),
                _ => {}
            }
        }
        prefs
    }

    fn lines(&self) -> Vec<Line> {
        vec![
            ("path", vec![self.path.clone()]),
            ("arguments", vec![self.arguments.clone()]),
            ("avatars", vec![self.avatars.clone()]),
        ]
    }
}

/// A captioned text box; returns whether Enter was pressed in it.
fn field(ui: &mut Ui, caption: &str, value: &mut String) -> bool {
    let mut enter = false;
    labeled(ui, caption, CAPTION, |ui, label| {
        let size = vec2(ui.available_width().min(420.0), metrics::TEXT_BOX_HEIGHT);
        let field = ui
            .add_sized(size, widgets::text_box(value))
            .labelled_by(label);
        enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    });
    enter
}

pub(super) fn settings(ui: &mut Ui, settings: &mut PluginSettings) -> bool {
    let mut enter = false;
    let prefs = &mut settings.gource;
    group(ui, tr("Gource"), |ui| {
        enter |= field(ui, tr("Path to Gource"), &mut prefs.path);
        enter |= field(ui, tr("Arguments"), &mut prefs.arguments);
        enter |= field(ui, tr("Avatar folder"), &mut prefs.avatars);
        ui.label(trf(
            "The folder holds pictures named after the authors and replaces {0} in the \
             arguments. Avatars are not downloaded.",
            &[&AVATARS],
        ));
    });
    enter
}

/// The arguments of `line` with `avatars` for [`AVATARS`]; without a folder, the argument that
/// names it goes, and the `--user-image-dir` before it.
fn gource_arguments(line: &str, avatars: &str) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for argument in arguments(line) {
        if !argument.contains(AVATARS) {
            all.push(argument);
        } else if !avatars.is_empty() {
            all.push(argument.replace(AVATARS, avatars));
        } else if all.last().is_some_and(|a| a == "--user-image-dir") {
            all.pop();
        }
    }
    all
}

pub(super) fn run(app: &mut GitExtApp, ctx: &Context) {
    let Some(repo) = &app.repo else {
        return;
    };
    let prefs = app.plugins.settings.gource.clone();
    let window = GourceWindow {
        repository: repo.info.root().to_string_lossy().into_owned(),
        prefs,
        config_dir: app.options.config_dir.clone(),
        desktop: app.options.desktop.clone(),
    };
    app.open_plugin_window(ctx, Box::new(window));
}

struct GourceWindow {
    repository: String,
    prefs: GourcePrefs,
    config_dir: Option<ConfigDir>,
    desktop: Desktop,
}

impl GourceWindow {
    fn program(&self) -> Option<PathBuf> {
        let path = self.prefs.path.trim();
        self.desktop
            .find(if path.is_empty() { "gource" } else { path })
    }

    fn launch(&mut self, program: PathBuf) -> Launch {
        let chosen = self.prefs.clone();
        remember(&mut self.prefs, self.config_dir.as_ref(), |prefs| {
            prefs.path.clone_from(&chosen.path);
            prefs.arguments.clone_from(&chosen.arguments);
        });
        Launch {
            program,
            args: gource_arguments(&chosen.arguments, chosen.avatars.trim())
                .into_iter()
                .map(Into::into)
                .collect(),
            dir: PathBuf::from(&self.repository),
        }
    }
}

impl PluginWindow for GourceWindow {
    fn show(&mut self, ctx: &Context, _keep_open: bool) -> Outcome {
        let mut outcome = Outcome::default();
        let title = tr(PluginId::Gource.plugin().name);
        let width = (ctx.content_rect().width() - 40.0).min(574.0);
        let program = self.program();
        let mut start = false;
        let ((), close) = dialogs::dialog(ctx, "gource", title, width, |ui| {
            let mut enter = field(ui, tr("Path to Gource"), &mut self.prefs.path);
            enter |= field(ui, tr("Repository"), &mut self.repository);
            enter |= field(ui, tr("Arguments"), &mut self.prefs.arguments);
            let path = self.prefs.path.trim().to_owned();
            if program.is_none() {
                if path.is_empty() {
                    error_line(
                        ui,
                        tr(
                            "Gource is not installed. Install the package 'gource' (for example \
                         'sudo dnf install gource' or 'sudo apt install gource'), or enter the \
                         path of the program.",
                        ),
                    );
                } else {
                    error_line(
                        ui,
                        &trf("Cannot find Gource in the configured path: {0}.", &[&path]),
                    );
                    if ui.button(tr("Reset path")).clicked() {
                        self.prefs.path.clear();
                    }
                }
            }
            let folder = Path::new(&self.repository).is_dir();
            if !folder {
                error_line(ui, tr("The repository folder was not found."));
            }
            let ready = program.is_some() && folder;
            start |= enter && ready;
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.link(tr("Gource project")).clicked() {
                    open_url(ui.ctx(), PROJECT);
                }
                if ui.link(tr("Gource command line")).clicked() {
                    open_url(ui.ctx(), MANUAL);
                }
                let right = egui::Layout::right_to_left(egui::Align::Center);
                ui.with_layout(right, |ui| {
                    let size = vec2(90.0, metrics::DIALOG_BUTTON_HEIGHT);
                    let button = egui::Button::new(tr("Start")).min_size(size);
                    start |= ui.add_enabled(ready, button).clicked();
                });
            });
        });
        if start && let Some(program) = program {
            outcome.launch = Some(self.launch(program));
            outcome.close = true;
        }
        outcome.close |= close;
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_avatar_folder_replaces_its_name_or_goes_with_its_option() {
        let line = GourcePrefs::default().arguments;
        assert_eq!(gource_arguments(&line, ""), ["--hide", "filenames"]);
        assert_eq!(
            gource_arguments(&line, "/my faces"),
            ["--hide", "filenames", "--user-image-dir", "/my faces"]
        );
        let joined = "-1280x720 --user-image-dir=$(AVATARS) --key";
        assert_eq!(gource_arguments(joined, ""), ["-1280x720", "--key"]);
        assert_eq!(
            gource_arguments(joined, "/f"),
            ["-1280x720", "--user-image-dir=/f", "--key"]
        );
    }
}
