//! "Create Pull Request" (GE's `CreatePullRequestForm`): ask the owner of another repository on
//! GitHub to merge a branch of the own one.

use gitext_i18n::{tr, trf};
use std::io::Read as _;
use std::path::Path;

use egui::{Context, ScrollArea, Ui, vec2};
use gitext_git::GitRunner;
use gitext_ui::theme::metrics;
use gitext_ui::widgets;

use super::api::{Failure, Kind, Listed, NewPullRequest};
use super::hosted::{HostedRemote, Remotes};
use super::session::{Account, Env, Task, finished};
use super::{NO_REMOTE, Outcome, Repo};
use crate::branch_dialogs::{error_line, group, labeled};
use crate::dialogs;
use crate::web::open_page;

const WIDTH: f32 = 546.0;
const LABEL: f32 = 112.0;
const TITLE: &str = "Create Pull Request";
/// The pull request template that is read is this large at most.
const TEMPLATE_LIMIT: u64 = 64 * 1024;

/// The branches of one side and the chosen one.
#[derive(Default)]
struct Branches {
    task: Option<Task<(Listed<String>, String)>>,
    list: Option<Listed<String>>,
    chosen: String,
    error: Option<String>,
}

impl Branches {
    /// Take over the answer: `preferred` is chosen if it is there, else the default branch.
    fn take(&mut self, preferred: Option<&str>) -> Option<Failure> {
        match finished(&mut self.task)? {
            Ok((list, default)) => {
                let has = |name: &str| list.items.iter().any(|b| b == name);
                self.chosen = preferred
                    .filter(|name| has(name))
                    .or(Some(default.as_str()).filter(|name| has(name)))
                    .map(str::to_owned)
                    .or_else(|| list.items.first().cloned())
                    .unwrap_or_default();
                self.list = Some(list);
                None
            }
            Err(failure) => Some(failure),
        }
    }

    fn combo(&mut self, ui: &mut Ui, caption: &str, id: &'static str) {
        labeled(ui, caption, LABEL, |ui, label| {
            let text = if self.task.is_some() {
                tr("Loading...")
            } else {
                &self.chosen
            };
            egui::ComboBox::from_id_salt(id)
                .width((ui.available_width() - 8.0).max(0.0))
                .truncate()
                .selected_text(text)
                .show_ui(ui, |ui| {
                    for name in self.list.iter().flat_map(|l| &l.items) {
                        ui.selectable_value(&mut self.chosen, name.clone(), name);
                    }
                })
                .response
                .labelled_by(label);
        });
        if let Some(list) = self.list.as_ref().filter(|l| l.more) {
            ui.label(trf(
                "Only the first {0} branches are listed.",
                &[&list.items.len()],
            ));
        }
        if let Some(why) = &self.error {
            error_line(ui, why);
        }
    }
}

pub(super) struct CreatePullRequest {
    repo: Repo,
    reading: Option<Task<Remotes>>,
    remotes: Option<Remotes>,
    account: Option<Account>,
    /// The remotes of other owners, once the account is known.
    targets: Option<Vec<HostedRemote>>,
    /// The first remote of the account's own.
    mine: Option<HostedRemote>,
    target: usize,
    source: Branches,
    base: Branches,
    title: String,
    /// The title the program put there: only that one is replaced.
    suggested: String,
    /// The branch the title was last looked up for.
    title_of: String,
    title_task: Option<Task<Option<String>>>,
    /// What the title was when that was asked.
    title_expected: String,
    body: String,
    template: Option<Task<Option<String>>>,
    creating: Option<Task<NewPullRequest>>,
    created: Option<NewPullRequest>,
    error: Option<String>,
}

