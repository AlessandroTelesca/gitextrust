//! Asking a build server: the login is put into the request, and what the server answers is
//! turned into something the watcher knows what to do with.

use gitext_i18n::{tr, trf};
use std::fmt;

use serde_json::Value;

use crate::http::{Cancel, Client, Error, Response};
use crate::web::one_line;

/// The largest answer that is read.
const LIMIT: u64 = 16 * 1024 * 1024;

/// How the user is known to the server. `Debug` shows no secret.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) enum Login {
    #[default]
    Guest,
    Password {
        user: String,
        password: String,
    },
    Token(String),
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Guest => "Guest",
            Self::Password { .. } => "Password(..)",
            Self::Token(_) => "Token(..)",
        })
    }
}

/// Why a server gave nothing. The texts are fit to be shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Fail {
    /// The server wants a login, or another one.
    Unauthorized(String),
    NotFound(String),
    /// Anything else: not reached, an answer that cannot be read, settings that cannot be used.
    Other(String),
    Cancelled,
}

impl Fail {
    pub(crate) fn text(&self) -> &str {
        match self {
            Self::Unauthorized(text) | Self::NotFound(text) | Self::Other(text) => text,
            Self::Cancelled => tr("cancelled"),
        }
    }
}

impl From<Error> for Fail {
    fn from(error: Error) -> Self {
        match error {
            Error::Cancelled => Self::Cancelled,
            other => Self::Other(one_line(&other.to_string())),
        }
    }
}

pub(crate) fn unreadable() -> Fail {
    Fail::Other(tr("the answer of the server could not be read").to_owned())
}

pub(crate) fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut word = 0_u32;
        for at in 0..3 {
            word = (word << 8) | u32::from(chunk.get(at).copied().unwrap_or(0));
        }
        for at in 0..4 {
            if at <= chunk.len() {
                out.push(char::from(DIGITS[(word >> (18 - 6 * at)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The value of an `Authorization: Basic` header.
pub(crate) fn basic(user: &str, password: &str) -> String {
    format!("Basic {}", base64(format!("{user}:{password}").as_bytes()))
}

/// A build server at one address.
pub(crate) struct Server {
    client: Client,
}

impl Server {
    /// The server at `base`. Plain `http` is used only where `base` itself says so: what reads
    /// the settings never adds it.
    pub(crate) fn new(
        base: &str,
        headers: &[(&str, String)],
        cancel: &Cancel,
    ) -> Result<Self, Fail> {
        let plain = base.to_ascii_lowercase().starts_with("http://");
        let mut client = if plain {
            Client::plain_allowed(base)
        } else {
            Client::new(base)
        }
        .map_err(|_| Fail::Other(tr("the server address cannot be used").to_owned()))?;
        for (name, value) in headers {
            client = client.with_header(name, value).map_err(|_| {
                Fail::Other(tr("the login holds characters that cannot be sent").to_owned())
            })?;
        }
        Ok(Self {
            client: client.with_limit(LIMIT).with_cancel(cancel.clone()),
        })
    }

    /// The answer to `GET path`, if it is one that says "here you are".
    pub(crate) fn get(&self, path: &str) -> Result<Response, Fail> {
        let answer = self.client.get(path)?;
        let status = answer.status;
        // A login page instead of the data, as Jenkins, TeamCity and Azure DevOps send it.
        let page = answer
            .header("content-type")
            .is_some_and(|t| t.trim_start().starts_with("text/html"));
        let limited = answer.header("x-ratelimit-remaining") == Some("0");
        match status {
            203 => Err(Fail::Unauthorized(
                tr("the server asks for a login").to_owned(),
            )),
            200..300 if page => Err(Fail::Unauthorized(
                tr("the server answered with a login page").to_owned(),
            )),
            200..300 => Ok(answer),
            403 | 429 if limited || status == 429 => Err(Fail::Other(
                tr("the server's limit of requests is reached").to_owned(),
            )),
            401 | 403 => Err(Fail::Unauthorized(trf(
                "the server refused the login ({0})",
                &[&status],
            ))),
            404 => Err(Fail::NotFound(
                tr("not found on the server (404); check the settings").to_owned(),
            )),
            _ => Err(Fail::Other(trf("the server answered {0}", &[&status]))),
        }
    }

    pub(crate) fn json(&self, path: &str) -> Result<(Value, Response), Fail> {
        let answer = self.get(path)?;
        let value = answer.json().map_err(|_| unreadable())?;
        Ok((value, answer))
    }
}

/// A number or a string of a server as text.
pub(crate) fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(one_line(s)),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// The web address a server names, if it is one.
pub(crate) fn web_address(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|a| crate::web::is_web_address(a))
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_as_in_the_rfc() {
        for (plain, coded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(plain.as_bytes()), coded);
        }
        assert_eq!(basic("", "pat"), "Basic OnBhdA==");
    }

    #[test]
    fn a_login_is_not_shown() {
        let login = Login::Token("sec-1".to_owned());
        assert!(!format!("{login:?}").contains("sec-1"));
    }
}
