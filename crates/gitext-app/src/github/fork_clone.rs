//! "Remote repository fork and clone" (GE's `ForkAndCloneForm`).

use gitext_i18n::{tr, trf};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use egui::{Context, Ui, vec2};
use gitext_git::{CloneBranch, CloneOptions, CloneResult, GitRunner, add_remote, clone_repository};
use gitext_ui::theme::metrics;
use gitext_ui::widgets;

use super::Outcome;
use super::api::{Kind, Listed, Repository};
use super::git_job::{Done, Jobs};
use super::session::{Account, Env, Task, finished};
use crate::branch_dialogs::{combo_box, error_line, group, labeled};
use crate::browse::{ListScroll, note};
use crate::dialogs;
use crate::history_tools::path_field::{self, PathField};
use crate::history_tools::table::{self, Row, column};
use crate::web::open_page;

const WIDTH: f32 = 744.0;
const LIST_HEIGHT: f32 = 160.0;
const LABEL: f32 = 150.0;
const TITLE: &str = "GitHub: Remote repository fork and clone";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Mine,
    Search,
}

#[derive(Default)]
struct Repositories {
    list: Option<Listed<Repository>>,
    task: Option<Task<Listed<Repository>>>,
    selected: Option<usize>,
    scroll: ListScroll,
}

impl Repositories {
    fn chosen(&self) -> Option<&Repository> {
        self.list.as_ref()?.items.get(self.selected?)
    }
}

pub(super) struct ForkClone {
    hosts: Vec<String>,
    account: Account,
    runner: GitRunner,
    jobs: Jobs,
    tab: Tab,
    mine: Repositories,
    /// Set once "My repositories" was asked for.
    mine_asked: bool,
    found: Repositories,
    query: String,
    fork: Option<Task<()>>,
    /// Repositories read one by one, for the one they were forked from.
    details: HashMap<String, Repository>,
    detail: Option<Task<Repository>>,
    /// The repository `detail` reads.
    detail_of: String,
    /// The repository the fields below were filled for, and whether its parent was known.
    filled: Option<(String, bool)>,
    destination: PathField,
    directory: String,
    upstream: String,
    ssh: bool,
    depth: String,
    error: Option<String>,
    note: Option<String>,
    /// The repository that was cloned, opened once the process window is closed.
    cloned: Option<PathBuf>,
    /// What did not work after the clone itself.
    problem: Option<String>,
}

impl ForkClone {
    pub(super) fn new(
        hosts: Vec<String>,
        runner: GitRunner,
        askpass: Option<PathBuf>,
        destination: String,
    ) -> Self {
        let host = hosts.first().cloned().unwrap_or_default();
        Self {
            hosts,
            account: Account::new(&host),
            runner,
            jobs: Jobs::new(askpass),
            tab: Tab::Mine,
            mine: Repositories::default(),
            mine_asked: false,
            found: Repositories::default(),
            query: String::new(),
            fork: None,
            details: HashMap::new(),
            detail: None,
            detail_of: String::new(),
            filled: None,
            destination: PathField::new(destination),
            directory: String::new(),
            upstream: String::new(),
            ssh: true,
            depth: "0".to_owned(),
            error: None,
            note: None,
            cloned: None,
            problem: None,
        }
    }

    /// Whether git clones for it.
    pub(super) fn is_busy(&self) -> bool {
        self.jobs.is_running()
    }

    /// The output of the process window.
    pub(super) fn log(&self) -> Option<&str> {
        self.jobs.log()
    }

    /// Start over on another server.
    fn change_host(&mut self, host: &str) {
        self.account = Account::new(host);
        self.mine = Repositories::default();
        self.mine_asked = false;
        self.found = Repositories::default();
        self.fork = None;
        self.details.clear();
        self.detail = None;
        self.detail_of.clear();
        self.filled = None;
        self.error = None;
        self.note = None;
    }

    fn selected(&self) -> Option<&Repository> {
        match self.tab {
            Tab::Mine => self.mine.chosen(),
            Tab::Search => self.found.chosen(),
        }
    }

    /// The repository the selected one was forked from, once it is read.
    fn parent(&self) -> Option<&Repository> {
        let selected = self.selected()?;
        let details = self.details.get(&selected.slug.full_name());
        details.unwrap_or(selected).parent.as_deref()
    }

