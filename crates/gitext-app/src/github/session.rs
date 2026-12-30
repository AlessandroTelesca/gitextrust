//! The account the windows work as, and the requests made with it.
//!
//! The token comes from git's credential helpers (`git credential fill`), or is typed in. A typed
//! one is stored only by handing it to those helpers, or else kept in memory until the program
//! ends. A token that works is reported to them (`approve`), one that is refused too (`reject`).

use gitext_i18n::{tr, trf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use egui::{Context, Id, Ui, ViewportId, vec2};
use gitext_git::{
    CancelToken, Credential, GitRunner, credential_approve, credential_fill,
    credential_helper_configured, credential_reject,
};
use gitext_ui::theme::metrics;
use gitext_ui::widgets;

use super::api::{Api, Failure, Kind, Token};
use super::settings::{self, TOKEN_PAGES, token_page};
use crate::branch_dialogs::{error_line, labeled};
use crate::desktop::open_url;
use crate::http::Cancel;

/// What the accounts need of the application.
pub(super) struct Env<'a> {
    /// Another server to ask (the headless tests).
    pub(super) api: Option<&'a str>,
    /// git, for the credential helpers.
    pub(super) git: GitRunner,
    /// Tokens kept for this run, by host.
    pub(super) tokens: &'a mut Vec<(String, Token)>,
}

impl Env<'_> {
    fn token(&self, host: &str) -> Option<Token> {
        let found = self.tokens.iter().find(|(h, _)| h == host);
        found.map(|(_, t)| t.clone())
    }

    fn forget(&mut self, host: &str) {
        self.tokens.retain(|(h, _)| h != host);
    }

    fn keep(&mut self, host: &str, token: Token) {
        self.forget(host);
        self.tokens.push((host.to_owned(), token));
    }
}

/// A request on a thread of its own.
pub(super) struct Task<T> {
    answer: Receiver<Result<T, Failure>>,
    cancel: Cancel,
}

impl<T: Send + 'static> Task<T> {
    pub(super) fn spawn(
        ctx: &Context,
        api: &Api,
        work: impl FnOnce(&Api) -> Result<T, Failure> + Send + 'static,
    ) -> Self {
        let cancel = Cancel::default();
        let api = api.with_cancel(cancel.clone());
        Self::start(ctx, cancel, move || work(&api))
    }

    /// Work that asks no server: git, or a file.
    pub(super) fn local(
        ctx: &Context,
        work: impl FnOnce() -> Result<T, Failure> + Send + 'static,
    ) -> Self {
        Self::start(ctx, Cancel::default(), work)
    }

    fn start(
        ctx: &Context,
        cancel: Cancel,
        work: impl FnOnce() -> Result<T, Failure> + Send + 'static,
    ) -> Self {
        let (tx, answer) = mpsc::channel();
        let failed = tx.clone();
        let wake = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("github".into())
            .spawn(move || {
                let _ = tx.send(work());
                wake.request_repaint_of(ViewportId::ROOT);
            });
        if let Err(e) = spawned {
            let _ = failed.send(Err(Failure::other(trf(
                "Cannot start a thread: {0}",
                &[&e],
            ))));
        }
        Self { answer, cancel }
    }
}

impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// The answer of the task in `slot`, once, when it is there; the slot is then empty.
pub(super) fn finished<T>(slot: &mut Option<Task<T>>) -> Option<Result<T, Failure>> {
    let answer = match slot.as_ref()?.answer.try_recv() {
        Ok(answer) => answer,
        Err(TryRecvError::Empty) => return None,
        Err(TryRecvError::Disconnected) => {
            Err(Failure::other(tr("The request ended without an answer.")))
        }
    };
    *slot = None;
    Some(answer)
}

/// Where a token comes from.
enum Source {
    Helper,
    /// Typed earlier in this run.
    Session(Token),
    /// Typed just now; `keep`: hand it to the helpers.
    Typed(Token, bool),
}

/// What came of looking for a token.
enum Connected {
    Ready {
        api: Api,
        login: String,
        /// What the helpers gave, to reject it if it stops working.
        credential: Option<Credential>,
        /// To keep for this run.
        remember: Option<Token>,
        note: Option<String>,
    },
    /// A token has to be typed. `why` is empty if nothing was refused.
    Ask {
        why: String,
        helper: bool,
    },
    Failed(String),
}

