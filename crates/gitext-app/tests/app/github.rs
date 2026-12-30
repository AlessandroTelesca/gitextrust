//! The GitHub window and its access tokens, against a server of the test on this computer. git's
//! configuration is the test's own, with a credential helper that writes down what it is asked,
//! and `insteadOf` turns GitHub's addresses into bare repositories on the disk.

use std::io::{Read, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use egui::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::desktop::Desktop;
use gitext_app::{AppOptions, GitExtApp};

use crate::external::Fake;
use crate::support::*;

pub(crate) type App = Harness<'static, GitExtApp>;

const ITEM: &str = "Fork/Clone repository...";
const SIGNED_IN: &str = "Signed in to github.com as octo.";
pub(crate) const PLANTED: &str = "ghp_planted0123456789SECRET";
const TYPED: &str = "ghp_typed9876543210SECRET";

#[derive(Clone, Debug)]
pub(crate) struct Request {
    /// `GET /user`.
    pub(crate) line: String,
    pub(crate) authorization: String,
    pub(crate) accept: String,
    version: String,
    pub(crate) body: String,
}

pub(crate) struct Answer {
    pub(crate) status: u16,
    pub(crate) headers: &'static str,
    pub(crate) body: String,
}

pub(crate) fn ok(body: impl Into<String>) -> Answer {
    Answer {
        status: 200,
        headers: "",
        body: body.into(),
    }
}

pub(crate) fn refuse(status: u16, headers: &'static str, body: &str) -> Answer {
    Answer {
        status,
        headers,
        body: body.to_owned(),
    }
}

pub(crate) struct Server {
    pub(crate) url: String,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl Server {
    /// Each connection has a thread of its own, so a route may hold one up.
    pub(crate) fn new(route: impl Fn(&Request) -> Answer + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let route = Arc::new(route);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let (route, seen) = (Arc::clone(&route), Arc::clone(&seen));
                std::thread::spawn(move || {
                    let Some(request) = receive(&mut stream) else {
                        return;
                    };
                    seen.lock().unwrap().push(request.clone());
                    let answer = route(&request);
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {} X\r\n{}content-length: {}\r\nconnection: close\r\n\r\n{}",
                        answer.status,
                        answer.headers,
                        answer.body.len(),
                        answer.body
                    );
                });
            }
        });
        Self { url, requests }
    }

    pub(crate) fn lines(&self) -> Vec<String> {
        let requests = self.requests.lock().unwrap();
        requests.iter().map(|r| r.line.clone()).collect()
    }

    pub(crate) fn request(&self, line: &str) -> Request {
        let requests = self.requests.lock().unwrap();
        let found = requests.iter().find(|r| r.line == line);
        found.cloned().unwrap_or_else(|| panic!("no {line}"))
    }
}

fn receive(stream: &mut TcpStream) -> Option<Request> {
    let mut read = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        let text = String::from_utf8_lossy(&read).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let header = |name: &str| {
                let found = head.lines().find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case(name).then(|| value.trim())
                });
                found.unwrap_or_default().to_owned()
            };
            let length: usize = header("content-length").parse().unwrap_or(0);
            if body.len() >= length {
                let first = head.lines().next()?;
                return Some(Request {
                    line: first.rsplit_once(' ')?.0.to_owned(),
                    authorization: header("authorization"),
                    accept: header("accept"),
                    version: header("x-github-api-version"),
                    body: body.to_owned(),
                });
            }
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(n) => read.extend_from_slice(&chunk[..n]),
        }
    }
}

/// A repository as GitHub describes it.
pub(crate) fn repository(owner: &str, name: &str, fork: bool, parent: Option<&str>) -> String {
    let parent = parent.map_or_else(String::new, |of| {
        format!(r#","parent":{}"#, repository(of, name, false, None))
    });
    format!(
        r#"{{"name":"{name}","owner":{{"login":"{owner}"}},"fork":{fork},"private":false,
"forks_count":3,"description":"A tool\u001b[31m","homepage":"https://tool.example/",
"clone_url":"https://github.com/{owner}/{name}.git",
"ssh_url":"git@github.com:{owner}/{name}.git"{parent}}}"#
    )
}

