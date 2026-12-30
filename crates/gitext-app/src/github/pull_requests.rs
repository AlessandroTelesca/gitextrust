//! "View Pull Requests" (GE's `ViewPullRequestsForm`): the open pull requests of a hosted remote
//! with their discussion and diff; commenting, closing and fetching one.
//!
//! The discussion is shown as the plain text it was written as: nothing of it is rendered, and
//! nothing it names is loaded.

use gitext_i18n::{tr, trf};
use std::borrow::Cow;
use std::path::{Path, PathBuf};

use egui::{Align, Context, Frame, Margin, RichText, ScrollArea, Stroke, Ui, vec2};
use gitext_git::{
    CheckoutTarget, FetchOptions, FetchRemote, GitRunner, LocalChanges, ProgressEvent,
    RemoteContext, TagMode, add_remote, checkout, fetch, list_remotes, parse_patch_document,
    redact_passwords,
};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::widgets;

use super::api::{Discussion, Entry, Failure, Kind, Listed, PullRequest};
use super::git_job::{Done, Jobs};
use super::hosted::{self, Remotes};
use super::remotes::{self, Slug};
use super::session::{Account, Env, Task, finished};
use super::{NO_REMOTE, Outcome, Repo};
use crate::branch_dialogs::error_line;
use crate::browse::{ListScroll, note};
use crate::history_tools::table::{self, Row, column};
use crate::history_tools::view_patch::PatchFiles;
use crate::{dialogs, fmt};

const WIDTH: f32 = 754.0;
/// The buttons beside the list, where the window is wide enough.
const BUTTONS_WIDTH: f32 = 165.0;
const TITLE: &str = "View Pull Requests";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Diffs,
    Comments,
}

/// A change that was asked of GitHub and the pull request it is about.
struct Change {
    /// Empty once the answer is taken.
    task: Option<Task<()>>,
    slug: Slug,
    number: u64,
    /// The comment that was posted.
    text: String,
}

/// What a button beside the list asks for.
enum Git {
    Fetch,
    AddRemote,
}

pub(super) struct PullRequests {
    repo: Repo,
    jobs: Jobs,
    reading: Option<Task<Remotes>>,
    remotes: Option<Remotes>,
    /// The hosted remote shown.
    remote: usize,
    account: Option<Account>,
    /// A remote without pull requests is passed over while this holds.
    first_load: bool,
    list: Option<Listed<PullRequest>>,
    list_task: Option<Task<Listed<PullRequest>>>,
    list_error: Option<String>,
    selected: usize,
    scroll: ListScroll,
    discussion: Option<Discussion>,
    discussion_task: Option<Task<Discussion>>,
    discussion_error: Option<String>,
    scroll_to_end: bool,
    files: Option<PatchFiles>,
    diff_task: Option<Task<PatchFiles>>,
    diff_error: Option<String>,
    tab: Tab,
    comment: String,
    posting: Option<Change>,
    closing: Option<Change>,
    error: Option<String>,
    /// git did what was asked: the window goes with the process window.
    done: bool,
    checking_out: bool,
}

/// `git fetch --no-tags <source> refs/heads/<branch>:refs/heads/<local>`. Without `+`: a local
/// branch with commits of its own is not thrown away.
fn fetch_branch(
    git: &GitRunner,
    source: &str,
    branch: &str,
    local: &str,
    context: &RemoteContext,
    emit: &mut dyn FnMut(ProgressEvent),
) -> Done {
    let options = FetchOptions {
        remote: FetchRemote::Named(source.to_owned()),
        tags: TagMode::None,
        refspec: Some(format!("refs/heads/{branch}:refs/heads/{local}")),
        ..FetchOptions::default()
    };
    let result = fetch(git, &options, context, emit);
    // git exits with 1 for an update it refuses, and FETCH_HEAD then has what it brought. Its
    // "[rejected]" is in the user's language.
    let rejected = result.as_ref().is_ok_and(|r| r.exit == Some(1)) && {
        let tip = format!("refs/heads/{local}");
        git.run(["merge-base", "--is-ancestor", &tip, "FETCH_HEAD"])
            .is_ok_and(|out| out.code == Some(1))
    };
    let mut done = Done::of(result);
    if rejected {
        done.error = Some(trf(
            "The local branch {0} has commits that the branch of the pull request lacks \
             (yours, or it was force pushed). Rename or delete it, then fetch again.",
            &[&local],
        ));
    }
    done
}

