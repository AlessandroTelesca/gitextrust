//! A small client for web APIs that speak JSON, such as GitHub's and those of build servers.
//!
//! - GET, POST and PATCH below one base URL. `https`; plain `http` only to this computer (for
//!   the tests' own servers), or to a server whose `http` address the user wrote themselves
//!   ([`Client::plain_allowed`]).
//! - TLS is checked against the certificates the system trusts.
//! - Redirects are followed to `https` only, and a redirect to another server gets none of the
//!   headers of the client, so that a token stays where it belongs.
//! - The proxy variables (`https_proxy`, `http_proxy`, `all_proxy`, `no_proxy`, either case) are
//!   honoured; this computer is never asked through a proxy.
//! - Every request has a time limit and every answer a size limit.
//! - Nothing is logged here, and the headers are marked sensitive for what logs below.
//!
//! Requests block: call them from a thread of their own, with a [`Cancel`] to give up on one.

use gitext_i18n::{tr, trf};
use std::fmt;
use std::io::Read as _;
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;
use ureq::http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Uri};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::{Agent, Proxy};

/// Who asks: the program and its version, nothing about the user.
pub const USER_AGENT: &str = concat!("gitextrust/", env!("CARGO_PKG_VERSION"));
/// The largest answer that is read, unless [`Client::with_limit`] says otherwise.
pub const DEFAULT_LIMIT: u64 = 4 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_REDIRECTS: usize = 5;

/// Set to give up on the requests of the clients that hold it. A request that is waiting for the
/// server notices it when the server answers or its time is up.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Why there is no answer. A status that says "no" is not one of these: see [`Response::status`].
#[derive(Debug)]
pub enum Error {
    /// The address cannot be used.
    Url(String),
    /// The server was not reached, or the connection failed.
    Network(String),
    Timeout,
    /// The answer is larger than the limit.
    TooLarge,
    /// A redirect that is not followed.
    Redirect(String),
    /// The answer is not JSON.
    Json(String),
    Cancelled,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Url(why) => f.write_str(&trf("the address cannot be used: {0}", &[&why])),
            Error::Network(why) => f.write_str(why),
            Error::Timeout => f.write_str(tr("the server did not answer in time")),
            Error::TooLarge => f.write_str(tr("the answer of the server is too large")),
            Error::Redirect(why) => f.write_str(&trf("the server redirects, but {0}", &[&why])),
            Error::Json(why) => {
                f.write_str(&trf("the answer of the server is not JSON: {0}", &[&why]))
            }
            Error::Cancelled => f.write_str(tr("cancelled")),
        }
    }
}

impl std::error::Error for Error {}

/// An answer of a server.
#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Response {
    /// The header `name`, if it is text.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }

    pub fn json(&self) -> Result<Value, Error> {
        serde_json::from_slice(&self.body).map_err(|e| Error::Json(e.to_string()))
    }
}

/// An address, taken apart.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Url {
    https: bool,
    /// Host and, if given, port.
    authority: String,
    host: String,
    /// From the first `/`, with the query.
    path: String,
}

impl Url {
    fn parse(text: &str) -> Result<Url, Error> {
        let uri: Uri = text.parse().map_err(|_| Error::Url(text.to_owned()))?;
        let https = match uri.scheme_str() {
            Some("https") => true,
            Some("http") => false,
            _ => return Err(Error::Url(trf("{0} is not http or https", &[&text]))),
        };
        let authority = uri.authority().map(|a| a.as_str().to_owned());
        let authority = authority.filter(|a| !a.contains('@'));
        let (Some(authority), Some(host)) = (authority, uri.host()) else {
            return Err(Error::Url(trf("{0} names no server, or a user", &[&text])));
        };
        Ok(Url {
            https,
            authority,
            host: host.trim_matches(['[', ']']).to_ascii_lowercase(),
            path: uri
                .path_and_query()
                .map_or_else(|| "/".to_owned(), |p| p.as_str().to_owned()),
        })
    }

    fn text(&self) -> String {
        let scheme = if self.https { "https" } else { "http" };
        format!("{scheme}://{}{}", self.authority, self.path)
    }

    fn same_server(&self, other: &Url) -> bool {
        self.https == other.https && self.authority.eq_ignore_ascii_case(&other.authority)
    }

