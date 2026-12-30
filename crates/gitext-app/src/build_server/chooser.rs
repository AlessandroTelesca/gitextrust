//! GE's `TeamCityBuildChooser`: the tree of the projects of a TeamCity server, their build
//! configurations read when a project is opened.

use gitext_i18n::tr;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use egui::{Context, ScrollArea, Ui, ViewportId};
use gitext_ui::theme::metrics;
use gitext_ui::widgets;

use super::adapters::teamcity::{BuildType, Connection, Project};
use super::client::Login;
use crate::branch_dialogs::error_line;
use crate::dialogs;
use crate::http::Cancel;

const FAILED: &str = "Failed to load the projects and build list.\nPlease verify the server url.";

pub(super) enum Answer {
    Open,
    Cancel,
    Chosen { project: String, id: String },
}

enum News {
    Projects(Result<Vec<Project>, String>),
    Types(String, Result<Vec<BuildType>, String>),
}

/// The login is found on the thread that needs it: git's helpers may take their time.
type FindLogin = Box<dyn FnOnce() -> Login + Send>;

pub(super) struct Chooser {
    /// The ids of the projects to read next.
    ask: Sender<String>,
    news: Receiver<News>,
    cancel: Cancel,
    projects: Option<Result<Vec<Project>, String>>,
    /// The build configurations of the projects that were opened; `None` while they are read.
    types: HashMap<String, Option<Result<Vec<BuildType>, String>>>,
    open: HashSet<String>,
    selected: Option<BuildType>,
    /// The project and build configuration the settings name.
    preset: (String, String),
}

impl Drop for Chooser {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl Chooser {
    pub(super) fn open(
        ctx: &Context,
        address: String,
        login: FindLogin,
        project: String,
        build: String,
    ) -> Self {
        let (ask, asked) = mpsc::channel::<String>();
        let (tell, news) = mpsc::channel();
        let cancel = Cancel::default();
        let token = cancel.clone();
        let wake_ctx = ctx.clone();
        let wake: Arc<dyn Fn() + Send + Sync> =
            Arc::new(move || wake_ctx.request_repaint_of(ViewportId::ROOT));
        let spawned = std::thread::Builder::new()
            .name("build-server-chooser".into())
            .spawn(move || {
                let connection = Connection::new(&address, &login(), &token);
                let connection = match connection {
                    Ok(connection) => connection,
                    Err(fail) => {
                        let _ = tell.send(News::Projects(Err(fail.text().to_owned())));
                        wake();
                        return;
                    }
                };
                let projects = connection.projects().map_err(|f| f.text().to_owned());
                let _ = tell.send(News::Projects(projects));
                wake();
                // Until the chooser is closed.
                while let Ok(project) = asked.recv() {
                    let types = connection
                        .build_types(&project)
                        .map_err(|f| f.text().to_owned());
                    if tell.send(News::Types(project, types)).is_err() {
                        break;
                    }
                    wake();
                }
            });
        let projects = spawned.err().map(|e| Err(e.to_string()));
        Self {
            ask,
            news,
            cancel,
            projects,
            types: HashMap::new(),
            open: HashSet::new(),
            selected: None,
            preset: (project, build),
        }
    }

    fn expand(&mut self, project: &str) {
        self.open.insert(project.to_owned());
        if !self.types.contains_key(project) {
            self.types.insert(project.to_owned(), None);
            let _ = self.ask.send(project.to_owned());
        }
    }

    fn poll(&mut self) {
        while let Ok(news) = self.news.try_recv() {
            match news {
                News::Projects(projects) => {
                    if let Ok(projects) = &projects {
                        // The root is open, and the way to the project of the settings.
                        let mut open: Vec<String> = projects
                            .iter()
                            .filter(|p| p.parent.is_none())
                            .map(|p| p.id.clone())
                            .collect();
                        let named = |p: &&Project| p.id == self.preset.0 || p.name == self.preset.0;
                        let mut at = projects.iter().find(named);
                        // As far up as there are projects, should the list be circular.
                        for _ in 0..projects.len() {
                            let Some(project) = at else { break };
                            open.push(project.id.clone());
                            at = projects
                                .iter()
                                .find(|p| Some(&p.id) == project.parent.as_ref());
                        }
                        for id in open {
                            self.expand(&id);
                        }
                    }
                    self.projects = Some(projects);
                }
                News::Types(project, types) => {
                    if self.selected.is_none()
                        && let Ok(types) = &types
                    {
                        self.selected = types.iter().find(|t| t.id == self.preset.1).cloned();
                    }
                    self.types.insert(project, Some(types));
                }
            }
        }
    }