/// What "Add remote and fetch" adds, fetches and checks out.
struct FromAuthor {
    remote: String,
    url: String,
    slug: Slug,
    branch: String,
    hosts: Vec<String>,
    check_out: bool,
}

fn add_and_fetch(
    git: &GitRunner,
    from: &FromAuthor,
    context: &RemoteContext,
    emit: &mut dyn FnMut(ProgressEvent),
) -> Done {
    let remotes = match list_remotes(git) {
        Ok(remotes) => remotes,
        Err(e) => return Done::failed(e.to_string()),
    };
    let name = &from.remote;
    if let Some(there) = remotes.iter().find(|r| r.name == *name) {
        let configured = git
            .run(["config", "--get", &format!("remote.{name}.url")])
            .map(|out| out.stdout_lossy().trim().to_owned())
            .ok();
        let same = hosted::hosted(there, configured.as_deref(), &from.hosts)
            .is_some_and(|h| h.slug.is(&from.slug));
        if !same {
            return Done::failed(trf(
                "ERROR: Remote with name {0} already exists but it points to a different \
                 repository!\nDetails: Is {1} expected {2}",
                &[&name, &redact_passwords(&there.fetch_url), &from.url],
            ));
        }
    } else if let Err(e) = add_remote(git, name, &from.url, None) {
        return Done::failed(format!(
            "{}\n{}",
            trf(
                "Could not add remote with name {0} and URL {1}",
                &[&name, &from.url]
            ),
            e
        ));
    }
    let local = format!("{name}/{}", from.branch);
    let mut done = fetch_branch(git, name, &from.branch, &local, context, emit);
    if done.success && from.check_out {
        let target = CheckoutTarget::Local(local);
        if let Err(e) = checkout(git, &target, LocalChanges::Keep, false) {
            done.success = false;
            done.error = Some(trf("Could not check out the branch: {0}", &[&e]));
        }
    }
    done
}

impl PullRequests {
    pub(super) fn new(ctx: &Context, repo: Repo, askpass: Option<PathBuf>) -> Self {
        Self {
            reading: Some(repo.read_remotes(ctx)),
            repo,
            jobs: Jobs::new(askpass),
            remotes: None,
            remote: 0,
            account: None,
            first_load: true,
            list: None,
            list_task: None,
            list_error: None,
            selected: 0,
            scroll: ListScroll::default(),
            discussion: None,
            discussion_task: None,
            discussion_error: None,
            scroll_to_end: false,
            files: None,
            diff_task: None,
            diff_error: None,
            tab: Tab::Diffs,
            comment: String::new(),
            posting: None,
            closing: None,
            error: None,
            done: false,
            checking_out: false,
        }
    }

    pub(super) fn root(&self) -> &Path {
        &self.repo.root
    }

    pub(super) fn is_busy(&self) -> bool {
        self.jobs.is_running()
    }

    pub(super) fn log(&self) -> Option<&str> {
        self.jobs.log()
    }

    fn slug(&self) -> Option<&Slug> {
        let remote = self.remotes.as_ref()?.hosted.get(self.remote)?;
        Some(&remote.slug)
    }

    fn pull_request(&self) -> Option<&PullRequest> {
        self.list.as_ref()?.items.get(self.selected)
    }

    /// Drop what is shown of the chosen pull request; answers still on the way are lost.
    fn reset_details(&mut self) {
        self.discussion = None;
        self.discussion_task = None;
        self.discussion_error = None;
        self.files = None;
        self.diff_task = None;
        self.diff_error = None;
    }

    fn reset_list(&mut self) {
        self.reset_details();
        self.list = None;
        self.list_task = None;
        self.list_error = None;
        self.selected = 0;
        self.scroll = ListScroll::default();
    }

