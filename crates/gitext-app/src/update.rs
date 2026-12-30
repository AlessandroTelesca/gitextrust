//! "Check for updates": GitHub is asked for the latest release, only when the user asks for it.
//! The release page is offered; nothing is downloaded or replaced.

use gitext_i18n::{tr, trf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use egui::{Align, Context, Layout, Ui, ViewportId, vec2};
use gitext_ui::theme::metrics;

use crate::desktop::open_url;
use crate::http::{Cancel, Client, Error, Response};
use crate::{GitExtApp, dialogs, fmt};

/// Where GitHub's API is.
const API_URL: &str = "https://api.github.com";
const LATEST: &str = "/repos/AlessandroTelesca/gitextrust/releases/latest";
/// The releases of this program.
pub(crate) const RELEASES_PAGE: &str = "https://github.com/AlessandroTelesca/gitextrust/releases";
/// What a release page to be opened has to start with.
const OWN_PAGES: &str = "https://github.com/AlessandroTelesca/gitextrust/";

/// What the check found.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Outcome {
    Newer { latest: String, page: String },
    UpToDate { latest: String },
    NoRelease,
    Failed(String),
}

enum State {
    Checking {
        answer: Receiver<Outcome>,
        cancel: Cancel,
    },
    Done(Outcome),
}

/// The "Check for update" window, while it is open.
#[derive(Default)]
pub(crate) struct UpdateCheck {
    /// Where to ask instead of GitHub: the headless tests' own server.
    api: Option<String>,
    state: Option<State>,
}

impl UpdateCheck {
    pub(crate) fn is_active(&self) -> bool {
        self.state.is_some()
    }
}

/// The numbers of a version such as `v1.2.3` or `0.2.0-rc1`.
fn numbers(version: &str) -> Option<Vec<u64>> {
    let version = version.trim();
    let version = version.strip_prefix(['v', 'V']).unwrap_or(version);
    let release = version.split(['-', '+']).next()?;
    release.split('.').map(|part| part.parse().ok()).collect()
}

/// Whether `latest` comes after `current`; `None` if one of them is not a version.
fn is_newer(latest: &str, current: &str) -> Option<bool> {
    let (mut latest, mut current) = (numbers(latest)?, numbers(current)?);
    let length = latest.len().max(current.len());
    latest.resize(length, 0);
    current.resize(length, 0);
    Some(latest > current)
}

/// When GitHub takes anonymous requests again, if this answer says it does not now.
fn rate_limit(answer: &Response, now: i64) -> Option<String> {
    let used_up = answer.header("x-ratelimit-remaining") == Some("0");
    let after = answer.header("retry-after");
    if !(answer.status == 429 || answer.status == 403 && (used_up || after.is_some())) {
        return None;
    }
    let number = |text: Option<&str>| text?.trim().parse::<i64>().ok();
    let seconds = number(after)
        .or_else(|| number(answer.header("x-ratelimit-reset")).map(|reset| reset - now));
    let when = match seconds {
        Some(seconds) if seconds > 0 => match (seconds + 59) / 60 {
            1 => tr("in a minute").to_owned(),
            minutes => trf("in {0} minutes", &[&minutes]),
        },
        _ => tr("later").to_owned(),
    };
    Some(trf(
        "GitHub takes no more anonymous requests from this address for now. Try again {0}.",
        &[&when],
    ))
}

/// What GitHub's answer about the latest release means for the version `current`.
fn read(answer: &Response, current: &str, now: i64) -> Outcome {
    if let Some(limited) = rate_limit(answer, now) {
        return Outcome::Failed(limited);
    }
    match answer.status {
        200 => {}
        // What GitHub says while there is no release.
        404 => return Outcome::NoRelease,
        status => return Outcome::Failed(trf("GitHub answered with status {0}.", &[&status])),
    }
    let unreadable = || Outcome::Failed(tr("GitHub's answer could not be read.").to_owned());
    let Ok(json) = answer.json() else {
        return unreadable();
    };
    let Some(tag) = json["tag_name"].as_str() else {
        return unreadable();
    };
    let latest: String = tag.chars().filter(|c| !c.is_control()).take(64).collect();
    match is_newer(&latest, current) {
        Some(true) => {
            let page = json["html_url"].as_str();
            let page = page.filter(|p| p.starts_with(OWN_PAGES));
            Outcome::Newer {
                page: page.unwrap_or(RELEASES_PAGE).to_owned(),
                latest,
            }
        }
        Some(false) => Outcome::UpToDate { latest },
        None => Outcome::Failed(trf(
            "The latest release is called \"{0}\", which cannot be compared with \
             version {1}.",
            &[&latest, &current],
        )),
    }
}

fn check(api: &str, cancel: Cancel) -> Outcome {
    let answer = Client::new(api).and_then(|client| {
        client
            .with_cancel(cancel)
            .with_header("accept", "application/vnd.github+json")?
            .get(LATEST)
    });
    match answer {
        Ok(answer) => read(&answer, env!("CARGO_PKG_VERSION"), fmt::now_unix()),
        Err(Error::Timeout) => Outcome::Failed(tr("GitHub did not answer in time.").to_owned()),
        Err(e) => Outcome::Failed(trf("Could not ask GitHub: {0}", &[&e])),
    }
}

impl GitExtApp {
    /// Ask this server instead of GitHub. For the headless tests.
    #[doc(hidden)]
    pub fn set_update_api(&mut self, url: &str) {
        self.update.api = Some(url.to_owned());
    }