/// What the server says to anyone whose token is one of `good`.
fn github(good: &'static [&'static str]) -> impl Fn(&Request) -> Answer + Send + 'static {
    move |request| {
        let token = request.authorization.strip_prefix("Bearer ");
        if !token.is_some_and(|t| good.contains(&t)) {
            return refuse(401, "", r#"{"message":"Bad credentials"}"#);
        }
        let path = request.line.split('?').next().unwrap_or_default();
        match path {
            "GET /user" => ok(r#"{"login":"octo"}"#),
            "GET /user/repos" => ok(format!("[{}]", repository("octo", "tool", true, None))),
            "GET /repos/octo/tool" => ok(repository("octo", "tool", true, Some("up"))),
            "GET /search/repositories" => ok(format!(
                r#"{{"items":[{}]}}"#,
                repository("other", "lib", false, None)
            )),
            "POST /repos/other/lib/forks" => refuse(202, "", "{}"),
            _ => refuse(404, "", r#"{"message":"Not Found"}"#),
        }
    }
}

/// The test's own git configuration, repositories and folders.
pub(crate) struct Setup {
    pub(crate) root: PathBuf,
    pub(crate) conf: PathBuf,
}

impl Setup {
    pub(crate) fn new(name: &str, helper: bool, token: Option<&str>) -> Self {
        let root = temp_dir(name);
        let script = r#"dir=$(dirname "$0")
input=$(cat)
printf '%s\n--\n' "$input" >>"$dir/$1.log"
if [ "$1" = get ] && [ -f "$dir/token" ]; then
  echo username=octo
  printf 'password=%s\n' "$(cat "$dir/token")"
fi
"#;
        std::fs::write(root.join("helper.sh"), script).unwrap();
        if let Some(token) = token {
            std::fs::write(root.join("token"), token).unwrap();
        }
        let at = root.display();
        let helper = if helper {
            format!("[credential]\n\thelper = !sh '{at}/helper.sh'\n")
        } else {
            String::new()
        };
        let config = format!(
            "[user]\n\tname = T\n\temail = t@example.com\n{helper}\
             [url \"{at}/repos/\"]\n\tinsteadOf = git@github.com:\n\
             \tinsteadOf = https://github.com/\n"
        );
        std::fs::write(root.join("gitconfig"), config).unwrap();
        let conf = root.join("conf");
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::create_dir_all(root.join("dest")).unwrap();
        Self { root, conf }
    }

    /// The bare repository `insteadOf` turns `owner/name` into, with one commit.
    fn repository(&self, owner: &str, name: &str) {
        let work = self.root.join(format!("work-{owner}"));
        std::fs::create_dir_all(&work).unwrap();
        run(&work, &["init", "-q", "-b", "main"]);
        std::fs::write(work.join("a.txt"), "a\n").unwrap();
        run(&work, &["add", "a.txt"]);
        run(&work, &["commit", "-q", "-m", "First"]);
        let bare = self.root.join(format!("repos/{owner}/{name}.git"));
        let to = bare.to_str().unwrap();
        run(&work, &["clone", "-q", "--bare", ".", to]);
    }

    /// What the credential helper was given with `action`.
    pub(crate) fn helper_log(&self, action: &str) -> String {
        std::fs::read_to_string(self.root.join(format!("{action}.log"))).unwrap_or_default()
    }

    fn app(&self, server: &Server, fake: &Fake) -> App {
        let global = self.root.join("gitconfig");
        let mut app = GitExtApp::with_options(AppOptions {
            git_env: vec![("GIT_CONFIG_GLOBAL".into(), global.into())],
            desktop: Desktop::of(fake.clone()),
            ..options(Some(&self.conf), None)
        });
        app.set_github_api(&server.url);
        let mut h = harness(app);
        h.set_size(egui::vec2(923.0, 800.0));
        h.run();
        h
    }
}

fn open_window(h: &mut App) {
    click(h, Role::Button, "GitHub");
    click(h, Role::MenuItem, ITEM);
}

/// Every text of the window and every line of the command log: none says `secret`.
pub(crate) fn assert_unseen(h: &App, secret: &str) {
    for node in h.query_all(egui_kittest::kittest::by()) {
        let node = node.accesskit_node();
        for text in [node.label(), node.value()].into_iter().flatten() {
            assert!(!text.contains(secret), "{text} shows the token");
        }
    }
    for entry in gitext_git::command_log() {
        let line = format!("{entry:?}");
        assert!(!line.contains(secret), "the log has the token: {line}");
    }
}

/// No file below `dir` holds `secret`, but the helper's own.
pub(crate) fn assert_unsaved(dir: &Path, secret: &str) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            assert_unsaved(&path, secret);
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let helpers = name == "token" || name.ends_with(".log");
        if !helpers && let Ok(content) = std::fs::read(&path) {
            let found = content
                .windows(secret.len())
                .any(|w| w == secret.as_bytes());
            assert!(!found, "{} holds the token", path.display());
        }
    }
}