    /// Whether what the clone needs of the selected repository is known.
    fn known(&self) -> bool {
        self.selected().is_some_and(|repo| {
            !repo.fork || repo.parent.is_some() || self.details.contains_key(&repo.slug.full_name())
        })
    }

    fn take_answers(&mut self, ctx: &Context, env: &mut Env<'_>) {
        let mut failed = None;
        for repositories in [&mut self.mine, &mut self.found] {
            match finished(&mut repositories.task) {
                None => {}
                Some(Ok(list)) => {
                    repositories.selected = (!list.items.is_empty()).then_some(0);
                    repositories.list = Some(list);
                }
                Some(Err(failure)) => failed = Some(failure),
            }
        }
        match finished(&mut self.fork) {
            None => {}
            Some(Ok(())) => {
                self.tab = Tab::Mine;
                self.filled = None;
                self.mine = Repositories::default();
                self.mine_asked = false;
                self.note = Some(
                    tr(
                        "Forked. GitHub copies a fork in its own time: if it is not listed or \
                     cannot be cloned yet, press \"Refresh list\" in a moment.",
                    )
                    .to_owned(),
                );
            }
            Some(Err(mut failure)) => {
                failure.text = format!("{}: {}", tr("Failed to fork"), failure.text);
                failed = Some(failure);
            }
        }
        match finished(&mut self.detail) {
            None => {}
            Some(Ok(repository)) => {
                self.details.insert(self.detail_of.clone(), repository);
            }
            Some(Err(failure)) => failed = Some(failure),
        }
        match failed {
            Some(failure) if failure.kind == Kind::Unauthorized => {
                self.account.refused(ctx, env, failure.text);
                self.mine = Repositories::default();
                self.mine_asked = false;
                self.detail_of.clear();
            }
            Some(failure) => self.error = Some(failure.text),
            None => {}
        }
    }

    /// Ask for what is shown and not there yet.
    fn load(&mut self, ctx: &Context) {
        let unknown = self
            .selected()
            .filter(|repo| repo.fork && repo.parent.is_none())
            .map(|repo| repo.slug.clone());
        let Some(api) = self.account.api() else {
            return;
        };
        if !self.mine_asked {
            self.mine_asked = true;
            self.mine.task = Some(Task::spawn(ctx, api, |api| api.my_repositories()));
        }
        if let Some(slug) = unknown {
            let name = slug.full_name();
            if !self.details.contains_key(&name) && self.detail_of != name {
                self.detail_of = name;
                self.detail = Some(Task::spawn(ctx, api, move |api| api.repository(&slug)));
            }
        }
    }

    /// Fill the clone fields for a repository that was just chosen.
    fn fill(&mut self) {
        let Some(repo) = self.selected() else { return };
        let key = (repo.slug.full_name(), self.known());
        if self.filled.as_ref() == Some(&key) {
            return;
        }
        let name = repo.slug.name.clone();
        let parent = self.parent().map(|p| p.slug.owner.clone());
        if self.filled.as_ref().is_none_or(|(of, _)| *of != key.0) {
            self.directory = name;
        }
        self.upstream = parent.unwrap_or_default();
        self.filled = Some(key);
    }

    fn lists(&mut self, ui: &mut Ui) {
        let mut tab = self.tab;
        dialogs::tab_bar(
            ui,
            &[
                (Some(Tab::Mine), tr("My repositories"), ""),
                (Some(Tab::Search), tr("Search for repositories"), ""),
            ],
            &mut tab,
            false,
            true,
        );
        if tab != self.tab {
            self.tab = tab;
            self.error = None;
            self.filled = None;
        }
        ui.add_space(4.0);
        match self.tab {
            Tab::Mine => self.my_repositories(ui),
            Tab::Search => self.search(ui),
        }
    }

    fn my_repositories(&mut self, ui: &mut Ui) {
        ui.add(
            egui::Label::new(tr(
                "If you want to fork a repository owned by somebody else, go to the Search for \
                 repositories tab.",
            ))
            .wrap(),
        );
        let columns = [
            column(tr("Name"), 0.0),
            column(tr("Is fork"), 70.0),
            column(tr("# Forks"), 70.0),
            column(tr("Private"), 70.0),
        ];
        repository_list(ui, "github_mine", &columns, &mut self.mine, false);
        let idle = self.mine.task.is_none();
        if ui
            .add_enabled(idle, egui::Button::new(tr("Refresh list")))
            .clicked()
        {
            self.error = None;
            self.filled = None;
            self.mine = Repositories::default();
            self.mine_asked = false;
        }
    }