    /// Where the `Location` header of an answer to `self` leads.
    fn follow(&self, location: &str) -> Result<Url, Error> {
        let text = if location.contains("://") {
            location.to_owned()
        } else if let Some(rest) = location.strip_prefix("//") {
            let scheme = if self.https { "https" } else { "http" };
            format!("{scheme}://{rest}")
        } else if location.starts_with('/') {
            let mut url = self.clone();
            url.path = location.to_owned();
            url.text()
        } else {
            let path = self.path.split('?').next().unwrap_or_default();
            let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
            let mut url = self.clone();
            url.path = format!("{folder}/{location}");
            url.text()
        };
        let next = Url::parse(&text)?;
        if !next.https {
            return Err(Error::Redirect(trf(
                "not to https: {0}",
                &[&next.authority],
            )));
        }
        Ok(next)
    }
}

/// Whether `host` is this computer.
fn is_local(host: &str) -> bool {
    host == "localhost" || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Whether the `no_proxy` list names `host` or a domain above it.
fn excluded(list: &str, host: &str) -> bool {
    list.split(',').map(str::trim).any(|entry| {
        let entry = entry.trim_start_matches('*').trim_start_matches('.');
        let entry = entry.to_ascii_lowercase();
        list.trim() == "*"
            || (!entry.is_empty() && (host == entry || host.ends_with(&format!(".{entry}"))))
    })
}

/// The variable that names the proxy for `url`, and its value.
fn proxy_setting(
    url: &Url,
    env: impl Fn(&str) -> Option<String>,
) -> Option<(&'static str, String)> {
    let set = |name: &'static str| {
        let value = env(name)?;
        (!value.trim().is_empty()).then_some((name, value))
    };
    if is_local(&url.host) {
        return None;
    }
    let none = set("no_proxy").or_else(|| set("NO_PROXY"));
    if none.is_some_and(|(_, list)| excluded(&list, &url.host)) {
        return None;
    }
    let own = if url.https {
        ["https_proxy", "HTTPS_PROXY"]
    } else {
        ["http_proxy", "HTTP_PROXY"]
    };
    own.into_iter()
        .chain(["all_proxy", "ALL_PROXY"])
        .find_map(set)
}

/// A client of the server at one base URL.
pub struct Client {
    agent: Agent,
    base: Url,
    headers: Vec<(HeaderName, HeaderValue)>,
    limit: u64,
    cancel: Cancel,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Not the headers: one of them may be a token.
        f.debug_struct("Client")
            .field("base", &self.base.text())
            .finish_non_exhaustive()
    }
}

impl Client {
    /// A client of `base`, such as `https://api.github.com`. Paths are added to it.
    pub fn new(base: &str) -> Result<Client, Error> {
        Client::with_timeout(base, TIMEOUT)
    }

    /// [`Client::new`] with another time limit for each request.
    pub fn with_timeout(base: &str, timeout: Duration) -> Result<Client, Error> {
        let url = Url::parse(base)?;
        if !url.https && !is_local(&url.host) {
            return Err(Error::Url(trf("{0} is not https", &[&url.text()])));
        }
        Client::build(url, timeout)
    }

    /// [`Client::new`] that also takes `http` for another computer. Only for an address the
    /// user wrote with `http://` themselves: what is sent there can be read on the way.
    pub fn plain_allowed(base: &str) -> Result<Client, Error> {
        Client::build(Url::parse(base)?, TIMEOUT)
    }

    fn build(mut base: Url, timeout: Duration) -> Result<Client, Error> {
        base.path.truncate(base.path.trim_end_matches('/').len());
        // rustls points to its aws-lc provider, for the post-quantum key exchange; that one
        // needs cmake or bindgen, `ring` only the C compiler.
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(RootCerts::PlatformVerifier)
            .unversioned_rustls_crypto_provider(Arc::new(provider))
            .build();
        let config = Agent::config_builder()
            .tls_config(tls)
            .user_agent(USER_AGENT)
            .http_status_as_error(false)
            // They are followed here, by rules of their own.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .timeout_global(Some(timeout))
            .timeout_connect(Some(CONNECT_TIMEOUT.min(timeout)))
            // Chosen for each request.
            .proxy(None)
            .build();
        Ok(Client {
            agent: config.new_agent(),
            base,
            headers: Vec::new(),
            limit: DEFAULT_LIMIT,
            cancel: Cancel::default(),
        })
    }