/// `.github/PULL_REQUEST_TEMPLATE.md` of the working directory. Its text is sent to GitHub, so
/// a link must not lead out of the repository.
fn read_template(root: &Path) -> Result<Option<String>, Failure> {
    let failed = |why: String| {
        Failure::other(format!(
            "{}\n{}",
            tr("Failed to load PR template from file."),
            why
        ))
    };
    let path = root.join(".github").join("PULL_REQUEST_TEMPLATE.md");
    if !path.is_file() {
        return Ok(None);
    }
    let real = path.canonicalize().map_err(|e| failed(e.to_string()))?;
    let root = root.canonicalize().map_err(|e| failed(e.to_string()))?;
    if !real.starts_with(&root) {
        return Err(failed(
            tr("It is a link that leads out of the repository.").to_owned(),
        ));
    }
    let file = std::fs::File::open(&real).map_err(|e| failed(e.to_string()))?;
    let mut text = Vec::new();
    file.take(TEMPLATE_LIMIT)
        .read_to_end(&mut text)
        .map_err(|e| failed(e.to_string()))?;
    Ok(Some(String::from_utf8_lossy(&text).replace("\r\n", "\n")))
}

/// The subject of the newest commit of `branch` as `remote` has it.
fn subject(git: &GitRunner, remote: &str, branch: &str) -> Option<String> {
    // The full name: a tag may be called like the branch.
    let revision = format!("refs/remotes/{remote}/{branch}");
    let out = git
        .run(["log", "-1", "--format=%s", &revision, "--"])
        .ok()?;
    out.success().then(|| out.stdout_lossy().trim().to_owned())
}

impl CreatePullRequest {
    pub(super) fn new(ctx: &Context, repo: Repo) -> Self {
        let root = repo.root.clone();
        Self {
            reading: Some(repo.read_remotes(ctx)),
            template: Some(Task::local(ctx, move || read_template(&root))),
            repo,
            remotes: None,
            account: None,
            targets: None,
            mine: None,
            target: 0,
            source: Branches::default(),
            base: Branches::default(),
            title: String::new(),
            suggested: String::new(),
            title_of: String::new(),
            title_task: None,
            title_expected: String::new(),
            body: String::new(),
            creating: None,
            created: None,
            error: None,
        }
    }

    pub(super) fn root(&self) -> &Path {
        &self.repo.root
    }

    fn take_local(&mut self) {
        if let Some(read) = finished(&mut self.reading) {
            match read {
                Err(failure) => self.error = Some(failure.text),
                Ok(remotes) => match remotes.preferred() {
                    Some(preferred) => {
                        self.account = Some(Account::new(&preferred.slug.host));
                        self.remotes = Some(remotes);
                    }
                    None => self.error = Some(tr(NO_REMOTE).to_owned()),
                },
            }
        }
        match finished(&mut self.template) {
            None => {}
            Some(Ok(text)) => {
                if let Some(text) = text
                    && self.body.is_empty()
                {
                    self.body = text;
                }
            }
            Some(Err(failure)) => self.error = Some(failure.text),
        }
    }

    /// Once the account is known: whose the remotes are.
    fn split(&mut self, ctx: &Context, out: &mut Outcome) {
        if self.targets.is_some() {
            return;
        }
        let (Some(account), Some(remotes)) = (&self.account, &self.remotes) else {
            return;
        };
        let Some(login) = account.login() else { return };
        let (mine, targets): (Vec<_>, Vec<_>) = remotes
            .hosted
            .iter()
            .filter(|r| r.slug.host == account.host)
            .cloned()
            .partition(|r| r.slug.owner.eq_ignore_ascii_case(login));
        if targets.is_empty() {
            out.message = Some((
                tr("Error"),
                tr(
                    "Failed to create pull request.\nPlease clone GitHub repository before pull \
                 request.",
                )
                .to_owned(),
            ));
            out.close = true;
            return;
        }
        self.mine = mine.into_iter().next();
        if self.mine.is_none() {
            self.source.error = Some(trf(
                "None of the remotes of this repository belongs to {0}: there is no branch \
                 of yours to ask for.",
                &[&login],
            ));
        }
        self.targets = Some(targets);
        self.target = 0;
        self.load_target(ctx);
        self.load_source(ctx);
    }