    fn search(&mut self, ui: &mut Ui) {
        let (mut search, mut user) = (false, false);
        ui.horizontal(|ui| {
            let label = ui.label(tr("Search for"));
            let size = vec2(260.0, metrics::TEXT_BOX_HEIGHT);
            let field = ui
                .add_sized(size, widgets::text_box(&mut self.query))
                .labelled_by(label.id);
            let typed = !self.query.trim().is_empty() && self.found.task.is_none();
            search = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && typed;
            search |= ui
                .add_enabled(typed, egui::Button::new(tr("Search")))
                .clicked();
            ui.label(tr("or"));
            user = ui
                .add_enabled(typed, egui::Button::new(tr("Get from user")))
                .clicked();
        });
        if (search || user)
            && let Some(api) = self.account.api()
        {
            let query = self.query.trim().to_owned();
            self.error = None;
            self.filled = None;
            self.found = Repositories::default();
            self.found.task = Some(Task::spawn(ui.ctx(), api, move |api| {
                if user {
                    api.user_repositories(&query)
                } else {
                    api.search(&query)
                }
            }));
        }
        let columns = [
            column(tr("Name"), 0.0),
            column(tr("Owner"), 160.0),
            column(tr("Is fork"), 70.0),
            column(tr("# Forks"), 70.0),
        ];
        repository_list(ui, "github_found", &columns, &mut self.found, true);
        let chosen = self.found.chosen();
        ui.label(tr("Description:"));
        let description = chosen.map_or("", |r| r.description.as_str());
        ui.add(egui::Label::new(description).truncate());
        let homepage = chosen.map(|r| r.homepage.clone());
        let slug = chosen.map(|r| r.slug.clone());
        ui.horizontal(|ui| {
            let button = egui::Button::new(tr("Open github page"));
            if ui.add_enabled(homepage.is_some(), button).clicked()
                && !homepage.is_some_and(|page| open_page(ui.ctx(), &page))
            {
                self.error = Some(tr("No homepage defined").to_owned());
            }
            let idle = self.fork.is_none();
            if ui
                .add_enabled(slug.is_some() && idle, egui::Button::new(tr("Fork!")))
                .clicked()
                && let (Some(slug), Some(api)) = (slug, self.account.api())
            {
                self.error = None;
                self.fork = Some(Task::spawn(ui.ctx(), api, move |api| api.fork(&slug)));
            }
            if !idle {
                ui.spinner();
                ui.label(tr("Forking..."));
            }
        });
    }

    fn clone_group(&mut self, ui: &mut Ui) {
        let parent = self.parent().map(|p| p.slug.owner.clone());
        group(ui, tr("Clone"), |ui| {
            let base = self.runner.cwd().to_owned();
            self.destination.show(
                ui,
                tr("Destination folder:"),
                LABEL,
                path_field::Kind::Folder,
                "github_destination",
                &base,
                tr("Browse for the destination folder"),
            );
            labeled(ui, tr("Create directory:"), LABEL, |ui, label| {
                let size = vec2(280.0, metrics::TEXT_BOX_HEIGHT);
                ui.add_sized(size, widgets::text_box(&mut self.directory))
                    .labelled_by(label);
            });
            labeled(ui, tr("Add upstream remote as:"), LABEL, |ui, label| {
                ui.add_enabled_ui(parent.is_some(), |ui| {
                    let mut items: Vec<String> = parent.iter().cloned().collect();
                    items.push("upstream".to_owned());
                    combo_box(
                        ui,
                        &mut self.upstream,
                        "github_upstream",
                        tr("Upstream names"),
                        label,
                        280.0,
                        &items,
                    );
                });
            });
            labeled(ui, tr("Protocol:"), LABEL, |ui, label| {
                let name = |ssh: bool| if ssh { tr("SSH") } else { tr("HTTPS") };
                egui::ComboBox::from_id_salt("github_protocol")
                    .selected_text(name(self.ssh))
                    .show_ui(ui, |ui| {
                        for ssh in [true, false] {
                            ui.selectable_value(&mut self.ssh, ssh, name(ssh));
                        }
                    })
                    .response
                    .labelled_by(label);
            });
            labeled(ui, tr("Limit Depth:"), LABEL, |ui, label| {
                let size = vec2(60.0, metrics::TEXT_BOX_HEIGHT);
                let field = ui
                    .add_sized(size, widgets::text_box(&mut self.depth))
                    .labelled_by(label);
                if field.changed() {
                    self.depth.retain(|c| c.is_ascii_digit());
                    self.depth.truncate(3);
                }
            });
            ui.add(egui::Label::new(self.clone_text()).wrap());
        });
    }