    /// Send the header `name` with every request to the base server, `Authorization` for one.
    pub fn with_header(mut self, name: &str, value: &str) -> Result<Client, Error> {
        let bad = || Error::Url(trf("the header {0} cannot be sent", &[&name]));
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| bad())?;
        let mut value = HeaderValue::from_str(value).map_err(|_| bad())?;
        value.set_sensitive(true);
        self.headers.retain(|(n, _)| *n != name);
        self.headers.push((name, value));
        Ok(self)
    }

    /// Read answers of up to `bytes`.
    #[must_use]
    pub fn with_limit(mut self, bytes: u64) -> Client {
        self.limit = bytes;
        self
    }

    /// Give up when `cancel` says so.
    #[must_use]
    pub fn with_cancel(mut self, cancel: Cancel) -> Client {
        self.cancel = cancel;
        self
    }

    pub fn get(&self, path: &str) -> Result<Response, Error> {
        self.send(Method::GET, path, None)
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Response, Error> {
        self.send(Method::POST, path, Some(body.to_string()))
    }

    pub fn patch(&self, path: &str, body: &Value) -> Result<Response, Error> {
        self.send(Method::PATCH, path, Some(body.to_string()))
    }

    /// `path` below the base URL, or a full URL of the same server (the "next page" of a list).
    fn url(&self, path: &str) -> Result<Url, Error> {
        if path.contains("://") {
            let url = Url::parse(path)?;
            if !url.same_server(&self.base) {
                return Err(Error::Url(trf("{0} is another server", &[&path])));
            }
            return Ok(url);
        }
        let mut url = self.base.clone();
        url.path = format!("{}/{}", self.base.path, path.trim_start_matches('/'));
        Ok(url)
    }

    fn send(&self, method: Method, path: &str, body: Option<String>) -> Result<Response, Error> {
        let mut url = self.url(path)?;
        for _ in 0..=MAX_REDIRECTS {
            let answer = self.once(&method, &url, body.as_deref())?;
            let status = answer.status;
            if !matches!(status, 301 | 302 | 303 | 307 | 308) {
                return Ok(answer);
            }
            let Some(location) = answer.header("location") else {
                return Ok(answer);
            };
            // Only 307 and 308 keep the method and the body; anything else would turn a change
            // into a read that seems to succeed.
            if method != Method::GET && !matches!(status, 307 | 308) {
                return Err(Error::Redirect(tr("a change is not sent again").to_owned()));
            }
            url = url.follow(location)?;
        }
        Err(Error::Redirect(tr("too many times").to_owned()))
    }

    /// One request, without following anything.
    fn once(&self, method: &Method, url: &Url, body: Option<&str>) -> Result<Response, Error> {
        if self.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let mut request = Request::builder()
            .method(method.clone())
            .uri(url.text())
            .header("accept", "application/json");
        if url.same_server(&self.base)
            && let Some(headers) = request.headers_mut()
        {
            for (name, value) in &self.headers {
                headers.insert(name.clone(), value.clone());
            }
        }
        let proxy = match proxy_setting(url, |name| std::env::var(name).ok()) {
            // Its value may hold a password: only the variable is named.
            Some((name, value)) => Some(
                Proxy::new(value.trim())
                    .map_err(|_| Error::Network(trf("{0} is not a proxy address", &[&name])))?,
            ),
            None => None,
        };
        let sent = match body {
            Some(body) => {
                let request = request.header("content-type", "application/json");
                let request = request.body(body.as_bytes()).map_err(failed)?;
                let request = self.agent.configure_request(request).proxy(proxy).build();
                self.agent.run(request)
            }
            None => {
                let request = request.body(()).map_err(failed)?;
                let request = self.agent.configure_request(request).proxy(proxy).build();
                self.agent.run(request)
            }
        };
        let answer = sent.map_err(|e| self.ureq_error(e))?;
        let (parts, body) = answer.into_parts();
        let mut reader = body.into_reader();
        let mut read = Vec::new();
        let mut chunk = [0; 16 * 1024];
        loop {
            if self.cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let count = reader
                .read(&mut chunk)
                .map_err(|e| self.ureq_error(e.into()))?;
            if count == 0 {
                break;
            }
            if read.len() as u64 + count as u64 > self.limit {
                return Err(Error::TooLarge);
            }
            read.extend_from_slice(&chunk[..count]);
        }
        Ok(Response {
            status: parts.status.as_u16(),
            headers: parts.headers,
            body: read,
        })
    }

    fn ureq_error(&self, error: ureq::Error) -> Error {
        match error {
            _ if self.cancel.is_cancelled() => Error::Cancelled,
            ureq::Error::Timeout(_) => Error::Timeout,
            ureq::Error::Io(e) if e.kind() == std::io::ErrorKind::TimedOut => Error::Timeout,
            other => failed(other),
        }
    }
}