fn connect(
    git: &GitRunner,
    host: &str,
    base: Option<&str>,
    source: Source,
    git_cancel: &CancelToken,
    cancel: Cancel,
) -> Connected {
    let helper = || credential_helper_configured(git, host).unwrap_or(false);
    let login = |token: Token| {
        let api = Api::new(host, base, token).with_cancel(cancel.clone());
        api.login().map(|login| (api, login))
    };
    let ask = |why: String| Connected::Ask {
        why,
        helper: helper(),
    };
    let ready = |(api, login), credential, remember, note| Connected::Ready {
        api,
        login,
        credential,
        remember,
        note,
    };
    let other = |failure: Failure| Connected::Failed(failure.text);
    match source {
        Source::Helper => {
            let credential = match credential_fill(git, host, git_cancel) {
                Ok(Some(credential)) => credential,
                Ok(None) => return ask(String::new()),
                Err(e) => return ask(format!("git credential fill failed: {e}")),
            };
            let Some(token) = credential.password().and_then(Token::new) else {
                return ask(tr("What the credential helper has is not a token.").to_owned());
            };
            match login(token) {
                Ok(connected) => {
                    // The helper has it already; a failure to store it again changes nothing.
                    let _ = credential_approve(git, &credential);
                    ready(connected, Some(credential), None, None)
                }
                Err(failure) if failure.kind == Kind::Unauthorized => {
                    let _ = credential_reject(git, &credential);
                    ask(failure.text)
                }
                Err(failure) => other(failure),
            }
        }
        Source::Session(token) => match login(token) {
            Ok(connected) => ready(connected, None, None, None),
            Err(failure) if failure.kind == Kind::Unauthorized => ask(failure.text),
            Err(failure) => other(failure),
        },
        Source::Typed(token, keep) => match login(token.clone()) {
            Ok((api, name)) => {
                let mut credential = None;
                let mut note = None;
                if keep {
                    let typed = Credential::new(host, &name, token.expose());
                    match typed.map(|c| credential_approve(git, &c).map(|()| c)) {
                        Some(Ok(stored)) => credential = Some(stored),
                        _ => {
                            note = Some(
                                tr("The credential helper did not take the token; it is kept until \
                                 the program ends.")
                                    .to_owned(),
                            );
                        }
                    }
                }
                ready((api, name), credential, Some(token), note)
            }
            Err(failure) if failure.kind == Kind::Unauthorized => ask(failure.text),
            Err(failure) => other(failure),
        },
    }
}

struct Form {
    why: String,
    /// A credential helper is configured.
    helper: bool,
    token: String,
    keep: bool,
}

enum State {
    Idle,
    Connecting {
        answer: Receiver<Connected>,
        git: CancelToken,
        http: Cancel,
    },
    Ask(Form),
    Ready {
        api: Api,
        login: String,
        credential: Option<Credential>,
        note: Option<String>,
    },
    Failed(String),
}

/// The account of one window on one server.
pub(super) struct Account {
    pub(super) host: String,
    state: State,
}

impl Drop for Account {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Account {
    pub(super) fn new(host: &str) -> Self {
        Self {
            host: host.to_owned(),
            state: State::Idle,
        }
    }

    fn cancel(&self) {
        if let State::Connecting { git, http, .. } = &self.state {
            git.cancel();
            http.cancel();
        }
    }

    pub(super) fn api(&self) -> Option<&Api> {
        match &self.state {
            State::Ready { api, .. } => Some(api),
            _ => None,
        }
    }

    /// The name of the account, once connected.
    pub(super) fn login(&self) -> Option<&str> {
        match &self.state {
            State::Ready { login, .. } => Some(login),
            _ => None,
        }
    }

    fn start(&mut self, ctx: &Context, env: &mut Env<'_>, source: Source) {
        self.cancel();
        let (tx, answer) = mpsc::channel();
        let git_cancel = CancelToken::new();
        let http = Cancel::default();
        let (git, host) = (env.git.clone(), self.host.clone());
        let base = env.api.map(str::to_owned);
        let (theirs, their_http) = (git_cancel.clone(), http.clone());
        let wake = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("github-account".into())
            .spawn(move || {
                let done = connect(&git, &host, base.as_deref(), source, &theirs, their_http);
                let _ = tx.send(done);
                wake.request_repaint_of(ViewportId::ROOT);
            });
        self.state = match spawned {
            Ok(_) => State::Connecting {
                answer,
                git: git_cancel,
                http,
            },
            Err(e) => State::Failed(trf("Cannot start a thread: {0}", &[&e])),
        };
        ctx.request_repaint();
    }