    fn choose_remote(&mut self, at: usize) {
        let Some(remotes) = &self.remotes else { return };
        let Some(chosen) = remotes.hosted.get(at) else {
            return;
        };
        let host = chosen.slug.host.clone();
        self.remote = at;
        self.error = None;
        if self.account.as_ref().is_none_or(|a| a.host != host) {
            self.account = Some(Account::new(&host));
        }
        self.reset_list();
    }

    fn take_remotes(&mut self) {
        let Some(read) = finished(&mut self.reading) else {
            return;
        };
        match read {
            Err(failure) => self.list_error = Some(failure.text),
            Ok(remotes) => {
                let preferred = remotes.preferred().map(|r| r.name.clone());
                let at = remotes
                    .hosted
                    .iter()
                    .position(|r| Some(&r.name) == preferred.as_ref());
                if remotes.hosted.is_empty() {
                    self.list_error = Some(tr(NO_REMOTE).to_owned());
                }
                self.remotes = Some(remotes);
                self.choose_remote(at.unwrap_or(0));
            }
        }
    }

    /// What to say of a failed request; a refused token asks for another one instead.
    fn failed(&mut self, ctx: &Context, env: &mut Env<'_>, failure: Failure) -> Option<String> {
        if failure.kind != Kind::Unauthorized {
            return Some(failure.text);
        }
        if let Some(account) = &mut self.account {
            account.refused(ctx, env, failure.text);
        }
        self.reset_list();
        None
    }

    fn take_answers(&mut self, ctx: &Context, env: &mut Env<'_>) {
        match finished(&mut self.list_task) {
            None => {}
            Some(Ok(list)) => {
                let more = self.remotes.as_ref().map_or(0, |r| r.hosted.len());
                if self.first_load && list.items.is_empty() && self.remote + 1 < more {
                    // As GE: on to the next remote that may have one.
                    self.choose_remote(self.remote + 1);
                } else {
                    self.first_load = false;
                    self.list = Some(list);
                }
            }
            Some(Err(failure)) => {
                if let Some(why) = self.failed(ctx, env, failure) {
                    self.list_error =
                        Some(format!("{}\n{}", tr("Failed to fetch pull data!"), why));
                }
            }
        }
        match finished(&mut self.discussion_task) {
            None => {}
            Some(Ok(discussion)) => {
                self.discussion = Some(discussion);
                self.scroll_to_end = true;
            }
            Some(Err(failure)) => {
                if let Some(why) = self.failed(ctx, env, failure) {
                    self.discussion_error =
                        Some(format!("{}\n{}", tr("Could not load discussion!"), why));
                }
            }
        }
        match finished(&mut self.diff_task) {
            None => {}
            Some(Ok(files)) => self.files = Some(files),
            Some(Err(failure)) => {
                if let Some(why) = self.failed(ctx, env, failure) {
                    self.diff_error = Some(format!("{}\n{}", tr("Failed to load diff data!"), why));
                }
            }
        }
        self.take_changes(ctx, env);
    }

    fn take_changes(&mut self, ctx: &Context, env: &mut Env<'_>) {
        for posted in [true, false] {
            let slot = if posted {
                &mut self.posting
            } else {
                &mut self.closing
            };
            let Some(answer) = slot.as_mut().and_then(|c| finished(&mut c.task)) else {
                continue;
            };
            let Some(change) = slot.take() else { continue };
            let shown = self.slug().is_some_and(|s| s.is(&change.slug));
            match answer {
                Ok(()) if posted => {
                    if self.comment == change.text {
                        self.comment.clear();
                    }
                    if shown
                        && self
                            .pull_request()
                            .is_some_and(|p| p.number == change.number)
                    {
                        self.discussion = None;
                        self.discussion_task = None;
                        self.discussion_error = None;
                    }
                }
                Ok(()) => {
                    if shown {
                        self.first_load = false;
                        self.reset_list();
                    }
                }
                Err(failure) => {
                    let what = if posted {
                        tr("Failed to post discussion item!")
                    } else {
                        tr("Failed to close pull request!")
                    };
                    if let Some(why) = self.failed(ctx, env, failure) {
                        let of = change.slug.full_name();
                        let number = change.number;
                        self.error = Some(format!("{what} ({of} #{number})\n{why}"));
                    }
                }
            }
        }
    }

