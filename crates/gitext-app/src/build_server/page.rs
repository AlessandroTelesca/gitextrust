//! The "Build server integration" page of the settings dialog, for the repository shown: the
//! server type, its fields, the suggestion from the remotes, the lookups that fill in fields
//! and TeamCity's build chooser.
//!
//! Only the buttons that say so ask a server, and only the one the fields name.

use gitext_i18n::{tr, trf};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use egui::{Context, Id, Key, Response, Ui, ViewportId, vec2};
use gitext_git::{CancelToken, GitRunner, list_remotes};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::widgets;

use super::chooser::{self, Chooser};
use super::client::Login;
use super::credentials_dialog::{Answer, LoginDialog, forget_field, secret_field};
use super::settings::{self, BuildSettings, ServerKind};
use super::{APPVEYOR_API, GITHUB_API, adapters, detect, login};
use crate::branch_dialogs::{DropDown, error_line, group};
use crate::config::ConfigDir;
use crate::http::Cancel;
use crate::web::open_page;

const INFO: &str = "Git Extensions can integrate with build servers to supply per-commit \
                    Continuous Integration information.";
const HELPER: &str = "Tokens and passwords are kept by git's credential helpers, not in the \
                      settings.";
const CAPTION: f32 = 160.0;
/// Below this width a caption stands above its field.
const NARROW: f32 = 340.0;
const GITHUB_TOKEN_PAGE: &str = "https://github.com/settings/personal-access-tokens/new";
/// The names of remotes that decide which project's builds are meant, in this order (GE's
/// `PrioritizedBuildServerRemoteNames`).
const PRIORITY: [&str; 3] = ["upstream", "origin", "remote"];

/// The repository the page is about.
pub(crate) struct Target {
    pub(crate) common_dir: PathBuf,
    pub(crate) work_tree: Option<PathBuf>,
    pub(crate) folder: String,
    pub(crate) config: ConfigDir,
    /// git in that repository.
    pub(crate) git: GitRunner,
}

/// What the page saved.
pub(crate) struct Saved {
    pub(crate) common_dir: PathBuf,
    pub(crate) settings: BuildSettings,
    /// A login typed on the page, to be kept by git's helpers.
    pub(crate) login: Option<Login>,
    /// What was not saved, and why.
    pub(crate) warning: Option<String>,
    /// The stored login was to be removed: one entered before is not to be used either.
    pub(crate) forgot: bool,
}

/// What is read from the repository when the page is first shown.
#[derive(Default)]
struct Facts {
    /// Names and addresses, the ones that count first.
    remotes: Vec<(String, String)>,
    tracked: Option<BuildSettings>,
}

fn read_facts(target_git: &GitRunner, work_tree: Option<&PathBuf>) -> Facts {
    let mut remotes: Vec<(String, String)> = list_remotes(target_git)
        .unwrap_or_default()
        .into_iter()
        .map(|r| (r.name, r.fetch_url))
        .collect();
    remotes.sort_by_key(|(name, _)| {
        PRIORITY
            .iter()
            .position(|p| name.eq_ignore_ascii_case(p))
            .unwrap_or(PRIORITY.len())
    });
    Facts {
        remotes,
        tracked: work_tree.and_then(|w| BuildSettings::from_tracked(w)),
    }
}

