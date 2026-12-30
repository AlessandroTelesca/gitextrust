//! "Add upstream remote" (GE's `AddUpstreamRemoteAsync`): the repository the own fork was made
//! from becomes the remote `upstream`, which is then fetched.

use gitext_i18n::{tr, trf};
use std::path::{Path, PathBuf};

use egui::{Context, vec2};
use gitext_git::{FetchOptions, FetchRemote, add_remote, fetch, redact_passwords};
use gitext_ui::theme::metrics;

use super::api::{Api, Failure, Kind};
use super::git_job::{Done, Jobs};
use super::hosted::{HostedRemote, Remotes, UPSTREAM};
use super::session::{Account, Env, Task, finished};
use super::{NO_REMOTE, Outcome, Repo};
use crate::dialogs;

const WIDTH: f32 = 460.0;
const TITLE: &str = "Add upstream remote";

/// What GitHub said about the parent.
enum Found {
    /// The address of the parent to add.
    Parent(String),
    /// Nothing to add, and why.
    Nothing(String),
}

pub(super) struct Upstream {
    repo: Repo,
    jobs: Jobs,
    reading: Option<Task<Remotes>>,
    remotes: Option<Remotes>,
    account: Option<Account>,
    asking: Option<Task<Found>>,
    /// The remote was added: the window goes with the process window.
    adding: bool,
}

/// The own fork among the remotes of `host`: `origin` if it is one, else the first.
fn own_remote<'a>(remotes: &'a Remotes, host: &str, login: &str) -> Option<&'a HostedRemote> {
    let mine = |r: &&HostedRemote| r.slug.host == host && r.slug.owner.eq_ignore_ascii_case(login);
    let origin = remotes.hosted_by_name("origin").filter(mine);
    origin.or_else(|| remotes.hosted.iter().find(mine))
}

fn find_parent(api: &Api, login: &str, remotes: &Remotes) -> Result<Found, Failure> {
    let Some(mine) = own_remote(remotes, &api.host, login) else {
        return Ok(Found::Nothing(trf(
            "No GitHub remote of this repository belongs to {0}, so there is no fork of \
             yours whose parent could be added.",
            &[&login],
        )));
    };
    let repository = api.repository(&mine.slug)?;
    let name = mine.slug.full_name();
    let Some(parent) = repository.parent.filter(|_| repository.fork) else {
        return Ok(Found::Nothing(trf(
            "{0} is not a fork: there is no parent repository to add.",
            &[&name],
        )));
    };
    let there = remotes
        .hosted
        .iter()
        .find(|r| r.slug.is(&parent.slug))
        .map(|r| r.name.clone());
    if let Some(remote) = there {
        return Ok(Found::Nothing(trf(
            "The remote \"{0}\" already points at {1}, the repository {2} was forked from.",
            &[&remote, &parent.slug.full_name(), &name],
        )));
    }
    Ok(match parent.url(!mine.https) {
        Some(url) => Found::Parent(url),
        None => {
            Found::Nothing(tr("GitHub sent no address of the parent that can be used.").to_owned())
        }
    })
}

impl Upstream {
    pub(super) fn new(ctx: &Context, repo: Repo, askpass: Option<PathBuf>) -> Self {
        Self {
            reading: Some(repo.read_remotes(ctx)),
            repo,
            jobs: Jobs::new(askpass),
            remotes: None,
            account: None,
            asking: None,
            adding: false,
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

    /// Say `text` and close.
    fn say(out: &mut Outcome, text: String) {
        out.message = Some((tr(TITLE), text));
        out.close = true;
    }

    fn take_remotes(&mut self, out: &mut Outcome) {
        let Some(read) = finished(&mut self.reading) else {
            return;
        };
        match read {
            Err(failure) => Self::say(out, failure.text),
            Ok(remotes) => {
                if let Some(there) = remotes.all.iter().find(|r| r.name == UPSTREAM) {
                    let url = redact_passwords(&there.fetch_url);
                    let text = trf(
                        "A remote named \"{0}\" already exists: {1}",
                        &[&UPSTREAM, &url],
                    );
                    Self::say(out, text);
                } else if let Some(preferred) = remotes.preferred() {
                    self.account = Some(Account::new(&preferred.slug.host));
                    self.remotes = Some(remotes);
                } else {
                    Self::say(out, tr(NO_REMOTE).to_owned());
                }
            }
        }
    }

    fn add(&mut self, ctx: &Context, url: String, out: &mut Outcome) {
        let git = self.repo.git.clone();
        let command = format!("git remote add {UPSTREAM} {url}");
        let started = self
            .jobs
            .start(ctx, tr(TITLE), &command, move |context, emit| {
                if let Err(e) = add_remote(&git, UPSTREAM, &url, None) {
                    return Done::failed(format!("{}: {}", tr("Could not add remote"), e));
                }
                let options = FetchOptions {
                    remote: FetchRemote::Named(UPSTREAM.to_owned()),
                    ..FetchOptions::default()
                };
                Done::of(fetch(&git, &options, &context, emit))
            });
        match started {
            Ok(()) => self.adding = true,
            Err(e) => Self::say(out, e),
        }
    }

    pub(super) fn show(&mut self, ctx: &Context, env: &mut Env<'_>, keep_open: bool) -> Outcome {
        let mut out = Outcome::default();
        self.take_remotes(&mut out);
        if let Some(account) = &mut self.account {
            account.poll(ctx, env);
        }
        match finished(&mut self.asking) {
            None => {}
            Some(Ok(Found::Parent(url))) => self.add(ctx, url, &mut out),
            Some(Ok(Found::Nothing(why))) => Self::say(&mut out, why),
            Some(Err(failure)) if failure.kind == Kind::Unauthorized => {
                if let Some(account) = &mut self.account {
                    account.refused(ctx, env, failure.text);
                }
            }
            Some(Err(failure)) => Self::say(&mut out, failure.text),
        }
        // Ask once the account is there.
        if !out.close
            && !self.adding
            && self.asking.is_none()
            && let (Some(account), Some(remotes)) = (&self.account, &self.remotes)
            && let (Some(api), Some(login)) = (account.api(), account.login())
        {
            let (login, remotes) = (login.to_owned(), remotes.clone());
            self.asking = Some(Task::spawn(ctx, api, move |api| {
                find_parent(api, &login, &remotes)
            }));
        }
        // The remote may be there even if the fetch did not work.
        out.reload |= self.jobs.poll(keep_open).is_some();
        if !self.adding && !out.close {
            let (leave, close) = dialogs::dialog(ctx, "github_upstream", tr(TITLE), WIDTH, |ui| {
                if let Some(account) = &mut self.account {
                    account.show(ui, env);
                }
                if self.reading.is_some() || self.asking.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr("Looking for the parent repository..."));
                    });
                }
                ui.add_space(8.0);
                let size = vec2(
                    metrics::DIALOG_BUTTON_MIN_WIDTH,
                    metrics::DIALOG_BUTTON_HEIGHT,
                );
                ui.add(egui::Button::new(tr("Cancel")).min_size(size))
                    .clicked()
            });
            out.close = leave || close;
        }
        out.keep_dialog_open = self.jobs.show(ctx, keep_open);
        if self.adding && !self.jobs.is_busy() {
            out.close = true;
        }
        out
    }
}
