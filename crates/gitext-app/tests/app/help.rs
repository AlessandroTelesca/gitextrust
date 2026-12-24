//! The Help menu and "Check for updates", which asks a server of the test on this computer.

use std::io::{Read, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use gitext_app::desktop::Desktop;
use gitext_app::{AppOptions, GitExtApp};

use crate::external::Fake;
use crate::support::*;

type App = Harness<'static, GitExtApp>;

/// The start page, with a desktop that only writes down what it was asked to open.
fn open(fake: &Fake) -> App {
    let mut h = harness(GitExtApp::with_options(AppOptions {
        desktop: Desktop::of(fake.clone()),
        ..options(None, None)
    }));
    h.run();
    h
}

fn help(h: &mut App, item: &str) {
    click(h, Role::Button, "Help");
    click(h, Role::MenuItem, item);
    h.run();
}

/// The addresses opened since the last call.
fn opened(fake: &Fake) -> Vec<String> {
    let launches = fake.take();
    launches.into_iter().flat_map(|l| l.1).collect()
}

#[test]
fn the_help_menu_opens_the_pages_and_says_whose_they_are() {
    let fake = Fake::with(&["xdg-open"]);
    let mut h = open(&fake);
    let manual = "https://git-extensions-documentation.readthedocs.org/en/main/";
    for (item, url) in [
        ("User manual", manual),
        (
            "Changelog",
            "https://github.com/AlessandroTelesca/gitextrust/commits",
        ),
        (
            "Translate Git Extensions",
            "https://github.com/gitextensions/gitextensions/wiki/Translations",
        ),
        (
            "Donate to Git Extensions",
            "https://opencollective.com/gitextensions",
        ),
        (
            "Report an issue",
            "https://github.com/AlessandroTelesca/gitextrust/issues",
        ),
    ] {
        help(&mut h, item);
        assert_eq!(opened(&fake), [url], "{item}");
    }
    click(&mut h, Role::Button, "Help");
    wait_for_label(&mut h, Role::MenuItem, "User manual");
    h.get_by_role_and_label(Role::MenuItem, "User manual")
        .hover();
    for _ in 0..60 {
        h.step();
    }
    wait_for_label(&mut h, Role::Label, "Git Extensions' online manual");
    // No check was made, and none is without a click.
    assert!(!has(&h, Role::Button, "OK"));
    assert!(opened(&fake).is_empty());
}

/// A server on this computer that gives every request the same answer, and keeps the requests.
/// With no answer it keeps the connection for a while and says nothing.
fn server(answer: Option<String>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let request = head(&stream);
            seen.lock().unwrap().push(request);
            let mut stream = stream;
            match &answer {
                Some(answer) => {
                    let _ = stream.write_all(answer.as_bytes());
                }
                None => std::thread::sleep(Duration::from_secs(2)),
            }
        }
    });
    (url, requests)
}

/// The request line and headers.
fn head(mut stream: &TcpStream) -> String {
    let mut request = Vec::new();
    let mut byte = [0];
    while !request.ends_with(b"\r\n\r\n") && matches!(stream.read(&mut byte), Ok(1)) {
        request.push(byte[0]);
    }
    String::from_utf8_lossy(&request).into_owned()
}

fn response(status: &str, body: &str) -> Option<String> {
    Some(format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
         connection: close\r\n\r\n{body}",
        body.len()
    ))
}

fn release(tag: &str) -> Option<String> {
    let page = format!("https://github.com/AlessandroTelesca/gitextrust/releases/tag/{tag}");
    response(
        "200 OK",
        &format!(r#"{{"tag_name":"{tag}","html_url":"{page}"}}"#),
    )
}

/// Check against a server that answers `answer`; returns what the window says.
fn check(h: &mut App, answer: Option<String>, expected: &str) -> Arc<Mutex<Vec<String>>> {
    let (url, requests) = server(answer);
    h.state_mut().set_update_api(&url);
    help(h, "Check for updates");
    wait_for(h, expected, |h| {
        h.query_all_by_role(Role::Label)
            .any(|n| n.value().is_some_and(|v| v.starts_with(expected)))
    });
    h.run();
    requests
}

fn close(h: &mut App) {
    click(h, Role::Button, "OK");
    h.run();
    assert!(!has(h, Role::Button, "OK"));
}

#[test]
fn a_newer_release_is_offered_as_a_page() {
    let fake = Fake::with(&["xdg-open"]);
    let mut h = open(&fake);
    let requests = check(&mut h, release("v99.0.0"), "There is a new version v99.0.0");
    let request = requests.lock().unwrap()[0].to_ascii_lowercase();
    let line = "get /repos/alessandrotelesca/gitextrust/releases/latest http/1.1";
    assert!(request.starts_with(line), "{request}");
    let agent = format!("user-agent: gitextrust/{}\r\n", env!("CARGO_PKG_VERSION"));
    assert!(request.contains(&agent), "{request}");
    assert!(!request.contains("authorization"), "{request}");
    assert!(opened(&fake).is_empty(), "only when asked");
    click(&mut h, Role::Button, "Open release page");
    h.run();
    assert_eq!(
        opened(&fake),
        ["https://github.com/AlessandroTelesca/gitextrust/releases/tag/v99.0.0"]
    );
    assert!(!has(&h, Role::Button, "OK"), "the window is gone");
}

#[test]
fn the_same_release_no_release_and_errors_are_said_in_plain_words() {
    let fake = Fake::with(&["xdg-open"]);
    let mut h = open(&fake);
    let same = format!("v{}", env!("CARGO_PKG_VERSION"));
    for (answer, expected) in [
        (release(&same), "No updates found."),
        (
            response("404 Not Found", r#"{"message":"Not Found"}"#),
            "No release has been published yet.",
        ),
        (
            response("500 Internal Server Error", ""),
            "GitHub answered with status 500.",
        ),
        (
            response("429 Too Many Requests", ""),
            "GitHub takes no more anonymous requests",
        ),
        (
            response("200 OK", "<html>"),
            "GitHub's answer could not be read.",
        ),
        // The connection ends without an answer.
        (Some(String::new()), "Could not ask GitHub:"),
    ] {
        check(&mut h, answer, expected);
        assert!(!has(&h, Role::Button, "Open release page"), "{expected}");
        close(&mut h);
    }
    assert!(opened(&fake).is_empty());
}

#[test]
fn a_check_can_be_cancelled() {
    let mut h = open(&Fake::default());
    let (url, requests) = server(None);
    h.state_mut().set_update_api(&url);
    // The spinner repaints all the time: single steps from here on.
    let ask = |h: &mut App| {
        click(h, Role::Button, "Help");
        click(h, Role::MenuItem, "Check for updates");
    };
    ask(&mut h);
    wait_for(&mut h, "the request", |_| {
        !requests.lock().unwrap().is_empty()
    });
    assert!(has(&h, Role::Label, "Searching for updates"));
    click(&mut h, Role::Button, "Cancel");
    h.run();
    assert!(!has(&h, Role::Label, "Searching for updates"));
    assert!(!has(&h, Role::Button, "OK"));
    // A second check, ended with Escape.
    ask(&mut h);
    wait_for_label(&mut h, Role::Button, "Cancel");
    h.key_press_modifiers(Modifiers::NONE, Key::Escape);
    h.run();
    assert!(!has(&h, Role::Button, "Cancel"));
}