    /// Start to connect if nothing did yet, and take over what came of it.
    pub(super) fn poll(&mut self, ctx: &Context, env: &mut Env<'_>) {
        match &self.state {
            State::Idle => {
                let source = env
                    .token(&self.host)
                    .map_or(Source::Helper, Source::Session);
                self.start(ctx, env, source);
            }
            State::Connecting { answer, .. } => {
                let done = match answer.try_recv() {
                    Ok(done) => done,
                    Err(TryRecvError::Empty) => return,
                    Err(TryRecvError::Disconnected) => {
                        Connected::Failed(tr("Connecting ended without an answer.").to_owned())
                    }
                };
                self.state = match done {
                    Connected::Ready {
                        api,
                        login,
                        credential,
                        remember,
                        note,
                    } => {
                        if let Some(token) = remember {
                            env.keep(&self.host, token);
                        }
                        State::Ready {
                            api,
                            login,
                            credential,
                            note,
                        }
                    }
                    Connected::Ask { why, helper } => {
                        env.forget(&self.host);
                        State::Ask(Form {
                            why,
                            helper,
                            token: String::new(),
                            keep: helper,
                        })
                    }
                    Connected::Failed(why) => State::Failed(why),
                };
                ctx.request_repaint();
            }
            _ => {}
        }
    }

    /// A request was refused for its token: forget it and ask for another.
    pub(super) fn refused(&mut self, ctx: &Context, env: &mut Env<'_>, why: String) {
        let state = std::mem::replace(&mut self.state, State::Idle);
        if let State::Ready { credential, .. } = state {
            env.forget(&self.host);
            let git = env.git.clone();
            let _ = std::thread::Builder::new()
                .name("github-reject".into())
                .spawn(move || {
                    if let Some(credential) = credential {
                        let _ = credential_reject(&git, &credential);
                    }
                });
            let helper = credential_helper_configured(&env.git, &self.host).unwrap_or(false);
            self.state = State::Ask(Form {
                why,
                helper,
                token: String::new(),
                keep: helper,
            });
        }
        ctx.request_repaint();
    }

    /// Draw what there is to say while no account is connected, else who it is. Returns
    /// whether one is.
    pub(super) fn show(&mut self, ui: &mut Ui, env: &mut Env<'_>) -> bool {
        let host = self.host.clone();
        let mut next = None;
        match &mut self.state {
            State::Idle => {}
            State::Connecting { .. } => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(trf("Connecting to {0}...", &[&host]));
                });
            }
            State::Ready { login, note, .. } => {
                ui.label(trf("Signed in to {0} as {1}.", &[&host, &login]));
                if let Some(note) = note {
                    error_line(ui, note);
                }
                return true;
            }
            State::Failed(why) => {
                error_line(ui, why);
                if ui.button(tr("Try again")).clicked() {
                    next = Some(Source::Helper);
                }
            }
            State::Ask(form) => next = ask(ui, &host, form),
        }
        if let Some(source) = next {
            let ctx = ui.ctx().clone();
            self.start(&ctx, env, source);
        }
        false
    }
}

/// The form for a token; returns where to take it from once the user says so.
fn ask(ui: &mut Ui, host: &str, form: &mut Form) -> Option<Source> {
    let mut next = None;
    if !form.why.is_empty() {
        error_line(ui, &form.why);
    }
    ui.add(egui::Label::new(trf("There is no access token for {0} yet.", &[&host])).wrap());
    ui.add_space(4.0);
    if !form.helper {
        ui.add(
            egui::Label::new(tr(
                "No git credential helper is configured, so a token typed here is only kept \
                 until the program ends.",
            ))
            .wrap(),
        );
        settings::helper_help(ui);
    } else {
        ui.add(egui::Label::new(tr("git's credential helper has none that works.")).wrap());
    }
    ui.add_space(4.0);
    let mut enter = false;
    let id = Id::unique("github_token");
    labeled(ui, tr("Access token"), 100.0, |ui, label| {
        let size = vec2(ui.available_width(), metrics::TEXT_BOX_HEIGHT);
        let field = ui
            .add_sized(
                size,
                widgets::text_box(&mut form.token).password(true).id(id),
            )
            .labelled_by(label);
        enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    });
    if form.helper {
        ui.checkbox(
            &mut form.keep,
            tr("Keep the token with git's credential helper"),
        );
    }
    ui.add(egui::Label::new(tr(settings::SCOPES)).wrap());
    let token = Token::new(&form.token);
    ui.horizontal(|ui| {
        let connect = ui.add_enabled(token.is_some(), egui::Button::new(tr("Connect")));
        if (connect.clicked() || enter)
            && let Some(token) = token.clone()
        {
            next = Some(Source::Typed(token, form.keep && form.helper));
        }
        if ui.button(tr("Try again")).clicked() {
            next = Some(Source::Helper);
        }
    });
    ui.horizontal(|ui| {
        for (name, private) in TOKEN_PAGES {
            let name = tr(name);
            if ui.button(name).clicked() {
                open_url(ui.ctx(), &token_page(host, private));
            }
        }
    });
    if next.is_some() {
        // egui remembers what a text box held, for Ctrl+Z.
        form.token.clear();
        ui.ctx()
            .data_mut(|d| d.remove::<egui::text_edit::TextEditState>(id));
    }
    next
}
