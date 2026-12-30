//! The parts of GitHub's REST API that the windows use. Every call blocks.
//!
//! What GitHub sends is text of anybody: it is shown as text only, without control characters,
//! and names and addresses are checked before they are used for anything else.

mod pulls;

use serde_json::{Value, json};

pub(crate) use pulls::{Discussion, Entry, NewPullRequest, PullRequest};

use super::remotes::{self, GITHUB, Slug};
use crate::fmt;
use crate::http::{Cancel, Client, Error, Response};

/// Where github.com's API is, and the version of it that is asked for.
const API: &str = "https://api.github.com";
const VERSION: &str = "2026-03-10";
/// An Enterprise server may not know the newest one.
const ENTERPRISE_VERSION: &str = "2022-11-28";
const JSON: &str = "application/vnd.github+json";
/// Lists are read page by page, this many at most.
const PAGES: usize = 10;
const LINE: usize = 500;

/// An access token. `Debug` does not show it.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Token(String);

impl Token {
    /// `None` for what cannot be a token: nothing, or with blanks or control characters.
    pub(crate) fn new(text: &str) -> Option<Self> {
        let text = text.trim();
        (!text.is_empty() && text.bytes().all(|b| b.is_ascii_graphic()))
            .then(|| Self(text.to_owned()))
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(..)")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The token was refused.
    Unauthorized,
    Cancelled,
    Other,
}

/// Why there is no answer, in words for the user.
#[derive(Clone, Debug)]
pub(crate) struct Failure {
    pub(crate) kind: Kind,
    pub(crate) text: String,
}

impl Failure {
    pub(crate) fn other(text: impl Into<String>) -> Self {
        Self {
            kind: Kind::Other,
            text: text.into(),
        }
    }

    fn of_transport(error: Error) -> Self {
        let text = match error {
            Error::Cancelled => {
                return Self {
                    kind: Kind::Cancelled,
                    text: "Cancelled.".to_owned(),
                };
            }
            Error::Timeout => "GitHub did not answer in time.".to_owned(),
            Error::Network(why) => format!("Could not reach GitHub: {why}"),
            other => format!("GitHub could not be asked: {other}."),
        };
        Self::other(text)
    }
}

/// A repository as GitHub describes it.
#[derive(Clone, Debug)]
pub(crate) struct Repository {
    pub(crate) slug: Slug,
    pub(crate) fork: bool,
    pub(crate) private: bool,
    pub(crate) forks: u64,
    pub(crate) description: String,
    pub(crate) homepage: String,
    /// The branch a clone checks out; empty if the server did not say.
    pub(crate) default_branch: String,
    clone_url: String,
    ssh_url: String,
    /// The repository it was forked from.
    pub(crate) parent: Option<Box<Repository>>,
}

impl Repository {
    fn read(value: &Value, host: &str) -> Option<Self> {
        let owner = value["owner"]["login"].as_str()?;
        let name = value["name"].as_str()?;
        if !remotes::valid_owner(owner) || !remotes::valid_name(name) {
            return None;
        }
        Some(Self {
            slug: Slug {
                host: host.to_owned(),
                owner: owner.to_owned(),
                name: name.to_owned(),
            },
            fork: value["fork"].as_bool().unwrap_or_default(),
            private: value["private"].as_bool().unwrap_or_default(),
            forks: value["forks_count"].as_u64().unwrap_or_default(),
            description: line(&value["description"]),
            homepage: line(&value["homepage"]),
            default_branch: line(&value["default_branch"]),
            clone_url: line(&value["clone_url"]),
            ssh_url: line(&value["ssh_url"]),
            parent: Self::read(&value["parent"], host).map(Box::new),
        })
    }

    /// Its address for git with `ssh` or `https`; `None` if the server sent none that may be
    /// used.
    pub(crate) fn url(&self, ssh: bool) -> Option<String> {
        let url = if ssh { &self.ssh_url } else { &self.clone_url };
        remotes::clone_url(url, &self.slug)
    }
}

/// A list as far as it was read.
#[derive(Clone, Debug)]
pub(crate) struct Listed<T> {
    pub(crate) items: Vec<T>,
    /// There is more on the server.
    pub(crate) more: bool,
}

impl<T> Default for Listed<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            more: false,
        }
    }
}

/// GitHub, as one account.
pub(crate) struct Api {
    pub(crate) host: String,
    base: String,
    version: &'static str,
    token: Token,
    cancel: Cancel,
}