    fn load_branches(&mut self, ctx: &Context, remote: &HostedRemote, source: bool) {
        let Some(api) = self.account.as_ref().and_then(Account::api) else {
            return;
        };
        let slug = remote.slug.clone();
        let task = Task::spawn(ctx, api, move |api| {
            let branches = api.branches(&slug)?;
            Ok((branches, api.repository(&slug)?.default_branch))
        });
        let side = if source {
            &mut self.source
        } else {
            &mut self.base
        };
        *side = Branches {
            task: Some(task),
            ..Branches::default()
        };
    }

    fn load_source(&mut self, ctx: &Context) {
        if let Some(mine) = self.mine.clone() {
            self.load_branches(ctx, &mine, true);
        }
    }

    fn load_target(&mut self, ctx: &Context) {
        let target = self.targets.as_ref().and_then(|t| t.get(self.target));
        if let Some(target) = target.cloned() {
            self.load_branches(ctx, &target, false);
        }
    }

    fn take_answers(&mut self, ctx: &Context, env: &mut Env<'_>) {
        let current = self.remotes.as_ref().and_then(|r| r.branch.clone());
        let mut refused = None;
        for (side, preferred) in [
            (&mut self.source, current.as_deref()),
            (&mut self.base, None),
        ] {
            if let Some(failure) = side.take(preferred) {
                if failure.kind == Kind::Unauthorized {
                    refused = Some(failure.text);
                } else {
                    side.error = Some(format!(
                        "{}\n{}",
                        tr("Fail to load target branches"),
                        failure.text
                    ));
                }
            }
        }
        match finished(&mut self.creating) {
            None => {}
            Some(Ok(created)) => {
                self.created = Some(created);
                self.error = None;
            }
            Some(Err(failure)) if failure.kind == Kind::Unauthorized => {
                refused = Some(failure.text);
            }
            Some(Err(failure)) => {
                self.error = Some(format!(
                    "{}\n{}",
                    tr("Failed to create pull request."),
                    failure.text
                ));
            }
        }
        if let Some(why) = refused
            && let Some(account) = &mut self.account
        {
            account.refused(ctx, env, why);
            // Everything is read again with the next token.
            self.targets = None;
            self.source = Branches::default();
            self.base = Branches::default();
        }
    }

    /// Suggest the subject of the chosen branch as the title, unless the user typed one.
    fn suggest_title(&mut self, ctx: &Context) {
        if let Some(Ok(Some(subject))) = finished(&mut self.title_task)
            && self.title == self.title_expected
        {
            self.title.clone_from(&subject);
            self.suggested = subject;
        }
        if self.source.chosen.is_empty() || self.source.chosen == self.title_of {
            return;
        }
        self.title_of.clone_from(&self.source.chosen);
        // The answer about the branch before is lost.
        self.title_task = None;
        if self.title != self.suggested {
            return;
        }
        let Some(mine) = &self.mine else { return };
        self.title_expected.clone_from(&self.title);
        let (git, remote) = (self.repo.git.clone(), mine.name.clone());
        let branch = self.source.chosen.clone();
        self.title_task = Some(Task::local(ctx, move || {
            Ok(subject(&git, &remote, &branch))
        }));
    }

    fn create(&mut self, ctx: &Context) {
        self.error = None;
        let title = self.title.trim().to_owned();
        if title.is_empty() {
            self.error = Some(tr("You must specify a title.").to_owned());
            return;
        }
        let (Some(api), Some(mine), Some(target)) = (
            self.account.as_ref().and_then(Account::api),
            self.mine.as_ref(),
            self.targets.as_ref().and_then(|t| t.get(self.target)),
        ) else {
            return;
        };
        let head = format!("{}:{}", mine.slug.owner, self.source.chosen);
        let (slug, base) = (target.slug.clone(), self.base.chosen.clone());
        let body = self.body.trim().to_owned();
        self.creating = Some(Task::spawn(ctx, api, move |api| {
            api.create_pull_request(&slug, &head, &base, &title, &body)
        }));
    }