    pub(crate) fn check_for_updates(&mut self, ctx: &Context) {
        if self.update.is_active() {
            return;
        }
        let api = self.update.api.clone();
        let api = api.unwrap_or_else(|| API_URL.to_owned());
        let cancel = Cancel::default();
        let theirs = cancel.clone();
        let (tx, answer) = mpsc::channel();
        let wake = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("update-check".into())
            .spawn(move || {
                let _ = tx.send(check(&api, theirs));
                wake.request_repaint_of(ViewportId::ROOT);
            });
        self.update.state = Some(match spawned {
            Ok(_) => State::Checking { answer, cancel },
            Err(e) => State::Done(Outcome::Failed(trf("Could not ask GitHub: {0}", &[&e]))),
        });
        ctx.request_repaint();
    }

    /// Draw "Check for update" while it is open.
    pub(crate) fn show_update(&mut self, ctx: &Context) {
        let Some(mut state) = self.update.state.take() else {
            return;
        };
        if let State::Checking { answer, .. } = &state {
            match answer.try_recv() {
                Ok(outcome) => state = State::Done(outcome),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    let failed = tr("The check ended without an answer.").to_owned();
                    state = State::Done(Outcome::Failed(failed));
                }
            }
        }
        let title = tr("Check for update");
        let (leave, close) =
            dialogs::dialog(ctx, "update_dialog", title, 420.0, |ui| body(ui, &state));
        if leave || close {
            if let State::Checking { cancel, .. } = state {
                cancel.cancel();
            }
            ctx.request_repaint();
        } else {
            self.update.state = Some(state);
        }
    }
}

/// The content of the window; `true` to close it.
fn body(ui: &mut Ui, state: &State) -> bool {
    let text = match state {
        State::Checking { .. } => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("Searching for updates"));
            });
            None
        }
        State::Done(outcome) => Some(match outcome {
            Outcome::Newer { latest, .. } => trf(
                "There is a new version {0} of GitExtRust (you have {1}). This program \
                 does not download or install it: get it from the release page.",
                &[&latest, &env!("CARGO_PKG_VERSION")],
            ),
            Outcome::UpToDate { latest } => trf(
                "No updates found. You have version {0}; the latest release is {1}.",
                &[&env!("CARGO_PKG_VERSION"), &latest],
            ),
            Outcome::NoRelease => tr("No release has been published yet.").to_owned(),
            Outcome::Failed(why) => why.clone(),
        }),
    };
    if let Some(text) = text {
        ui.add(egui::Label::new(text).wrap());
    }
    ui.add_space(10.0);
    let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT);
    let layout = Layout::right_to_left(Align::Center);
    ui.allocate_ui_with_layout(row, layout, |ui| {
        let size = vec2(
            metrics::DIALOG_BUTTON_MIN_WIDTH,
            metrics::DIALOG_BUTTON_HEIGHT,
        );
        let name = match state {
            State::Checking { .. } => tr("Cancel"),
            // The title bar has the "Close".
            State::Done(_) => tr("OK"),
        };
        let button = ui.add(egui::Button::new(name).min_size(size));
        dialogs::default_focus(ui, &button, "update_dialog");
        let mut leave = button.clicked();
        if let State::Done(Outcome::Newer { page, .. }) = state
            && ui
                .add(egui::Button::new(tr("Open release page")).min_size(size))
                .clicked()
        {
            open_url(ui.ctx(), page);
            leave = true;
        }
        leave
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_their_numbers() {
        assert_eq!(is_newer("v0.2.0", "0.1.0"), Some(true));
        assert_eq!(is_newer("0.10.0", "0.9.1"), Some(true));
        assert_eq!(is_newer("v1", "0.9.9"), Some(true));
        assert_eq!(is_newer("v0.1.0", "0.1.0"), Some(false));
        assert_eq!(is_newer("0.1", "0.1.0"), Some(false));
        assert_eq!(is_newer("0.1.0-rc1", "0.1.0"), Some(false));
        assert_eq!(is_newer("0.0.9", "0.1.0"), Some(false));
        assert_eq!(is_newer("nightly", "0.1.0"), None);
        assert_eq!(is_newer("", "0.1.0"), None);
    }

    #[test]
    fn answers_are_read_in_plain_words() {
        let answer = |status: u16, headers: &[(&str, &str)], body: &str| {
            let mut map = ureq::http::HeaderMap::new();
            for (name, value) in headers {
                map.insert(
                    ureq::http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                    value.parse().unwrap(),
                );
            }
            Response {
                status,
                headers: map,
                body: body.as_bytes().to_vec(),
            }
        };
        let of = |a: Response| read(&a, "0.1.0", 1000);
        assert_eq!(of(answer(404, &[], "{}")), Outcome::NoRelease);
        let limited = answer(
            403,
            &[
                ("x-ratelimit-remaining", "0"),
                ("x-ratelimit-reset", "1600"),
            ],
            "",
        );
        let Outcome::Failed(why) = of(limited) else {
            panic!("not refused");
        };
        assert!(why.ends_with("in 10 minutes."), "{why}");
        for odd in [
            answer(200, &[], "<html>"),
            answer(200, &[], "{}"),
            answer(403, &[], ""),
            answer(500, &[], ""),
        ] {
            assert!(matches!(of(odd), Outcome::Failed(_)));
        }
        // Only a page of this program is opened.
        let elsewhere = r#"{"tag_name":"v9","html_url":"https://example.com/x"}"#;
        assert_eq!(
            of(answer(200, &[], elsewhere)),
            Outcome::Newer {
                latest: "v9".to_owned(),
                page: RELEASES_PAGE.to_owned()
            }
        );
    }
}