/// What a remote suggests.
struct Suggestion {
    kind: ServerKind,
    remote: String,
    fields: [(&'static str, String); 2],
}

fn suggest(remotes: &[(String, String)]) -> Option<Suggestion> {
    let github = remotes.iter().find_map(|(name, url)| {
        let (owner, repository) = detect::github(url)?;
        Some(Suggestion {
            kind: ServerKind::GitHubActions,
            remote: name.clone(),
            fields: [
                (settings::GITHUB_OWNER, owner),
                (settings::GITHUB_REPOSITORY, repository),
            ],
        })
    });
    github.or_else(|| {
        remotes.iter().find_map(|(name, url)| {
            let (project, repository) = detect::azure(url)?;
            Some(Suggestion {
                kind: ServerKind::AzureDevOps,
                remote: name.clone(),
                fields: [
                    (settings::AZURE_URL, project),
                    (settings::AZURE_REPOSITORY, repository),
                ],
            })
        })
    })
}

/// Fill the empty fields of the chosen server from the remotes, as GE's detectors and settings
/// controls do.
fn fill_from_remotes(edit: &mut BuildSettings, remotes: &[(String, String)]) {
    let Some(kind) = edit.kind else { return };
    if let Some(found) = suggest(remotes).filter(|s| s.kind == kind) {
        for (key, value) in found.fields {
            if edit.get(key).is_empty() {
                edit.set(key, value);
            }
        }
    }
    // Azure DevOps Server on one's own computers, which the suggestion does not know.
    if kind == ServerKind::AzureDevOps
        && edit.get(settings::AZURE_URL).is_empty()
        && let Some(project) = remotes
            .iter()
            .find_map(|(_, url)| detect::azure_project(url))
    {
        edit.set(settings::AZURE_URL, project);
    }
    if kind == ServerKind::GitLab && edit.get(settings::GITLAB_URL).is_empty() {
        let host = remotes
            .iter()
            .filter(|(_, url)| detect::github(url).is_none() && detect::azure(url).is_none())
            .find_map(|(_, url)| detect::gitlab(url))
            .map(|(host, ..)| host);
        if let Some(host) = host {
            edit.set(settings::GITLAB_URL, format!("https://{host}"));
        }
    }
}

/// The `namespace/name` of the remote on the instance at `url`, else of one that may be
/// GitLab's.
fn gitlab_project(remotes: &[(String, String)], url: &str) -> Option<String> {
    let host = |address: &str| {
        let after = address.split_once("://").map_or(address, |(_, rest)| rest);
        let end = after.find(['/', ':']).unwrap_or(after.len());
        after[..end].to_ascii_lowercase()
    };
    let mut others = remotes
        .iter()
        .filter(|(_, remote)| detect::github(remote).is_none() && detect::azure(remote).is_none());
    let found = remotes
        .iter()
        .filter_map(|(_, remote)| detect::gitlab(remote))
        .find(|(server, ..)| host(server) == host(url))
        .or_else(|| others.find_map(|(_, remote)| detect::gitlab(remote)));
    found.map(|(_, namespace, name)| format!("{namespace}/{name}"))
}

/// What a lookup on the server found.
enum Found {
    ProjectId(u64),
    Definition(String),
    BuildType { project: String, id: String },
}

/// The fields with a regular expression, and their names.
const EXPRESSIONS: [(&str, &str); 3] = [
    (settings::JENKINS_IGNORE, "Ignore build for branch"),
    (settings::AZURE_DEFINITION, "Build definition name"),
    (settings::TEAMCITY_FILTER, "Build Id Filter"),
];

fn valid_expression(key: &str, value: &str) -> bool {
    // A name with `*` is a wildcard to Azure DevOps.
    if key == settings::AZURE_DEFINITION && !value.contains(['(', '[', '\\', '{']) {
        return true;
    }
    regex::Regex::new(value).is_ok()
}

pub(crate) struct BuildPage {
    target: Option<Target>,
    /// What the file says.
    before: BuildSettings,
    /// What the page shows when nothing was touched.
    baseline: BuildSettings,
    pub(crate) edit: BuildSettings,
    /// A token typed here.
    token: String,
    /// A login entered in the dialog of this page.
    entered: Option<Login>,
    /// The stored login is to be removed.
    forget: bool,
    facts: Option<Facts>,
    reading: Option<Receiver<Facts>>,
    looking: Option<(Receiver<Result<Found, String>>, Cancel)>,
    /// The address of a build page, to take fields from.
    pasted: String,
    message: Option<String>,
    prefilled: bool,
    dialog: Option<LoginDialog>,
    chooser: Option<Chooser>,
    secret_field: Option<Id>,
}

impl Drop for BuildPage {
    fn drop(&mut self) {
        if let Some((_, cancel)) = &self.looking {
            cancel.cancel();
        }
    }
}

impl BuildPage {
    /// An error leaves the page without its repository, so that nothing is written over a
    /// file that cannot be read.
    pub(crate) fn new(target: Option<Target>) -> Result<Self, (Box<Self>, String)> {
        let saved = match &target {
            Some(t) => BuildSettings::of(&t.config, &t.common_dir),
            None => Ok(BuildSettings::default()),
        };
        match saved {
            Ok(saved) => Ok(Self::with(target, saved)),
            Err(e) => Err((
                Box::new(Self::with(None, BuildSettings::default())),
                trf("Cannot read the build server settings: {0}", &[&e]),
            )),
        }
    }

    fn with(target: Option<Target>, saved: BuildSettings) -> Self {
        Self {
            target,
            before: saved.clone(),
            baseline: saved.clone(),
            edit: saved,
            token: String::new(),
            entered: None,
            forget: false,
            facts: None,
            reading: None,
            looking: None,
            pasted: String::new(),
            message: None,
            prefilled: false,
            dialog: None,
            chooser: None,
            secret_field: None,
        }
    }

    /// Save what was changed. `None` if nothing was.
    pub(crate) fn save(&mut self, ctx: &Context) -> Result<Option<Saved>, String> {
        let Some(target) = &self.target else {
            return Ok(None);
        };
        if self.edit == self.baseline
            && self.token.trim().is_empty()
            && self.entered.is_none()
            && !self.forget
        {
            return Ok(None);
        }
        self.edit.tidy();
        let mut refused = None;
        for (key, name) in EXPRESSIONS {
            if !valid_expression(key, self.edit.get(key)) {
                self.edit.set(key, self.before.get(key));
                refused = Some(trf(
                    "The \"{0}\" regular expression is not valid and was not saved.",
                    &[&tr(name)],
                ));
            }
        }
        let typed = self.token.trim();
        let login = if typed.is_empty() {
            self.entered.take()
        } else {
            Some(Login::Token(typed.to_owned()))
        };
        if let Some(login) = &login {
            self.edit.use_login = *login != Login::Guest;
        }
        if self.forget && login.is_none() {
            self.edit.use_login = false;
        }
        self.edit
            .store(&self.before, &target.config, &target.common_dir)
            .map_err(|e| trf("Cannot save the build server settings: {0}", &[&e]))?;
        let forgot = std::mem::take(&mut self.forget) && login.is_none();
        if forgot {
            forget_stored(ctx, target, &self.before);
        }
        self.token.clear();
        if let Some(field) = self.secret_field {
            forget_field(ctx, field);
        }
        self.before = self.edit.clone();
        self.baseline = self.edit.clone();
        let saved = Saved {
            common_dir: target.common_dir.clone(),
            settings: self.edit.clone(),
            login: login.filter(|l| *l != Login::Guest),
            warning: refused,
            forgot,
        };
        Ok(Some(saved))
    }

    fn poll(&mut self, ctx: &Context) {
        if self.facts.is_none()
            && self.reading.is_none()
            && let Some(target) = &self.target
        {
            let (tx, rx) = mpsc::channel();
            let (git, work_tree) = (target.git.clone(), target.work_tree.clone());
            let wake = ctx.clone();
            let spawned = std::thread::Builder::new()
                .name("build-server-remotes".into())
                .spawn(move || {
                    let _ = tx.send(read_facts(&git, work_tree.as_ref()));
                    wake.request_repaint_of(ViewportId::ROOT);
                });
            if spawned.is_ok() {
                self.reading = Some(rx);
            }
        }
        if let Some(rx) = &self.reading
            && let Ok(facts) = rx.try_recv()
        {
            self.reading = None;
            // A repository that was never set up gets what it brought along to start from.
            if self.before.kind.is_none()
                && self.edit == self.before
                && let Some(tracked) = &facts.tracked
            {
                self.edit = tracked.clone();
                self.edit.repository = self.before.repository.clone();
                fill_from_remotes(&mut self.edit, &facts.remotes);
                self.baseline = self.edit.clone();
                self.prefilled = true;
            }
            self.facts = Some(facts);
        }
        if let Some((rx, _)) = &self.looking
            && let Ok(found) = rx.try_recv()
        {
            self.looking = None;
            match found {
                Ok(Found::ProjectId(id)) => {
                    self.edit.set(settings::GITLAB_PROJECT, id.to_string());
                }
                Ok(Found::Definition(name)) => {
                    self.edit.set(settings::AZURE_DEFINITION, name);
                }
                Ok(Found::BuildType { project, id }) => {
                    self.edit.set(settings::TEAMCITY_PROJECT, project);
                    self.edit.set(settings::TEAMCITY_FILTER, id);
                }
                Err(e) => self.message = Some(e),
            }
        }
    }

    /// Run `work`, which asks a server, on a thread. It gets the login to use: what was typed
    /// here, else what the helpers have.
    fn look_up(
        &mut self,
        ctx: &Context,
        work: impl FnOnce(&Login, &Cancel) -> Result<Found, String> + Send + 'static,
    ) {
        let Some(target) = &self.target else { return };
        let Some(kind) = self.edit.kind else { return };
        let typed = self.token.trim();
        let chosen = if typed.is_empty() {
            self.entered.clone()
        } else {
            Some(Login::Token(typed.to_owned()))
        };
        let address = login::address(kind, &self.edit, GITHUB_API, APPVEYOR_API).to_owned();
        let place = login::place(kind, &self.edit, &address);
        let use_login = self.edit.use_login;
        let git = target.git.clone();
        let cancel = Cancel::default();
        let token = cancel.clone();
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("build-server-lookup".into())
            .spawn(move || {
                let stored = || {
                    let place = place.as_ref().filter(|_| use_login)?;
                    login::fill(&git, place, &CancelToken::new())
                };
                let login = chosen.or_else(stored).unwrap_or_default();
                let _ = tx.send(work(&login, &token));
                wake.request_repaint_of(ViewportId::ROOT);
            });
        if spawned.is_ok() {
            self.message = None;
            self.looking = Some((rx, cancel));
        }
    }

    /// The dialogs that lie over the settings dialog.
    pub(crate) fn show_over(&mut self, ctx: &Context) {
        if let Some(mut dialog) = self.dialog.take() {
            match dialog.show(ctx) {
                Answer::Open => self.dialog = Some(dialog),
                Answer::Cancel => ctx.request_repaint(),
                Answer::Ok(login) => {
                    self.entered = Some(login);
                    self.forget = false;
                    self.token.clear();
                    ctx.request_repaint();
                }
            }
        }
        if let Some(mut chooser) = self.chooser.take() {
            match chooser.show(ctx) {
                chooser::Answer::Open => self.chooser = Some(chooser),
                chooser::Answer::Cancel => ctx.request_repaint(),
                chooser::Answer::Chosen { project, id } => {
                    self.edit.set(settings::TEAMCITY_PROJECT, project);
                    self.edit.set(settings::TEAMCITY_FILTER, id);
                    ctx.request_repaint();
                }
            }
        }
    }

    pub(crate) fn has_dialog(&self) -> bool {
        self.dialog.is_some() || self.chooser.is_some()
    }

    /// The page. Returns whether Enter was pressed in a field.
    pub(crate) fn show(&mut self, ui: &mut Ui) -> bool {
        self.poll(ui.ctx());
        let mut enter = false;
        if self.target.is_none() {
            ui.label(tr(INFO));
            ui.label(tr(
                "Open a repository first: these settings are kept for each repository.",
            ));
            return false;
        }
        ui.label(tr(INFO));
        ui.label(tr(
            "A server is asked only once this is switched on here. The settings are kept on \
             this computer, for this repository.",
        ));
        if self.prefilled {
            ui.label(tr(
                "Filled in from the repository's GitExtensions.settings file: check the \
                 server's address before switching this on.",
            ));
        }
        ui.checkbox(
            &mut self.edit.enabled,
            tr("Enable build server integration"),
        );
        ui.checkbox(&mut self.edit.show_report, tr("Show build result page"));
        self.kind_box(ui);
        self.suggestion(ui);
        match self.edit.kind {
            None => {}
            Some(ServerKind::GitHubActions) => enter |= self.github(ui),
            Some(ServerKind::GitLab) => enter |= self.gitlab(ui),
            Some(ServerKind::Jenkins) => enter |= self.jenkins(ui),
            Some(ServerKind::AppVeyor) => enter |= self.appveyor(ui),
            Some(ServerKind::AzureDevOps) => enter |= self.azure(ui),
            Some(ServerKind::TeamCity) => enter |= self.teamcity(ui),
        }
        if self.looking.is_some() {
            ui.label(tr("Asking the server..."));
        }
        if let Some(message) = &self.message {
            error_line(ui, message);
        }
        enter
    }

    fn kind_box(&mut self, ui: &mut Ui) {
        let names: Vec<String> = std::iter::once(tr("None"))
            .chain(ServerKind::ALL.iter().map(|k| tr(k.name())))
            .map(str::to_owned)
            .collect();
        let current = self.edit.kind.map_or(0, |kind| {
            1 + ServerKind::ALL.iter().position(|k| *k == kind).unwrap_or(0)
        });
        let mut picked = None;
        row(ui, tr("Build server type"), |ui, label| {
            let (response, pick) = DropDown {
                id: ui.make_persistent_id("build_server_type"),
                size: vec2(ui.available_width().min(360.0), metrics::TEXT_BOX_HEIGHT),
                name: "",
                shown: &names[current],
                current: Some(current),
                focusable: true,
            }
            .show(ui, &names);
            response.labelled_by(label);
            picked = pick;
        });
        if let Some(at) = picked {
            self.edit.kind = at.checked_sub(1).map(|at| ServerKind::ALL[at]);
            self.message = None;
            self.token.clear();
            self.entered = None;
            self.forget = false;
            // The login belongs to the server.
            self.edit.use_login = self.edit.kind == self.before.kind && self.before.use_login;
            if let Some(facts) = &self.facts {
                fill_from_remotes(&mut self.edit, &facts.remotes);
            }
        }
    }

    /// What the remotes point to, if the page says something else.
    fn suggestion(&mut self, ui: &mut Ui) {
        let Some(found) = self.facts.as_ref().and_then(|f| suggest(&f.remotes)) else {
            return;
        };
        if self.edit.kind == Some(found.kind)
            && found
                .fields
                .iter()
                .all(|(key, _)| !self.edit.get(key).is_empty())
        {
            return;
        }
        let what = found
            .fields
            .iter()
            .map(|(_, value)| value.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        ui.horizontal_wrapped(|ui| {
            ui.label(trf(
                "The remote \"{0}\" points to {1} ({2}).",
                &[&found.remote, &found.kind.name(), &what],
            ));
            if ui.button(tr("Use it")).clicked() {
                self.edit.kind = Some(found.kind);
                for (key, value) in &found.fields {
                    self.edit.set(key, value.clone());
                }
                self.message = None;
            }
        });
    }

    /// A text box of the settings.
    fn field(&mut self, ui: &mut Ui, caption: &str, key: &'static str, hint: &str) -> bool {
        let mut value = self.edit.get(key).to_owned();
        let mut enter = false;
        row(ui, caption, |ui, label| {
            let size = vec2(ui.available_width(), metrics::TEXT_BOX_HEIGHT);
            let field = ui
                .add_sized(size, widgets::text_box(&mut value).hint_text(hint))
                .labelled_by(label);
            enter = pressed_enter(ui, &field);
        });
        self.edit.set(key, value);
        enter
    }

    /// The password box of a token, with what there is already.
    fn token_field(&mut self, ui: &mut Ui, caption: &str) -> bool {
        let mut enter = false;
        let stored = self.before.use_login && self.before.kind == self.edit.kind && !self.forget;
        row(ui, caption, |ui, label| {
            let width = ui.available_width();
            let field = secret_field(ui, &mut self.token, label, width);
            self.secret_field = Some(field.id);
            enter = pressed_enter(ui, &field);
        });
        ui.label(tr(HELPER));
        if stored {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("A login is stored; leave the field empty to keep it."));
                if ui.button(tr("Forget the stored login")).clicked() {
                    self.forget = true;
                }
            });
        }
        enter
    }