    /// Ask for what is shown and not there yet.
    fn load(&mut self, ctx: &Context) {
        let Some(slug) = self.slug().cloned() else {
            return;
        };
        let Some(api) = self.account.as_ref().and_then(Account::api) else {
            return;
        };
        if self.list.is_none() && self.list_task.is_none() && self.list_error.is_none() {
            let of = slug.clone();
            self.list_task = Some(Task::spawn(ctx, api, move |api| api.pull_requests(&of)));
        }
        let Some(pull_request) = self.list.as_ref().and_then(|l| l.items.get(self.selected)) else {
            return;
        };
        if self.discussion.is_none()
            && self.discussion_task.is_none()
            && self.discussion_error.is_none()
        {
            let (of, pull_request) = (slug.clone(), pull_request.clone());
            self.discussion_task = Some(Task::spawn(ctx, api, move |api| {
                api.discussion(&of, &pull_request)
            }));
        }
        if self.files.is_none() && self.diff_task.is_none() && self.diff_error.is_none() {
            let number = pull_request.number;
            self.diff_task = Some(Task::spawn(ctx, api, move |api| {
                let diff = api.pull_request_diff(&slug, number)?;
                let document = parse_patch_document(&diff);
                if document.files.is_empty() && !diff.trim_ascii().is_empty() {
                    return Err(Failure::other(tr("Error: Unable to understand patch")));
                }
                Ok(PatchFiles::new(document))
            }));
        }
    }