    /// The projects below `parent`, and the build configurations of those that are open.
    fn tree(
        &self,
        ui: &mut Ui,
        projects: &[Project],
        parent: Option<&str>,
        depth: usize,
        toggle: &mut Option<String>,
        pick: &mut Option<(BuildType, bool)>,
    ) {
        for project in projects.iter().filter(|p| p.parent.as_deref() == parent) {
            let open = self.open.contains(&project.id);
            ui.horizontal(|ui| {
                ui.add_space(depth as f32 * 14.0);
                let arrow = if open { "▼" } else { "▶" };
                if ui
                    .selectable_label(false, format!("{arrow} {}", project.name))
                    .clicked()
                {
                    *toggle = Some(project.id.clone());
                }
            });
            if !open || depth > 32 {
                continue;
            }
            self.tree(ui, projects, Some(&project.id), depth + 1, toggle, pick);
            let indent = (depth + 1) as f32 * 14.0;
            match self.types.get(&project.id) {
                Some(Some(Ok(types))) => {
                    for build_type in types {
                        ui.horizontal(|ui| {
                            ui.add_space(indent);
                            let selected = self
                                .selected
                                .as_ref()
                                .is_some_and(|s| s.id == build_type.id);
                            let text = format!("{} ({})", build_type.name, build_type.id);
                            let response = ui.selectable_label(selected, text);
                            if response.clicked() {
                                *pick = Some((build_type.clone(), response.double_clicked()));
                            }
                        });
                    }
                }
                Some(Some(Err(e))) => error_line(ui, e),
                _ => {
                    ui.horizontal(|ui| {
                        ui.add_space(indent);
                        ui.label(tr("Loading..."));
                    });
                }
            }
        }
    }

    pub(super) fn show(&mut self, ctx: &Context) -> Answer {
        self.poll();
        let screen = ctx.content_rect();
        let width = (screen.width() - 40.0).min(460.0);
        let height = (screen.height() - 140.0).clamp(100.0, 380.0);
        let mut answer = Answer::Open;
        let mut toggle = None;
        let mut pick = None;
        let ((), close) = dialogs::dialog(
            ctx,
            "teamcity_build_chooser",
            tr("Choose the TeamCity build..."),
            width,
            |ui| {
                let area = ScrollArea::both()
                    .id_salt("teamcity_builds")
                    .max_height(height)
                    .min_scrolled_height(height)
                    .auto_shrink([false, false]);
                widgets::scroll_area(ui, area, |ui| match &self.projects {
                    None => {
                        ui.label(tr("Loading..."));
                    }
                    Some(Err(e)) => error_line(ui, &format!("{} ({e})", tr(FAILED))),
                    Some(Ok(projects)) => {
                        self.tree(ui, projects, None, 0, &mut toggle, &mut pick);
                    }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let size = egui::vec2(
                        metrics::DIALOG_BUTTON_MIN_WIDTH,
                        metrics::DIALOG_BUTTON_HEIGHT,
                    );
                    let ok = ui.add_enabled(
                        self.selected.is_some(),
                        egui::Button::new(tr("OK")).min_size(size),
                    );
                    if ok.clicked()
                        && let Some(build) = &self.selected
                    {
                        answer = Answer::Chosen {
                            project: build.project.clone(),
                            id: build.id.clone(),
                        };
                    }
                    if ui
                        .add(egui::Button::new(tr("Cancel")).min_size(size))
                        .clicked()
                    {
                        answer = Answer::Cancel;
                    }
                });
            },
        );
        if let Some(project) = toggle {
            if !self.open.remove(&project) {
                self.expand(&project);
            }
            ctx.request_repaint();
        }
        if let Some((build, chosen)) = pick {
            if chosen {
                answer = Answer::Chosen {
                    project: build.project.clone(),
                    id: build.id.clone(),
                };
            }
            self.selected = Some(build);
            ctx.request_repaint();
        }
        if close {
            answer = Answer::Cancel;
        }
        answer
    }
}