impl Api {
    /// The API of `host`; `base` asks another server instead (the headless tests').
    pub(crate) fn new(host: &str, base: Option<&str>, token: Token) -> Self {
        let github = host == GITHUB;
        let base = match base {
            Some(base) => base.to_owned(),
            None if github => API.to_owned(),
            None => format!("https://{host}/api/v3"),
        };
        Self {
            host: host.to_owned(),
            base,
            version: if github { VERSION } else { ENTERPRISE_VERSION },
            token,
            cancel: Cancel::default(),
        }
    }

    /// The same account, whose requests `cancel` stops.
    pub(crate) fn with_cancel(&self, cancel: Cancel) -> Self {
        Self {
            host: self.host.clone(),
            base: self.base.clone(),
            version: self.version,
            token: self.token.clone(),
            cancel,
        }
    }

    fn client(&self, accept: &str) -> Result<Client, Failure> {
        let bearer = format!("Bearer {}", self.token.expose());
        Client::new(&self.base)
            .and_then(|client| {
                client
                    .with_cancel(self.cancel.clone())
                    .with_header("accept", accept)?
                    .with_header("x-github-api-version", self.version)?
                    .with_header("authorization", &bearer)
            })
            .map_err(Failure::of_transport)
    }

    /// The answer, if it says yes.
    fn answer(&self, answer: Result<Response, Error>) -> Result<Response, Failure> {
        let answer = answer.map_err(Failure::of_transport)?;
        if (200..300).contains(&answer.status) {
            return Ok(answer);
        }
        let mut failure = refusal(&answer, fmt::now_unix());
        // No server has a reason to send it back.
        failure.text = failure.text.replace(self.token.expose(), "***");
        Err(failure)
    }

    fn get(&self, path: &str) -> Result<Value, Failure> {
        let answer = self.answer(self.client(JSON)?.get(path))?;
        json_of(&answer)
    }

    fn post(&self, path: &str, body: &Value) -> Result<Value, Failure> {
        let answer = self.answer(self.client(JSON)?.post(path, body))?;
        json_of(&answer)
    }

    fn patch(&self, path: &str, body: &Value) -> Result<Value, Failure> {
        let answer = self.answer(self.client(JSON)?.patch(path, body))?;
        json_of(&answer)
    }

    /// The items of every page of `path`, or of its member `member`.
    fn list(&self, path: &str, member: Option<&str>) -> Result<Listed<Value>, Failure> {
        let client = self.client(JSON)?;
        let mut items = Vec::new();
        let mut next = Some(path.to_owned());
        for _ in 0..PAGES {
            let Some(path) = next.take() else { break };
            let answer = self.answer(client.get(&path))?;
            let mut value = json_of(&answer)?;
            if let Some(member) = member {
                value = value[member].take();
            }
            let Value::Array(page) = value else {
                return Err(unreadable());
            };
            items.extend(page);
            next = next_page(answer.header("link"));
        }
        Ok(Listed {
            items,
            more: next.is_some(),
        })
    }

    fn repositories(
        &self,
        path: &str,
        member: Option<&str>,
    ) -> Result<Listed<Repository>, Failure> {
        let listed = self.list(path, member)?;
        let read = |v: &Value| Repository::read(v, &self.host);
        Ok(Listed {
            items: listed.items.iter().filter_map(read).collect(),
            more: listed.more,
        })
    }

    /// The name of the account the token is of.
    pub(crate) fn login(&self) -> Result<String, Failure> {
        let user = self.get("user")?;
        let login = user["login"].as_str().filter(|l| remotes::valid_owner(l));
        login.map(str::to_owned).ok_or_else(unreadable)
    }

    pub(crate) fn my_repositories(&self) -> Result<Listed<Repository>, Failure> {
        self.repositories("user/repos?per_page=100&sort=full_name", None)
    }

    /// The repositories of another account.
    pub(crate) fn user_repositories(&self, user: &str) -> Result<Listed<Repository>, Failure> {
        let not_found = || Failure::other("User not found!");
        if !remotes::valid_owner(user) {
            return Err(not_found());
        }
        self.repositories(
            &format!("users/{user}/repos?per_page=100&sort=full_name"),
            None,
        )
    }

    /// The first hundred repositories GitHub finds for `query`.
    pub(crate) fn search(&self, query: &str) -> Result<Listed<Repository>, Failure> {
        let path = format!("search/repositories?q={}&per_page=100", encode(query));
        let answer = self.answer(self.client(JSON)?.get(&path))?;
        let value = json_of(&answer)?;
        let Some(items) = value["items"].as_array() else {
            return Err(unreadable());
        };
        let read = |v: &Value| Repository::read(v, &self.host);
        Ok(Listed {
            items: items.iter().filter_map(read).collect(),
            more: next_page(answer.header("link")).is_some(),
        })
    }