    /// The address and branch of where the pull request comes from, or why they cannot be had.
    fn source(&self) -> Result<(String, Slug, String), &'static str> {
        let pull_request = self
            .pull_request()
            .ok_or(tr("No pull request is selected."))?;
        let repository = pull_request.head.repository.as_ref().ok_or(tr(
            "The repository the pull request comes from was deleted.",
        ))?;
        let branch = pull_request
            .head
            .branch
            .clone()
            .ok_or(tr("The name of the pull request's branch cannot be used."))?;
        // As GE: with the protocol of the remote of the current branch.
        let https = self
            .remotes
            .as_ref()
            .and_then(|r| r.preferred())
            .is_some_and(|r| r.https);
        let url = repository.url(!https).ok_or(tr(
            "GitHub sent no address of the repository that can be used.",
        ))?;
        Ok((url, repository.slug.clone(), branch))
    }

    /// The remote "Add remote and fetch" uses: the author's name.
    fn author(&self) -> Result<String, String> {
        let author = self.pull_request().map_or("", |p| p.author.as_str());
        remotes::valid_owner(author)
            .then(|| author.to_owned())
            .ok_or_else(|| trf("\"{0}\" cannot be the name of a remote.", &[&author]))
    }

    fn run_git(&mut self, ctx: &Context, what: &Git) {
        self.error = None;
        let Ok((url, slug, branch)) = self.source() else {
            return;
        };
        let git = self.repo.git.clone();
        let started = match what {
            Git::Fetch => {
                let Some(local) = self.pull_request().and_then(PullRequest::fetch_branch) else {
                    return;
                };
                let command =
                    format!("git fetch --no-tags {url} refs/heads/{branch}:refs/heads/{local}");
                self.checking_out = false;
                self.jobs
                    .start(ctx, tr("Fetch"), &command, move |context, emit| {
                        fetch_branch(&git, &url, &branch, &local, &context, emit)
                    })
            }
            Git::AddRemote => {
                let Ok(remote) = self.author() else { return };
                let check_out = !self.remotes.as_ref().is_some_and(|r| r.bare);
                let command = format!(
                    "git fetch --no-tags {remote} refs/heads/{branch}:refs/heads/{remote}/{branch}"
                );
                let from = FromAuthor {
                    remote,
                    url,
                    slug,
                    branch,
                    hosts: self.repo.hosts.clone(),
                    check_out,
                };
                self.checking_out = check_out;
                self.jobs
                    .start(ctx, tr("Fetch"), &command, move |context, emit| {
                        add_and_fetch(&git, &from, &context, emit)
                    })
            }
        };
        if let Err(e) = started {
            self.error = Some(e);
        }
    }

    fn chooser(&mut self, ui: &mut Ui) {
        let Some(remotes) = &self.remotes else {
            return;
        };
        let names: Vec<String> = remotes.hosted.iter().map(|r| r.slug.full_name()).collect();
        let mut chosen = self.remote;
        ui.horizontal(|ui| {
            let label = ui.label(tr("Choose repository:"));
            egui::ComboBox::from_id_salt("github_pr_remote")
                .width((ui.available_width() - 8.0).min(260.0))
                .truncate()
                .selected_text(names.get(chosen).map_or("", String::as_str))
                .show_ui(ui, |ui| {
                    for (at, name) in names.iter().enumerate() {
                        ui.selectable_value(&mut chosen, at, name);
                    }
                })
                .response
                .labelled_by(label.id);
        });
        if chosen != self.remote {
            self.first_load = false;
            self.choose_remote(chosen);
        }
    }

    fn list(&mut self, ui: &mut Ui, height: f32) {
        let Some(list) = &self.list else {
            ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
                ui.set_min_height(height);
                if self.list_task.is_some() || self.reading.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr("Loading..."));
                    });
                }
            });
            return;
        };
        let wide = ui.available_width() >= 540.0;
        let mut columns = vec![
            column("#", 40.0),
            column(tr("Heading"), 0.0),
            column(tr("By"), if wide { 80.0 } else { 70.0 }),
            column(tr("Created"), if wide { 122.0 } else { 74.0 }),
        ];
        if wide {
            columns.push(column(tr("Will be fetched to branch"), 150.0));
        }
        let items = &list.items;
        let selected = self.selected;
        let response = table::show(
            ui,
            "github_pull_requests",
            &columns,
            items.len(),
            height,
            Some(selected),
            &mut self.scroll,
            |at| {
                let pull_request = &items[at];
                let mut created = pull_request
                    .created
                    .map_or_else(String::new, fmt::full_date);
                if !wide {
                    created.truncate(10);
                }
                let mut cells = vec![
                    Cow::Owned(pull_request.number.to_string()),
                    Cow::Borrowed(pull_request.title.as_str()),
                    Cow::Borrowed(pull_request.author.as_str()),
                    Cow::Owned(created),
                ];
                if wide {
                    cells.push(Cow::Owned(pull_request.fetch_branch().unwrap_or_default()));
                }
                Row {
                    cells,
                    label: format!("#{} {}", pull_request.number, pull_request.title),
                    selected: at == selected,
                    icon: None,
                }
            },
            None,
        );
        if let Some(at) = response.clicked.map(|c| c.0).or(response.moved)
            && at != self.selected
        {
            self.selected = at;
            self.error = None;
            self.reset_details();
        }
    }

    fn buttons(&mut self, ui: &mut Ui, width: Option<f32>) {
        let free = !self.jobs.is_busy() && !self.done;
        let size = vec2(width.unwrap_or(0.0), metrics::DIALOG_BUTTON_HEIGHT);
        let source = self.source().map(|_| ());
        let author = source
            .map_err(str::to_owned)
            .and_then(|()| self.author().map(|_| ()));
        let ready = free && source.is_ok();
        let fetch = ui.add_enabled(
            ready,
            egui::Button::new(tr("Fetch to pr/ branch")).min_size(size),
        );
        if fetch.clicked() {
            self.run_git(ui.ctx(), &Git::Fetch);
        }
        if let Err(why) = source {
            fetch.on_disabled_hover_text(why);
        }
        let add = ui.add_enabled(
            free && author.is_ok(),
            egui::Button::new(tr("Add remote and fetch")).min_size(size),
        );
        if add.clicked() {
            self.run_git(ui.ctx(), &Git::AddRemote);
        }
        if let Err(why) = author {
            add.on_disabled_hover_text(why);
        }
        let open = self.pull_request().is_some() && self.closing.is_none();
        if ui
            .add_enabled(
                open,
                egui::Button::new(tr("Close pull request")).min_size(size),
            )
            .clicked()
            && let (Some(slug), Some(number), Some(api)) = (
                self.slug().cloned(),
                self.pull_request().map(|p| p.number),
                self.account.as_ref().and_then(Account::api),
            )
        {
            self.error = None;
            let of = slug.clone();
            self.closing = Some(Change {
                task: Some(Task::spawn(ui.ctx(), api, move |api| {
                    api.close_pull_request(&of, number)
                })),
                slug,
                number,
                text: String::new(),
            });
        }
    }

    fn upper(&mut self, ui: &mut Ui, list_height: f32) {
        self.chooser(ui);
        if let Some(why) = self.list_error.clone() {
            error_line(ui, &why);
            if self.remotes.as_ref().is_some_and(|r| !r.hosted.is_empty())
                && ui.button(tr("Try again")).clicked()
            {
                self.reset_list();
            }
        }
        let beside = ui.available_width() >= 640.0;
        if beside {
            ui.horizontal_top(|ui| {
                let width =
                    (ui.available_width() - BUTTONS_WIDTH - ui.spacing().item_spacing.x).max(0.0);
                ui.allocate_ui(vec2(width, list_height), |ui| {
                    ui.set_width(width);
                    self.list(ui, list_height);
                });
                ui.vertical(|ui| self.buttons(ui, Some(BUTTONS_WIDTH)));
            });
        } else {
            self.list(ui, list_height);
            ui.horizontal_wrapped(|ui| self.buttons(ui, None));
        }
        if let Some(list) = &self.list {
            if list.items.is_empty() {
                ui.label(tr("There are no open pull requests."));
            } else if list.more {
                ui.label(trf("Only the first {0} are listed.", &[&list.items.len()]));
            }
        }
        if self.closing.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("Closing the pull request..."));
            });
        }
        if let Some(why) = &self.error {
            error_line(ui, why);
        }
    }

    fn diffs(&mut self, ui: &mut Ui, height: f32) {
        if let Some(why) = self.diff_error.clone() {
            error_line(ui, &why);
            if ui.button(tr("Try again")).clicked() {
                self.diff_error = None;
            }
        }
        match &mut self.files {
            Some(files) if files.is_empty() => {
                ui.label(tr("The pull request changes no file."));
            }
            Some(files) => files.show(ui, "github_pr_files", (height * 0.3).clamp(60.0, 130.0)),
            None if self.diff_task.is_some() => note(ui, tr("Loading…")),
            None => {}
        }
    }

    fn comments(&mut self, ui: &mut Ui, height: f32) {
        const EDITOR: f32 = 54.0;
        if let Some(why) = self.discussion_error.clone() {
            error_line(ui, &why);
        }
        let shown = (height - EDITOR - metrics::DIALOG_BUTTON_HEIGHT - 40.0).max(60.0);
        let area = ScrollArea::vertical()
            .id_salt(("github_discussion", self.pull_request().map(|p| p.number)))
            .max_height(shown)
            .min_scrolled_height(shown)
            .auto_shrink([false, false]);
        Frame::NONE
            .fill(palette().panel_bg)
            .stroke(Stroke::new(1.0, palette().control_border))
            .inner_margin(Margin::same(4))
            .show(ui, |ui| {
                widgets::scroll_area(ui, area, |ui| match &self.discussion {
                    Some(discussion) => {
                        for entry in &discussion.entries {
                            discussion_entry(ui, entry);
                        }
                        if discussion.more {
                            ui.label(tr("There are more commits or comments on GitHub."));
                        }
                        if std::mem::take(&mut self.scroll_to_end) {
                            ui.scroll_to_cursor(Some(Align::BOTTOM));
                        }
                    }
                    None if self.discussion_task.is_some() => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(tr("Loading..."));
                        });
                    }
                    None => {}
                });
            });
        let label = ui.label(tr("Comment:"));
        widgets::scroll_area(
            ui,
            ScrollArea::vertical()
                .id_salt("github_comment")
                .max_height(EDITOR),
            |ui| {
                ui.add_enabled(
                    self.posting.is_none(),
                    egui::TextEdit::multiline(&mut self.comment)
                        .desired_rows(3)
                        .desired_width(f32::INFINITY),
                )
                .labelled_by(label.id);
            },
        );
        ui.horizontal(|ui| {
            let ready = !self.comment.trim().is_empty()
                && self.posting.is_none()
                && self.pull_request().is_some();
            if ui
                .add_enabled(ready, egui::Button::new(tr("Post comment")))
                .clicked()
                && let (Some(slug), Some(number), Some(api)) = (
                    self.slug().cloned(),
                    self.pull_request().map(|p| p.number),
                    self.account.as_ref().and_then(Account::api),
                )
            {
                self.error = None;
                let (of, text) = (slug.clone(), self.comment.clone());
                self.posting = Some(Change {
                    task: Some(Task::spawn(ui.ctx(), api, move |api| {
                        api.comment(&of, number, &text)
                    })),
                    slug,
                    number,
                    text: self.comment.clone(),
                });
            }
            let idle = self.discussion_task.is_none() && self.pull_request().is_some();
            if ui
                .add_enabled(idle, egui::Button::new(tr("Refresh")))
                .clicked()
            {
                self.discussion = None;
                self.discussion_error = None;
            }
            if self.posting.is_some() {
                ui.spinner();
                ui.label(tr("Posting..."));
            }
        });
    }

    fn body(&mut self, ui: &mut Ui, env: &mut Env<'_>, height: f32) {
        let top = ui.cursor().top();
        ui.set_min_height(height);
        let connected = match &mut self.account {
            Some(account) => account.show(ui, env),
            None => false,
        };
        if !connected {
            if let Some(why) = &self.list_error {
                error_line(ui, why);
            } else if self.account.is_none() {
                ui.spinner();
            }
            return;
        }
        self.upper(ui, (height * 0.22).clamp(56.0, 130.0));
        ui.add_space(4.0);
        dialogs::tab_bar(
            ui,
            &[
                (Some(Tab::Diffs), tr("Diffs"), ""),
                (Some(Tab::Comments), tr("Comments"), ""),
            ],
            &mut self.tab,
            false,
            true,
        );
        ui.add_space(4.0);
        let rest = (top + height - ui.cursor().top()).max(160.0);
        ui.allocate_ui(vec2(ui.available_width(), rest), |ui| {
            ui.set_min_height(rest);
            ui.set_max_height(rest);
            match self.tab {
                Tab::Diffs => self.diffs(ui, rest),
                Tab::Comments => self.comments(ui, rest),
            }
        });
    }

    /// Take over what came in and draw the window.
    pub(super) fn show(&mut self, ctx: &Context, env: &mut Env<'_>, keep_open: bool) -> Outcome {
        let mut out = Outcome::default();
        self.take_remotes();
        if let Some(account) = &mut self.account {
            account.poll(ctx, env);
        }
        self.take_answers(ctx, env);
        if let Some(job) = self.jobs.poll(keep_open) {
            // A remote may have been added even if the rest did not work.
            out.reload = true;
            if job.success {
                self.done = true;
                out.checked_out = self.checking_out;
            }
        }
        self.load(ctx);
        let busy = self.jobs.is_busy();
        let screen = ctx.content_rect();
        let width = WIDTH.min(screen.width() - 16.0);
        let height = (screen.height() - 96.0).clamp(300.0, 540.0);
        let (_, close) = dialogs::dialog(ctx, "github_pull_requests", tr(TITLE), width, |ui| {
            super::scrolling(ui, |ui| self.body(ui, env, height));
        });
        out.keep_dialog_open = self.jobs.show(ctx, keep_open);
        out.close = (close && !busy) || (self.done && !self.jobs.is_busy());
        out
    }
}

fn discussion_entry(ui: &mut Ui, entry: &Entry) {
    let p = palette();
    Frame::NONE
        .fill(p.control_bg)
        .inner_margin(Margin::symmetric(4, 2))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                // As GE: a commit's author is set apart in red.
                let color = if entry.sha.is_some() {
                    p.error_fg
                } else {
                    p.link
                };
                let author = if entry.author.is_empty() {
                    "[UNKNOWN]"
                } else {
                    &entry.author
                };
                ui.label(RichText::new(author).color(color));
                if let Some(created) = entry.created {
                    ui.label(fmt::full_date(created));
                }
            });
            if let Some(sha) = &entry.sha {
                ui.label(RichText::new(trf("Commit:  {0}", &[&sha])).color(p.text_muted));
            }
        });
    if !entry.body.is_empty() {
        ui.add(egui::Label::new(entry.body.as_str()).wrap());
    }
    ui.add_space(10.0);
}