fn type_token(h: &mut App, token: &str) {
    wait_for_label(h, Role::PasswordInput, "Access token");
    h.run();
    h.get_by_role_and_label(Role::PasswordInput, "Access token")
        .click();
    h.step();
    h.get_by_role_and_label(Role::PasswordInput, "Access token")
        .type_text(token);
    h.run();
    assert_unseen(h, token);
    click(h, Role::Button, "Connect");
}

#[test]
fn the_helpers_token_lists_forks_and_clones_and_is_shown_nowhere() {
    let setup = Setup::new("github-clone", true, Some(PLANTED));
    setup.repository("octo", "tool");
    setup.repository("up", "tool");
    let server = Server::new(github(&[PLANTED]));
    let fake = Fake::with(&["xdg-open"]);
    let mut h = setup.app(&server, &fake);
    // Nothing is asked of GitHub or of the helpers before the window is opened.
    click(&mut h, Role::Button, "GitHub");
    wait_for_label(&mut h, Role::MenuItem, ITEM);
    assert!(server.lines().is_empty());
    assert_eq!(setup.helper_log("get"), "");

    click(&mut h, Role::MenuItem, ITEM);
    wait_for_label(&mut h, Role::Label, SIGNED_IN);
    assert!(setup.helper_log("get").contains("host=github.com"));
    assert!(setup.helper_log("store").contains(PLANTED));
    let user = server.request("GET /user");
    assert_eq!(user.authorization, format!("Bearer {PLANTED}"));
    assert_eq!(user.version, "2026-03-10");
    wait_for_label(&mut h, Role::ListItem, "octo/tool");

    // Search, the homepage, and a fork.
    click(&mut h, Role::Button, "Search for repositories");
    replace_text(&mut h, "Search for", "lib & more");
    click(&mut h, Role::Button, "Search");
    wait_for_label(&mut h, Role::ListItem, "other/lib");
    let asked = "GET /search/repositories?q=lib%20%26%20more&per_page=100";
    assert!(
        server.lines().iter().any(|l| l == asked),
        "{:?}",
        server.lines()
    );
    click(&mut h, Role::Button, "Open github page");
    let opened: Vec<String> = fake.take().into_iter().flat_map(|l| l.1).collect();
    assert_eq!(opened, ["https://tool.example/"]);
    click(&mut h, Role::Button, "Fork!");
    label_with(&mut h, "Forked.");
    assert_eq!(server.request("POST /repos/other/lib/forks").body, "{}");

    // Back on "My repositories": the fork is cloned with its upstream.
    wait_for_label(&mut h, Role::ListItem, "octo/tool");
    let dest = setup.root.join("dest");
    replace_text(&mut h, "Destination folder:", dest.to_str().unwrap());
    label_with(&mut h, "\"up\" will be added as a remote");
    label_with(&mut h, "Will clone git@github.com:octo/tool.git into");
    assert_unseen(&h, PLANTED);
    click(&mut h, Role::Button, "Clone");
    let cloned = dest.join("tool");
    // The process window stays ("Keep dialog open" is the default).
    wait_for_label(&mut h, Role::Label, "Done");
    let log = h.state().process_log().unwrap();
    assert!(log.contains("Cloning into"), "{log}");
    assert!(!log.contains(PLANTED), "{log}");
    click(&mut h, Role::Button, "OK");
    wait_until(&mut h, "the clone to open", |app| {
        loaded(app) && !app.is_github_busy()
    });
    assert_eq!(h.state().repo().unwrap().info.root(), cloned);
    let url = |remote: &str| run(&cloned, &["config", &format!("remote.{remote}.url")]);
    assert_eq!(url("origin"), "git@github.com:octo/tool.git");
    assert_eq!(url("up"), "git@github.com:up/tool.git");

    assert_unseen(&h, PLANTED);
    assert!(fake.take().is_empty());
    drop(h);
    assert_unsaved(&setup.root, PLANTED);
    assert_unsaved(test_home(), PLANTED);
    let _ = std::fs::remove_dir_all(&setup.root);
}