    /// Where the clone goes, if the fields name a place.
    fn target(&self) -> Result<PathBuf, &'static str> {
        let folder = self.destination.text.trim();
        if folder.is_empty() {
            return Err(tr("Clone folder can not be empty"));
        }
        if !Path::new(folder).is_absolute() {
            return Err(tr("The destination folder has to be an absolute path"));
        }
        let directory = self.directory.trim();
        if matches!(directory, "" | "." | "..") || directory.contains(['/', '\0']) {
            return Err(tr("\"Create directory\" has to be the name of one folder"));
        }
        Ok(Path::new(folder).join(directory))
    }

    fn clone_text(&self) -> String {
        let Some(repo) = self.selected() else {
            return tr("Select a repository to clone.").to_owned();
        };
        let Some(url) = repo.url(self.ssh) else {
            return tr("GitHub sent no address of this repository that can be used.").to_owned();
        };
        let place = self
            .target()
            .map_or_else(|_| "...".to_owned(), |p| p.display().to_string());
        // GE's two sentences, each whole: a translation has them or it does not.
        let sentence = match self.tab {
            Tab::Mine => "Will clone {0} into {1}.\nYou will have push access. {2}",
            Tab::Search => {
                "Will clone {0} into {1}.\nYou can not push unless you are a collaborator. {2}"
            }
        };
        let upstream = self.upstream.trim();
        let added = if self.parent().is_some() && !upstream.is_empty() {
            trf("\"{0}\" will be added as a remote.", &[&upstream])
        } else {
            String::new()
        };
        trf(sentence, &[&url, &place, &added]).trim_end().to_owned()
    }

    fn start_clone(&mut self, ctx: &Context) {
        self.error = None;
        let target = match self.target() {
            Ok(target) => target,
            Err(why) => {
                self.error = Some(why.to_owned());
                return;
            }
        };
        let Some(source) = self.selected().and_then(|r| r.url(self.ssh)) else {
            self.error = Some(tr("GitHub sent no address that can be used.").to_owned());
            return;
        };
        let name = self.upstream.trim().to_owned();
        let upstream = match self.parent() {
            Some(parent) if !name.is_empty() => match parent.url(self.ssh) {
                Some(url) => Some((name, url)),
                None => {
                    self.error =
                        Some(tr("GitHub sent no address of the upstream repository.").to_owned());
                    return;
                }
            },
            _ => None,
        };
        let options = CloneOptions {
            source: source.clone().into(),
            destination: target.clone(),
            branch: CloneBranch::Default,
            bare: false,
            depth: self.depth.parse().ok().filter(|&d| d > 0),
            single_branch: None,
            recurse_submodules: false,
        };
        let command = format!("git clone {source} {}", target.display());
        let runner = self.runner.clone();
        self.cloned = None;
        self.problem = None;
        let dir = target.clone();
        let started = self
            .jobs
            .start(ctx, tr("Clone"), &command, move |context, emit| {
                let result = clone_repository(&runner, &options, &context, emit);
                let mut done = Done::of(result.and_then(|CloneResult { result, .. }| result));
                if done.success
                    && let Some((name, url)) = upstream
                    && let Err(e) = add_remote(&runner.in_dir(&dir), &name, &url, None)
                {
                    done.error = Some(format!("{}: {}", tr("Could not add remote"), e));
                }
                done
            });
        match started {
            Ok(()) => self.cloned = Some(target),
            Err(e) => self.error = Some(e),
        }
    }

    /// The content of the window; `true` to close it.
    fn body(&mut self, ui: &mut Ui, env: &mut Env<'_>) -> bool {
        if self.hosts.len() > 1 {
            labeled(ui, tr("Server:"), LABEL, |ui, label| {
                let mut host = self.account.host.clone();
                egui::ComboBox::from_id_salt("github_host")
                    .selected_text(&host)
                    .show_ui(ui, |ui| {
                        for name in &self.hosts {
                            ui.selectable_value(&mut host, name.clone(), name);
                        }
                    })
                    .response
                    .labelled_by(label);
                if host != self.account.host {
                    self.change_host(&host);
                }
            });
        }
        let connected = self.account.show(ui, env);
        if connected {
            if let Some(text) = &self.note {
                ui.add(egui::Label::new(text).wrap());
            }
            if let Some(error) = &self.error {
                error_line(ui, error);
            }
            self.lists(ui);
            self.clone_group(ui);
        }
        ui.add_space(8.0);
        let mut close = false;
        ui.horizontal(|ui| {
            let size = vec2(
                metrics::DIALOG_BUTTON_MIN_WIDTH,
                metrics::DIALOG_BUTTON_HEIGHT,
            );
            if connected {
                let ready = self.known() && self.cloned.is_none();
                if ui
                    .add_enabled(ready, egui::Button::new(tr("Clone")).min_size(size))
                    .clicked()
                {
                    let ctx = ui.ctx().clone();
                    self.start_clone(&ctx);
                }
            }
            close = ui
                .add(egui::Button::new(tr("Close")).min_size(size))
                .clicked();
        });
        close
    }

    /// Take over what came in and draw the window.
    pub(super) fn show(&mut self, ctx: &Context, env: &mut Env<'_>, keep_open: bool) -> Outcome {
        let mut out = Outcome::default();
        self.account.poll(ctx, env);
        self.take_answers(ctx, env);
        if let Some(done) = self.jobs.poll(keep_open) {
            if done.success {
                self.problem = done.error;
            } else {
                self.cloned = None;
            }
        }
        self.load(ctx);
        self.fill();
        let busy = self.jobs.is_busy();
        let (leave, close) = dialogs::dialog(ctx, "github_fork_clone", tr(TITLE), WIDTH, |ui| {
            self.body(ui, env)
        });
        out.keep_dialog_open = self.jobs.show(ctx, keep_open);
        if !busy && (leave || close) {
            out.close = true;
        }
        // The clone is there and its window gone.
        if !self.jobs.is_busy()
            && let Some(cloned) = self.cloned.take()
        {
            out.close = true;
            out.open = Some(cloned);
            out.message = self.problem.take().map(|text| (tr(TITLE), text));
        }
        out
    }
}