    /// One repository, with the one it was forked from.
    pub(crate) fn repository(&self, slug: &Slug) -> Result<Repository, Failure> {
        let value = self.get(&format!("repos/{}", slug.full_name()))?;
        Repository::read(&value, &self.host).ok_or_else(unreadable)
    }

    /// Start a fork; GitHub copies the objects in its own time.
    pub(crate) fn fork(&self, slug: &Slug) -> Result<(), Failure> {
        let path = format!("repos/{}/forks", slug.full_name());
        self.post(&path, &json!({})).map(|_| ())
    }
}

fn unreadable() -> Failure {
    Failure::other("GitHub's answer could not be read.")
}

fn json_of(answer: &Response) -> Result<Value, Failure> {
    answer.json().map_err(|_| unreadable())
}

/// Characters that are not shown: controls, and the ones that reorder text.
fn hidden(c: char) -> bool {
    c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// A string of the server as one line.
pub(crate) fn line(value: &Value) -> String {
    let text = value.as_str().unwrap_or_default();
    let shown = text.chars().map(|c| if hidden(c) { ' ' } else { c });
    shown.take(LINE).collect::<String>().trim().to_owned()
}

/// Text for the query of an address.
fn encode(text: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            // Writing to a String cannot fail.
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// The address of the next page, from the `Link` header.
fn next_page(link: Option<&str>) -> Option<String> {
    link?.split(',').find_map(|part| {
        let (url, rest) = part.trim().split_once(';')?;
        let next = rest.split(';').any(|p| p.trim() == "rel=\"next\"");
        let url = url.trim().strip_prefix('<')?.strip_suffix('>')?;
        next.then(|| url.to_owned())
    })
}

/// What GitHub says it does not like about a request.
fn refusal(answer: &Response, now: i64) -> Failure {
    let body = answer.json().unwrap_or(Value::Null);
    let message = line(&body["message"]);
    let said = if message.is_empty() {
        String::new()
    } else {
        format!(" GitHub says: {message}")
    };
    let status = answer.status;
    let used_up = answer.header("x-ratelimit-remaining") == Some("0");
    let after = answer.header("retry-after");
    let secondary = message.to_ascii_lowercase().contains("rate limit");
    if status == 429 || status == 403 && (used_up || after.is_some() || secondary) {
        let number = |text: Option<&str>| text?.trim().parse::<i64>().ok();
        let reset = || number(answer.header("x-ratelimit-reset")).filter(|_| used_up);
        let seconds = number(after).or_else(|| reset().map(|reset| reset - now));
        let when = match seconds {
            Some(seconds) if seconds > 60 => format!("in {} minutes", (seconds + 59) / 60),
            _ => "in a minute".to_owned(),
        };
        return Failure::other(format!(
            "GitHub's rate limit is reached. Try again {when}.{said}"
        ));
    }
    let text = match status {
        401 => format!("GitHub refused the token: it is wrong, expired or revoked.{said}"),
        403 if answer.header("x-github-sso").is_some() => format!(
            "The organisation wants the token to be authorised for single sign-on (on \
             GitHub's token page, \"Configure SSO\").{said}"
        ),
        403 => format!("GitHub does not allow this; check the scopes of the token.{said}"),
        404 => format!("GitHub has nothing there, or the token may not see it.{said}"),
        406 => format!("GitHub does not send this, it may be too large.{said}"),
        422 => {
            let detail = |e: &Value| {
                let text = line(&e["message"]);
                match (text.is_empty(), e.as_str()) {
                    (false, _) => text,
                    (true, Some(_)) => line(e),
                    (true, None) => {
                        let (field, code) = (line(&e["field"]), line(&e["code"]));
                        format!("{field}: {code}")
                    }
                }
            };
            let details: Vec<String> = body["errors"]
                .as_array()
                .map(|all| all.iter().take(5).map(detail).collect())
                .unwrap_or_default();
            let details = details.join("; ");
            format!("GitHub did not accept this.{said} {details}")
        }
        status => format!("GitHub answered with status {status}.{said}"),
    };
    Failure {
        kind: if status == 401 {
            Kind::Unauthorized
        } else {
            Kind::Other
        },
        text: text.trim_end().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_and_queries() {
        let link = "<https://a/x?page=2>; rel=\"next\", <https://a/x?page=5>; rel=\"last\"";
        assert_eq!(next_page(Some(link)).as_deref(), Some("https://a/x?page=2"));
        assert_eq!(next_page(Some("<https://a/x>; rel=\"prev\"")), None);
        assert_eq!(encode("a b&c=d#é"), "a%20b%26c%3Dd%23%C3%A9");
    }

    #[test]
    fn server_text_loses_its_control_characters() {
        let odd = json!("a\u{1b}[31m\r\nb\u{202e}c");
        assert_eq!(line(&odd), "a [31m  b c");
    }
}