#[test]
fn a_refused_token_is_rejected_and_a_typed_one_goes_to_the_helper() {
    let setup = Setup::new("github-refused", true, Some(PLANTED));
    let server = Server::new(github(&[TYPED]));
    let fake = Fake::with(&["xdg-open"]);
    let mut h = setup.app(&server, &fake);
    open_window(&mut h);
    label_with(&mut h, "GitHub refused the token");
    label_with(&mut h, "Bad credentials");
    assert!(setup.helper_log("erase").contains(PLANTED));
    assert_eq!(setup.helper_log("store"), "");
    assert!(is_checked(
        &h,
        Role::CheckBox,
        "Keep the token with git's credential helper"
    ));
    for name in [
        "New token (public repositories)...",
        "New token (private too)...",
    ] {
        click(&mut h, Role::Button, name);
    }
    let opened: Vec<String> = fake.take().into_iter().flat_map(|l| l.1).collect();
    let page = "https://github.com/settings/tokens/new?description=gitextrust&scopes=";
    assert_eq!(
        opened,
        [format!("{page}public_repo"), format!("{page}repo")]
    );

    type_token(&mut h, TYPED);
    wait_for_label(&mut h, Role::Label, SIGNED_IN);
    let stored = setup.helper_log("store");
    assert!(stored.contains(&format!("password={TYPED}")), "{stored}");
    assert!(stored.contains("host=github.com") && stored.contains("username=octo"));
    assert_unseen(&h, TYPED);
    assert_unseen(&h, PLANTED);
    drop(h);
    for secret in [TYPED, PLANTED] {
        assert_unsaved(&setup.root, secret);
        assert_unsaved(test_home(), secret);
    }
    let _ = std::fs::remove_dir_all(&setup.root);
}

#[test]
fn without_a_helper_a_token_is_kept_for_this_run_only() {
    let setup = Setup::new("github-session", false, None);
    let server = Server::new(github(&[TYPED]));
    let fake = Fake::default();
    let mut h = setup.app(&server, &fake);
    open_window(&mut h);
    label_with(&mut h, "No git credential helper is configured");
    label_with(&mut h, "gh auth setup-git");
    assert!(!has(
        &h,
        Role::CheckBox,
        "Keep the token with git's credential helper"
    ));
    type_token(&mut h, TYPED);
    wait_for_label(&mut h, Role::Label, SIGNED_IN);
    // The title bar has a "Close" of its own.
    let buttons = h.query_all_by_role_and_label(Role::Button, "Close");
    buttons.last().unwrap().click();
    wait_for(&mut h, "the window to close", |h| {
        !has(h, Role::Label, SIGNED_IN)
    });
    // Opened again: no question.
    open_window(&mut h);
    wait_for_label(&mut h, Role::Label, SIGNED_IN);
    assert_unseen(&h, TYPED);
    drop(h);
    assert_unsaved(&setup.root, TYPED);
    assert_unsaved(test_home(), TYPED);

    // Another run of the program knows nothing of it.
    let mut h = setup.app(&server, &fake);
    open_window(&mut h);
    wait_for_label(&mut h, Role::PasswordInput, "Access token");
    let _ = std::fs::remove_dir_all(&setup.root);
}