    /// The login of a server whose fields have no token.
    fn login_row(&mut self, ui: &mut Ui) {
        let used = match &self.entered {
            Some(login) => *login != Login::Guest,
            None => self.edit.use_login,
        };
        let mut open = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(if used {
                tr("Access: with a login kept by git's credential helpers.")
            } else {
                tr("Access: guest.")
            });
            open = ui.button(tr("Credentials...")).clicked();
        });
        if open && let Some(kind) = self.edit.kind {
            let address = login::address(kind, &self.edit, GITHUB_API, APPVEYOR_API);
            match login::place(kind, &self.edit, address) {
                Some(place) => self.dialog = Some(LoginDialog::new(kind, place)),
                None => self.message = Some(tr("Enter the server's URL first.").to_owned()),
            }
        }
    }

    fn github(&mut self, ui: &mut Ui) -> bool {
        let mut enter = false;
        group(ui, tr("GitHub Actions"), |ui| {
            enter |= self.field(ui, tr("API URL"), settings::GITHUB_API, GITHUB_API);
            enter |= self.field(ui, tr("Owner"), settings::GITHUB_OWNER, "");
            enter |= self.field(ui, tr("Repository"), settings::GITHUB_REPOSITORY, "");
            enter |= self.token_field(ui, tr("API Token"));
            if ui
                .link(tr("Create a GitHub personal access token"))
                .clicked()
            {
                open_page(ui.ctx(), GITHUB_TOKEN_PAGE);
            }
        });
        enter
    }

    fn gitlab(&mut self, ui: &mut Ui) -> bool {
        let mut enter = false;
        group(ui, tr("Gitlab"), |ui| {
            enter |= self.field(
                ui,
                tr("Instance URL"),
                settings::GITLAB_URL,
                "https://gitlab.com",
            );
            enter |= self.field(ui, tr("Project ID"), settings::GITLAB_PROJECT, "");
            if ui.button(tr("Get Project ID from server")).clicked() {
                self.get_project_id(ui.ctx());
            }
            enter |= self.token_field(ui, tr("Api Token"));
            if ui.link(tr("Go to token management page")).clicked() {
                let url = self.edit.get(settings::GITLAB_URL).trim_end_matches('/');
                let page = format!(
                    "{url}/-/profile/personal_access_tokens?\
                     name=GitExtensionsIntegration&scopes=api"
                );
                open_page(ui.ctx(), &page);
            }
        });
        enter
    }

    fn get_project_id(&mut self, ctx: &Context) {
        const FAILED: &str = "Failed to obtain project from server. Try to specify valid API \
                              token or check instance URL";
        let url = self.edit.get(settings::GITLAB_URL).trim().to_owned();
        let project = self
            .facts
            .as_ref()
            .and_then(|f| gitlab_project(&f.remotes, &url));
        let Some(project) = project else {
            self.message = Some(tr("No remote names a project.").to_owned());
            return;
        };
        self.look_up(ctx, move |login, cancel| {
            adapters::project_id(&url, login, cancel, &project)
                .map(Found::ProjectId)
                .map_err(|fail| format!("{} ({})", tr(FAILED), fail.text()))
        });
    }

    fn jenkins(&mut self, ui: &mut Ui) -> bool {
        let mut enter = false;
        let folder = self.folder();
        group(ui, tr("Jenkins"), |ui| {
            enter |= self.field(ui, tr("Jenkins server URL"), settings::JENKINS_URL, "");
            enter |= self.field(ui, tr("Project name"), settings::JENKINS_PROJECT, &folder);
            ui.label(tr("Several names separated by the | character."));
            enter |= self.field(
                ui,
                tr("Ignore build for branch"),
                settings::JENKINS_IGNORE,
                "",
            );
            self.login_row(ui);
        });
        enter
    }

    fn folder(&self) -> String {
        self.target
            .as_ref()
            .map(|t| t.folder.clone())
            .unwrap_or_default()
    }

    fn appveyor(&mut self, ui: &mut Ui) -> bool {
        let mut enter = false;
        group(ui, tr("AppVeyor"), |ui| {
            enter |= self.field(ui, tr("Account name"), settings::APPVEYOR_ACCOUNT, "");
            enter |= self.token_field(ui, tr("API Token"));
            ui.label(tr(
                "Token used to be able to query AppVeyor rest Api. You will find out in the \
                 user account menu.",
            ));
            enter |= self.field(ui, tr("Project(s) Name(s)"), settings::APPVEYOR_PROJECT, "");
            ui.label(tr(
                "If you want to use the result of different projects, separate your different \
                 projects names by a '|'.",
            ));
            let mut tests = self.edit.is_on(settings::APPVEYOR_TESTS);
            ui.checkbox(
                &mut tests,
                tr(
                    "Display test results in build status summary for each build result (network \
                 intensive!)",
                ),
            );
            self.edit
                .set(settings::APPVEYOR_TESTS, if tests { "true" } else { "" });
        });
        enter
    }

    /// A box for the address of a build page and the button that takes the fields from it.
    fn pasted_row(&mut self, ui: &mut Ui, button: &str) -> bool {
        let mut extract = false;
        row(ui, tr("Build result URL"), |ui, label| {
            let size = vec2(ui.available_width(), metrics::TEXT_BOX_HEIGHT);
            let field = ui
                .add_sized(
                    size,
                    widgets::text_box(&mut self.pasted).hint_text(tr("paste it here")),
                )
                .labelled_by(label);
            extract = pressed_enter(ui, &field);
        });
        extract | ui.button(button).clicked()
    }

    fn azure(&mut self, ui: &mut Ui) -> bool {
        let mut enter = false;
        group(ui, tr("Azure DevOps"), |ui| {
            if self.pasted_row(ui, tr("Extract data from a build result url")) {
                self.extract_azure(ui.ctx());
            }
            enter |= self.field(ui, tr("Project Url"), settings::AZURE_URL, "");
            ui.label(tr(
                "Examples:\n - https://dev.azure.com/yourorganization/projectname/\n - \
                 https://yourhost:8080/tfs/collectionname/projectname/\n - \
                 https://yourorganization.visualstudio.com/projectname/",
            ));
            enter |= self.field(ui, tr("Repository name"), settings::AZURE_REPOSITORY, "");
            enter |= self.field(
                ui,
                tr("Build definition name"),
                settings::AZURE_DEFINITION,
                "",
            );
            ui.label(tr(
                "All existing if left empty. If needed, use the '*' wildcard or enter a Regular \
                 Expression.",
            ));
            enter |= self.token_field(ui, tr("Rest Api Token"));
            let tokens = detect::azure_token_page(self.edit.get(settings::AZURE_URL));
            if ui
                .add_enabled(
                    tokens.is_some(),
                    egui::Link::new(tr("Go to token management page")),
                )
                .clicked()
                && let Some(page) = tokens
            {
                open_page(ui.ctx(), &page);
            }
            ui.label(tr(
                "You need to create a token with the following scopes:\n - 'Build (read)'\n - \
                 'Project and team (read)'",
            ));
        });
        enter
    }

    fn extract_azure(&mut self, ctx: &Context) {
        let Some((project, build)) = detect::azure_build(self.pasted.trim()) else {
            self.message = Some(
                tr(
                    "Could not extract data: this is not a valid build url. Paste the url of a \
                 build (it has a \"buildId\" parameter).",
                )
                .to_owned(),
            );
            return;
        };
        self.edit.set(settings::AZURE_URL, project.clone());
        if self.token.trim().is_empty() && !self.edit.use_login && self.entered.is_none() {
            self.message = Some(
                tr(
                    "Unable to retrieve build definition information without API token. Field will \
                 be left blank.",
                )
                .to_owned(),
            );
            return;
        }
        self.look_up(ctx, move |login, cancel| {
            adapters::definition_of_build(&project, login, cancel, build)
                .map(Found::Definition)
                .map_err(|fail| {
                    format!(
                        "{} ({})",
                        tr(
                            "Error while trying to retrieve build definition information from \
                            url.\n\nPlease ensure that the url is valid and that the API token has \
                            access to build and project information."
                        ),
                        fail.text()
                    )
                })
        });
    }

    fn teamcity(&mut self, ui: &mut Ui) -> bool {
        let mut enter = false;
        let folder = self.folder();
        group(ui, tr("TeamCity"), |ui| {
            if self.pasted_row(ui, tr("Extract the data from the build url")) {
                self.extract_teamcity(ui.ctx());
            }
            enter |= self.field(ui, tr("TeamCity server URL"), settings::TEAMCITY_URL, "");
            enter |= self.field(ui, tr("Project name"), settings::TEAMCITY_PROJECT, &folder);
            let has_url = !self.edit.get(settings::TEAMCITY_URL).trim().is_empty();
            if ui
                .add_enabled(has_url, egui::Button::new(tr("Choose the build...")))
                .clicked()
            {
                self.open_chooser(ui.ctx());
            }
            ui.label(tr("Several names splitted by | char"));
            enter |= self.field(
                ui,
                tr("Build Id Filter"),
                settings::TEAMCITY_FILTER,
                tr("Regexp"),
            );
            let mut guest = self.edit.is_on(settings::TEAMCITY_GUEST);
            ui.checkbox(&mut guest, tr("Log as guest to display the build report"));
            self.edit
                .set(settings::TEAMCITY_GUEST, if guest { "true" } else { "" });
            self.login_row(ui);
        });
        enter
    }

    fn extract_teamcity(&mut self, ctx: &Context) {
        let Some(build_type) = detect::teamcity_build_type(self.pasted.trim()) else {
            self.message = Some(
                tr(
                    "Build url not valid: paste the url of a build (it has a \"buildTypeId\" \
                 parameter).",
                )
                .to_owned(),
            );
            return;
        };
        let url = self.edit.get(settings::TEAMCITY_URL).to_owned();
        if url.trim().is_empty() {
            self.message = Some(tr("Enter the TeamCity server URL first.").to_owned());
            return;
        }
        self.look_up(ctx, move |login, cancel| {
            adapters::teamcity::Connection::new(&url, login, cancel)
                .and_then(|c| c.build_type(&build_type))
                .map(|t| Found::BuildType {
                    project: t.project,
                    id: t.id,
                })
                .map_err(|fail| fail.text().to_owned())
        });
    }

    fn open_chooser(&mut self, ctx: &Context) {
        let Some(target) = &self.target else { return };
        let url = self.edit.get(settings::TEAMCITY_URL).to_owned();
        let place = login::place(ServerKind::TeamCity, &self.edit, &url);
        let git = target.git.clone();
        let chosen = self.entered.clone();
        let use_login = self.edit.use_login;
        let login = move || {
            chosen
                .or_else(|| {
                    let place = place.as_ref().filter(|_| use_login)?;
                    login::fill(&git, place, &CancelToken::new())
                })
                .unwrap_or_default()
        };
        self.chooser = Some(Chooser::open(
            ctx,
            url,
            Box::new(login),
            self.edit.get(settings::TEAMCITY_PROJECT).to_owned(),
            self.edit.get(settings::TEAMCITY_FILTER).to_owned(),
        ));
    }
}

/// Make the helpers forget the login of the server of `settings`, on a thread.
fn forget_stored(ctx: &Context, target: &Target, settings: &BuildSettings) {
    let Some(kind) = settings.kind else { return };
    let address = login::address(kind, settings, GITHUB_API, APPVEYOR_API);
    let Some(place) = login::place(kind, settings, address) else {
        return;
    };
    let git = target.git.clone();
    let ctx = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("build-server-forget".into())
        .spawn(move || {
            let _ = login::forget(&git, &place);
            ctx.request_repaint_of(ViewportId::ROOT);
        });
    drop(spawned);
}

fn pressed_enter(ui: &Ui, field: &Response) -> bool {
    field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

/// A field with its caption beside it, or above it where the page is narrow.
fn row(ui: &mut Ui, caption: &str, add: impl FnOnce(&mut Ui, Id)) {
    if ui.available_width() < NARROW {
        let label = ui.label(egui::RichText::new(caption).color(palette().text));
        add(ui, label.id);
    } else {
        crate::branch_dialogs::labeled(ui, caption, CAPTION, add);
    }
}