fn failed(error: impl fmt::Display) -> Error {
    Error::Network(error.to_string())
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::net::TcpListener;
    use std::sync::mpsc;

    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn redirects_lead_to_https_only() {
        let from = url("https://api.example.com/repos/a/b?page=1");
        let to = |location| from.follow(location).map(|u| u.text());
        assert_eq!(
            to("https://other.example.com/x").unwrap(),
            "https://other.example.com/x"
        );
        assert_eq!(to("/x?y").unwrap(), "https://api.example.com/x?y");
        assert_eq!(to("c").unwrap(), "https://api.example.com/repos/a/c");
        assert_eq!(
            to("//cdn.example.com/z").unwrap(),
            "https://cdn.example.com/z"
        );
        assert!(matches!(
            to("http://api.example.com/x"),
            Err(Error::Redirect(_))
        ));
        assert!(to("ftp://api.example.com/x").is_err());
        assert!(!from.same_server(&url("https://other.example.com/x")));
        assert!(from.same_server(&url("https://API.example.com/x")));
    }

    #[test]
    fn a_base_url_is_https_unless_it_is_this_computer() {
        assert!(Client::new("https://api.github.com").is_ok());
        assert!(Client::new("http://127.0.0.1:1234").is_ok());
        assert!(Client::new("http://[::1]:1234").is_ok());
        assert!(Client::new("http://localhost/api/v3").is_ok());
        assert!(Client::new("http://api.github.com").is_err());
        assert!(Client::new("https://user:pass@example.com").is_err());
        assert!(Client::new("api.github.com").is_err());
        let client = Client::new("https://ghe.example.com/api/v3/").unwrap();
        let of = |path| client.url(path).map(|u| u.text());
        assert_eq!(of("/user").unwrap(), "https://ghe.example.com/api/v3/user");
        assert_eq!(
            of("https://ghe.example.com/api/v3/x?page=2").unwrap(),
            "https://ghe.example.com/api/v3/x?page=2"
        );
        assert!(of("https://evil.example.com/x").is_err());
    }

    #[test]
    fn the_proxy_variables_choose_by_scheme_and_leave_this_computer_alone() {
        let env = |pairs: &'static [(&str, &str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        let chosen = |to: &str, pairs| proxy_setting(&url(to), env(pairs)).map(|(_, v)| v);
        let both: &[(&str, &str)] = &[("HTTPS_PROXY", "s:1"), ("http_proxy", "p:2")];
        assert_eq!(chosen("https://example.com", both).as_deref(), Some("s:1"));
        assert_eq!(chosen("http://example.com", both).as_deref(), Some("p:2"));
        assert_eq!(chosen("http://127.0.0.1:80", both), None);
        let all: &[(&str, &str)] = &[("all_proxy", "a:3"), ("https_proxy", " ")];
        assert_eq!(chosen("https://example.com", all).as_deref(), Some("a:3"));
        let some: &[(&str, &str)] = &[
            ("https_proxy", "s:1"),
            ("no_proxy", "other.org, .example.com"),
        ];
        assert_eq!(chosen("https://example.com", some), None);
        assert_eq!(chosen("https://api.example.com", some), None);
        assert_eq!(
            chosen("https://badexample.com", some).as_deref(),
            Some("s:1")
        );
        let none: &[(&str, &str)] = &[("https_proxy", "s:1"), ("NO_PROXY", "*")];
        assert_eq!(chosen("https://example.com", none), None);
    }

    /// A server on this computer for one request each: it keeps what was sent and answers with
    /// the next of `answers`; `None` keeps the connection open and says nothing.
    fn server(answers: Vec<Option<String>>) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/api", listener.local_addr().unwrap());
        let (tx, requests) = mpsc::channel();
        std::thread::spawn(move || {
            for answer in answers {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut request = Vec::new();
                let mut chunk = [0; 4096];
                // Until the headers and as much body as they announce are there.
                loop {
                    let text = String::from_utf8_lossy(&request).to_ascii_lowercase();
                    if let Some((head, body)) = text.split_once("\r\n\r\n") {
                        let length = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .map_or(0, |l| l.trim().parse().unwrap());
                        if body.len() >= length {
                            break;
                        }
                    }
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => request.extend_from_slice(&chunk[..n]),
                    }
                }
                let _ = tx.send(String::from_utf8_lossy(&request).into_owned());
                match answer {
                    Some(answer) => {
                        let _ = stream.write_all(answer.as_bytes());
                    }
                    None => std::thread::sleep(Duration::from_secs(1)),
                }
            }
        });
        (base, requests)
    }

    fn reply(status: &str, headers: &str, body: &str) -> Option<String> {
        Some(format!(
            "HTTP/1.1 {status}\r\n{headers}content-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
    }

    #[test]
    fn requests_carry_json_and_headers_and_answers_are_read() {
        let (base, requests) = server(vec![
            reply("201 Created", "x-one: 1\r\n", r#"{"id":7}"#),
            reply("422 Unprocessable Entity", "", "{}"),
        ]);
        let client = Client::new(&base).unwrap();
        let client = client
            .with_header("Authorization", "Bearer s3cret")
            .unwrap();
        assert!(!format!("{client:?}").contains("s3cret"));
        let answer = client.post("/repos", &serde_json::json!({"name": "x"}));
        let answer = answer.unwrap();
        assert_eq!((answer.status, answer.header("x-one")), (201, Some("1")));
        assert_eq!(answer.json().unwrap()["id"], 7);
        let sent = requests.recv().unwrap();
        let lower = sent.to_ascii_lowercase();
        assert!(sent.starts_with("POST /api/repos HTTP/1.1"), "{sent}");
        assert!(lower.contains("content-type: application/json"), "{sent}");
        assert!(sent.contains("Bearer s3cret"), "{sent}");
        assert!(sent.ends_with(r#"{"name":"x"}"#), "{sent}");
        assert!(
            lower.contains(&format!("user-agent: {USER_AGENT}")),
            "{sent}"
        );
        // A status that says no is an answer too.
        let answer = client.patch("repos/x", &serde_json::json!({})).unwrap();
        assert_eq!(answer.status, 422);
        let sent = requests.recv().unwrap();
        assert!(sent.starts_with("PATCH /api/repos/x HTTP/1.1"), "{sent}");
    }

    #[test]
    fn large_slow_redirected_and_cancelled_requests_end_with_an_error() {
        let large = "x".repeat(2000);
        let away = "location: http://example.invalid/\r\n";
        let (base, _requests) = server(vec![
            reply("200 OK", "", &large),
            reply("302 Found", away, ""),
            reply("302 Found", "location: https://example.invalid/\r\n", ""),
            None,
        ]);
        let client = Client::with_timeout(&base, Duration::from_millis(300)).unwrap();
        let client = client.with_limit(1000);
        assert!(matches!(client.get("a"), Err(Error::TooLarge)));
        assert!(matches!(client.get("b"), Err(Error::Redirect(_))));
        let posted = client.post("c", &Value::Null);
        assert!(matches!(posted, Err(Error::Redirect(_))), "{posted:?}");
        let slow = client.get("d");
        assert!(matches!(slow, Err(Error::Timeout)), "{slow:?}");
        let cancel = Cancel::default();
        cancel.cancel();
        let client = client.with_cancel(cancel);
        assert!(matches!(client.get("e"), Err(Error::Cancelled)));
    }
}