#[test]
fn what_github_refuses_is_said_in_plain_words() {
    let setup = Setup::new("github-errors", true, Some(PLANTED));
    let calls = Mutex::new(0);
    let server = Server::new(move |request: &Request| {
        let path = request.line.split('?').next().unwrap_or_default();
        match path {
            "GET /user" => ok(r#"{"login":"octo"}"#),
            "GET /user/repos" => {
                let mut calls = calls.lock().unwrap();
                *calls += 1;
                match *calls {
                    1 => refuse(
                        403,
                        "x-ratelimit-remaining: 0\r\nx-ratelimit-reset: 0\r\n",
                        r#"{"message":"API rate limit exceeded"}"#,
                    ),
                    2 => ok("<html>"),
                    // Names and addresses that must not reach git.
                    _ => ok(format!(
                        r#"[{{"name":"..","owner":{{"login":"octo"}}}},
{{"name":"evil","owner":{{"login":"octo"}},"ssh_url":"ext::sh -c id",
"clone_url":"--upload-pack=id","homepage":"file:///etc/passwd"}},
{}]"#,
                        repository("-x", "y", false, None)
                    )),
                }
            }
            "GET /search/repositories" => ok(format!(
                r#"{{"items":[{}]}}"#,
                repository("other", "lib", false, None)
            )),
            "POST /repos/other/lib/forks" => refuse(
                422,
                "",
                r#"{"message":"Validation Failed","errors":[{"message":"name already exists"}]}"#,
            ),
            "GET /users/nobody/repos" => refuse(404, "", r#"{"message":"Not Found"}"#),
            // An echo of the token is not shown.
            "GET /users/echo/repos" => refuse(500, "", &format!(r#"{{"message":"{PLANTED}"}}"#)),
            _ => refuse(403, "", r#"{"message":"Resource not accessible"}"#),
        }
    });
    let fake = Fake::with(&["xdg-open"]);
    let mut h = setup.app(&server, &fake);
    open_window(&mut h);
    label_with(&mut h, "rate limit is reached");
    click(&mut h, Role::Button, "Refresh list");
    label_with(&mut h, "could not be read");
    click(&mut h, Role::Button, "Refresh list");
    wait_for_label(&mut h, Role::ListItem, "octo/evil");
    let dest = setup.root.join("dest");
    replace_text(&mut h, "Destination folder:", dest.to_str().unwrap());
    assert!(!has(&h, Role::ListItem, "octo/.."));
    assert!(!has(&h, Role::ListItem, "-x/y"));
    label_with(&mut h, "no address of this repository that can be used");
    click(&mut h, Role::Button, "Clone");
    label_with(&mut h, "GitHub sent no address that can be used");
    assert!(!h.state().is_github_busy());

    click(&mut h, Role::Button, "Search for repositories");
    replace_text(&mut h, "Search for", "lib");
    click(&mut h, Role::Button, "Search");
    wait_for_label(&mut h, Role::ListItem, "other/lib");
    click(&mut h, Role::Button, "Fork!");
    let why = label_with(&mut h, "Failed to fork");
    assert!(why.contains("Validation Failed"), "{why}");
    assert!(why.contains("name already exists"), "{why}");
    replace_text(&mut h, "Search for", "nobody");
    click(&mut h, Role::Button, "Get from user");
    label_with(&mut h, "GitHub has nothing there");
    replace_text(&mut h, "Search for", "echo");
    click(&mut h, Role::Button, "Get from user");
    label_with(&mut h, "status 500");
    assert_unseen(&h, PLANTED);
    let _ = std::fs::remove_dir_all(&setup.root);
}

#[test]
fn the_plugins_page_names_the_scopes_and_keeps_the_enterprise_hosts() {
    let setup = Setup::new("github-settings", true, None);
    let server = Server::new(github(&[]));
    let fake = Fake::with(&["xdg-open"]);
    let mut h = setup.app(&server, &fake);
    click(&mut h, Role::Button, "Plugins");
    click(&mut h, Role::MenuItem, "GitHub");
    label_with(&mut h, "keeps no token of its own");
    label_with(&mut h, "public_repo");
    replace_text(
        &mut h,
        "GitHub Enterprise hosts",
        "Git.Corp.example, not a/host",
    );
    click(&mut h, Role::Button, "OK");
    h.run();
    let file = std::fs::read_to_string(setup.conf.join("plugin_github.txt")).unwrap();
    assert!(file.contains("enterprise_hosts=Git.Corp.example, not a/host"));
    open_window(&mut h);
    // With no token anywhere the form says so.
    label_with(&mut h, "There is no access token for github.com yet.");
    wait_for_label(&mut h, Role::Label, "Server:");
    assert!(server.lines().is_empty());
    let _ = std::fs::remove_dir_all(&setup.root);
}