fn repository_list(
    ui: &mut Ui,
    id: &'static str,
    columns: &[table::Column],
    repositories: &mut Repositories,
    owners: bool,
) {
    let Some(list) = &repositories.list else {
        ui.allocate_ui(vec2(ui.available_width(), LIST_HEIGHT), |ui| {
            ui.set_min_height(LIST_HEIGHT);
            if repositories.task.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr("Loading..."));
                });
            } else if owners {
                note(ui, tr("Search for a repository, or name a user."));
            } else {
                note(ui, tr("The repositories could not be read."));
            }
        });
        return;
    };
    let items = &list.items;
    let selected = repositories.selected;
    let yes = |b: bool| Cow::Borrowed(if b { tr("Yes") } else { tr("No") });
    let response = table::show(
        ui,
        id,
        columns,
        items.len(),
        LIST_HEIGHT,
        selected,
        &mut repositories.scroll,
        |at| {
            let repo = &items[at];
            let mut cells = vec![Cow::Borrowed(repo.slug.name.as_str())];
            if owners {
                cells.push(Cow::Borrowed(repo.slug.owner.as_str()));
            }
            cells.push(yes(repo.fork));
            cells.push(Cow::Owned(repo.forks.to_string()));
            if !owners {
                cells.push(yes(repo.private));
            }
            Row {
                cells,
                label: repo.slug.full_name(),
                selected: Some(at) == selected,
                icon: None,
            }
        },
        None,
    );
    let empty = items.is_empty();
    let cut = list.more.then_some(items.len());
    if let Some(at) = response.clicked.map(|c| c.0).or(response.moved) {
        repositories.selected = Some(at);
    }
    if empty {
        ui.label(tr("No repositories."));
    } else if let Some(shown) = cut {
        ui.label(trf("Only the first {0} are listed.", &[&shown]));
    }
}