    fn form(&mut self, ui: &mut Ui) {
        let Some(targets) = &self.targets else {
            if self.error.is_none() && self.account.as_ref().is_none_or(|a| a.api().is_some()) {
                ui.spinner();
            }
            return;
        };
        let names: Vec<String> = targets.iter().map(|r| r.slug.full_name()).collect();
        let mut target = self.target;
        labeled(ui, tr("Target repository:"), LABEL, |ui, label| {
            egui::ComboBox::from_id_salt("github_pr_target")
                .width((ui.available_width() - 8.0).max(0.0))
                .truncate()
                .selected_text(names.get(target).map_or("", String::as_str))
                .show_ui(ui, |ui| {
                    for (at, name) in names.iter().enumerate() {
                        ui.selectable_value(&mut target, at, name);
                    }
                })
                .response
                .labelled_by(label);
        });
        if target != self.target {
            self.target = target;
            self.load_target(ui.ctx());
        }
        self.source
            .combo(ui, tr("Your branch:"), "github_pr_source");
        self.base.combo(ui, tr("Target branch:"), "github_pr_base");
        group(ui, tr("Pull request data"), |ui| {
            labeled(ui, tr("Title:"), 48.0, |ui, label| {
                let size = vec2(ui.available_width(), metrics::TEXT_BOX_HEIGHT);
                ui.add_sized(size, widgets::text_box(&mut self.title))
                    .labelled_by(label);
            });
            let label = ui.label(tr("Body:"));
            let height = (ui.ctx().content_rect().height() - 360.0).clamp(48.0, 150.0);
            widgets::scroll_area(
                ui,
                ScrollArea::vertical()
                    .id_salt("github_pr_body")
                    .max_height(height)
                    .min_scrolled_height(height),
                |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.body)
                            .desired_rows(5)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(label.id);
                },
            );
        });
    }

    fn result(ui: &mut Ui, created: &NewPullRequest) {
        ui.label(tr("Done"));
        ui.add(egui::Label::new(trf("Pull request #{0} was created.", &[&created.number])).wrap());
        if ui.link(&created.url).clicked() {
            open_page(ui.ctx(), &created.url);
        }
    }

    pub(super) fn show(&mut self, ctx: &Context, env: &mut Env<'_>) -> Outcome {
        let mut out = Outcome::default();
        self.take_local();
        if let Some(account) = &mut self.account {
            account.poll(ctx, env);
        }
        self.take_answers(ctx, env);
        self.split(ctx, &mut out);
        self.suggest_title(ctx);
        if out.close {
            return out;
        }
        let width = WIDTH.min(ctx.content_rect().width() - 16.0);
        let (leave, close) = dialogs::dialog(ctx, "github_create_pr", tr(TITLE), width, |ui| {
            super::scrolling(ui, |ui| self.body(ui, env))
        });
        out.close = leave || close;
        out
    }

    /// The content of the window; whether "Close" was clicked.
    fn body(&mut self, ui: &mut Ui, env: &mut Env<'_>) -> bool {
        let connected = match &mut self.account {
            Some(account) => account.show(ui, env),
            None => false,
        };
        if let Some(created) = &self.created {
            Self::result(ui, created);
        } else if connected {
            self.form(ui);
        }
        if let Some(why) = &self.error {
            error_line(ui, why);
        }
        ui.add_space(8.0);
        let size = vec2(
            metrics::DIALOG_BUTTON_MIN_WIDTH,
            metrics::DIALOG_BUTTON_HEIGHT,
        );
        let ready = connected
            && self.creating.is_none()
            && !self.source.chosen.is_empty()
            && !self.base.chosen.is_empty();
        let mut close = false;
        ui.horizontal(|ui| {
            if self.created.is_none()
                && ui
                    .add_enabled(ready, egui::Button::new(tr("Create")).min_size(size))
                    .clicked()
            {
                let ctx = ui.ctx().clone();
                self.create(&ctx);
            }
            if self.creating.is_some() {
                ui.spinner();
                ui.label(tr("Creating..."));
            }
            close = ui
                .add(egui::Button::new(tr("Close")).min_size(size))
                .clicked();
        });
        close
    }
}
