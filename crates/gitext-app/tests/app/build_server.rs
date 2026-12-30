//! Build server integration in the window, against a server of the test on this computer: the
//! settings page, the column of the list, the "Build Report" tab and the logins, which are with
//! git's credential helper of the test and nowhere else.

use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{Key, Modifiers, Role, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::desktop::Desktop;
use gitext_app::{AppOptions, GitExtApp};

use crate::external::Fake;
use crate::github::{
    Answer, App, PLANTED, Request, Server, Setup, assert_unsaved, assert_unseen, ok, refuse,
};
use crate::support::*;

const PAGE: &str = "Build server integration";
const ENABLE: &str = "Enable build server integration";

/// The server types and a field of their settings each.
const GITHUB: &str = "GitHub Actions";
const GITLAB: &str = "Gitlab";
const JENKINS: &str = "Jenkins";
const APPVEYOR: &str = "AppVeyor";
const AZURE: &str = "Azure DevOps and Team Foundation Server (since TFS2015)";
const TEAMCITY: &str = "TeamCity";

/// A repository, the configuration of the test and the app on it.
struct Fixture {
    setup: Setup,
    repo: PathBuf,
    fake: Fake,
}

impl Fixture {
    fn new(name: &str, helper: bool, token: Option<&str>) -> Self {
        Self {
            setup: Setup::new(&format!("{name}-conf"), helper, token),
            repo: make_fixture(name),
            fake: Fake::with(&["xdg-open"]),
        }
    }

    fn head(&self) -> String {
        run(&self.repo, &["rev-parse", "HEAD"])
    }

    fn options(&self) -> AppOptions {
        let global = self.setup.root.join("gitconfig");
        AppOptions {
            git_env: vec![("GIT_CONFIG_GLOBAL".into(), global.into())],
            desktop: Desktop::of(self.fake.clone()),
            ..options(Some(&self.setup.conf), Some(&self.repo))
        }
    }

    /// The app with the history read. A second of the watcher's pauses is `second` long.
    fn app(&self, api: Option<&str>, second: Duration) -> App {
        let mut app = GitExtApp::with_options(self.options());
        // Never the public services.
        app.set_build_server_api(api.unwrap_or("http://127.0.0.1:1"));
        app.set_build_server_second(second);
        let mut h = harness(app);
        h.set_size(Vec2::new(1200.0, 800.0));
        wait_until(&mut h, "the history to load", loaded);
        h.run();
        h
    }

    fn cleanup(self) {
        let _ = std::fs::remove_dir_all(&self.setup.root);
        let _ = std::fs::remove_dir_all(&self.repo);
    }
}

/// Pauses that no test waits out.
const NEVER: Duration = Duration::from_secs(3600);

/// The labels of the statuses in the list.
fn statuses(h: &Harness<'_, GitExtApp>) -> Vec<String> {
    h.query_all(egui_kittest::kittest::by())
        .filter_map(|n| n.accesskit_node().label())
        .filter(|l| l.starts_with("Build status: "))
        .collect()
}

/// Whether the line about the server is there, and says `part`.
fn said(h: &Harness<'_, GitExtApp>, part: &str) -> bool {
    label_containing(h, "Build status: ").is_some_and(|l| l.contains(part))
}

fn wait_for_status(h: &mut App, part: &str) {
    wait_for(h, part, |h| statuses(h).iter().any(|s| s.contains(part)));
}

/// One run of GitHub Actions; it was last changed `updated` minutes after ten.
fn github_run_at(sha: &str, status: &str, conclusion: &str, updated: u32) -> String {
    format!(
        r#"{{"total_count":1,"workflow_runs":[{{"id":7,"name":"CI","head_sha":"{sha}",
"status":"{status}","conclusion":"{conclusion}","run_number":12,
"html_url":"https://github.example/o/r/actions/runs/7",
"run_started_at":"2024-01-01T10:00:00Z","updated_at":"2024-01-01T10:{updated:02}:05Z"}}]}}"#
    )
}

fn github_run(sha: &str, status: &str, conclusion: &str) -> String {
    github_run_at(sha, status, conclusion, 1)
}

const NO_RUNS: &str = r#"{"total_count":0,"workflow_runs":[]}"#;

fn github_route(sha: String) -> impl Fn(&Request) -> Answer + Send + Sync + 'static {
    move |request| {
        if request.line.contains("status=completed") {
            ok(github_run(&sha, "completed", "success"))
        } else {
            ok(NO_RUNS)
        }
    }
}

const GITHUB_FIELDS: [(&str, &str); 2] = [
    ("GitHubActions.GitHubActionsOwner", "o"),
    ("GitHubActions.GitHubActionsRepository", "r"),
];

fn set_up(h: &mut App, kind: &str, fields: &[(&str, &str)]) {
    h.state_mut().set_up_build_server(kind, fields);
    h.step();
}

fn open_settings_page(h: &mut App) {
    press(h, Modifiers::COMMAND, Key::Comma);
    click(h, Role::Button, PAGE);
    h.run();
}

fn pick_type(h: &mut App, name: &str) {
    click(h, Role::ComboBox, "Build server type");
    h.run();
    click(h, Role::ListBoxOption, name);
    h.run();
}

#[test]
fn nothing_is_asked_until_it_is_switched_on_on_the_settings_page() {
    let fx = Fixture::new("builds-off", true, Some(PLANTED));
    let head = fx.head();
    let server = Server::new(move |request| {
        if request.line.starts_with("GET /job/tool/api/json") {
            ok(format!(
                r#"{{"lastBuild":{{"timestamp":1704103200000}},"builds":[{{"number":5,
"result":"SUCCESS","building":false,"duration":65000,"timestamp":1704103200000,
"url":"https://jenkins.example/job/tool/5/",
"actions":[{{"lastBuiltRevision":{{"SHA1":"{head}","branch":[]}}}}]}}]}}"#
            ))
        } else {
            refuse(404, "", "")
        }
    });
    // What the repository brought along: it fills in the page and nothing else.
    let tracked = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><dictionary>
<item><key><string>BuildServer.Type</string></key><value><string>Jenkins</string></value></item>
<item><key><string>BuildServer.EnableIntegration</string></key><value><string>true</string></value></item>
<item><key><string>BuildServer.Jenkins.BuildServerUrl</string></key><value><string>{}</string></value></item>
<item><key><string>BuildServer.Jenkins.ProjectName</string></key><value><string>tool</string></value></item>
</dictionary>"#,
        server.url
    );
    std::fs::write(fx.repo.join("GitExtensions.settings"), tracked).unwrap();

    let mut h = fx.app(None, NEVER);
    for _ in 0..10 {
        h.step();
    }
    assert!(!h.state().is_watching_builds());
    assert!(server.lines().is_empty());
    assert!(statuses(&h).is_empty());

    open_settings_page(&mut h);
    wait_for_label(&mut h, Role::TextInput, "Jenkins server URL");
    h.run();
    // The address of a file of the repository is never asked over plain http.
    let secure = server.url.replace("http://", "https://");
    assert_eq!(value_of(&h, "Jenkins server URL"), secure);
    assert_eq!(value_of(&h, "Project name"), "tool");
    assert!(!is_checked(&h, Role::CheckBox, ENABLE));
    click(&mut h, Role::Button, "OK");
    h.run();
    assert!(!h.state().is_watching_builds());
    assert!(server.lines().is_empty());
    assert_eq!(fx.setup.helper_log("get"), "");

    open_settings_page(&mut h);
    wait_for_label(&mut h, Role::TextInput, "Jenkins server URL");
    h.run();
    replace_text(&mut h, "Jenkins server URL", &server.url);
    click(&mut h, Role::CheckBox, ENABLE);
    click(&mut h, Role::CheckBox, "Show build result page");
    click(&mut h, Role::Button, "OK");
    wait_for_status(&mut h, "#5 01:05");
    assert!(h.state().is_watching_builds());
    assert_eq!(h.state().commits_with_builds(), 1);
    // A guest asked: the helpers were not.
    assert_eq!(fx.setup.helper_log("get"), "");

    // The report of the selected commit, and its page in the browser.
    row(&h, "After the merge").click();
    h.run();
    click(&mut h, Role::Tab, "Build Report");
    wait_for_label(&mut h, Role::Label, "✔ Success");
    wait_for_label(&mut h, Role::Label, "Duration: 01:05");
    assert!(fx.fake.take().is_empty());
    click(&mut h, Role::Link, "Open report");
    let opened: Vec<String> = fx.fake.take().into_iter().flat_map(|l| l.1).collect();
    assert_eq!(opened, ["https://jenkins.example/job/tool/5/"]);
    // Another commit has no build and no report.
    row(&h, "Initial commit").click();
    h.run();
    assert!(!has(&h, Role::Tab, "Build Report"));
    assert!(!has(&h, Role::Link, "Open report"));

    // The status in the list opens the page too, and the menu of the commit has the entry.
    let status = statuses(&h).remove(0);
    click(&mut h, Role::Link, &status);
    assert_eq!(fx.fake.take().len(), 1);
    pick_from_menu(
        &mut h,
        Role::ListItem,
        "After the merge",
        "Open build report",
    );
    assert_eq!(fx.fake.take().len(), 1);

    // Off again: the column goes, and nothing more is asked.
    open_settings_page(&mut h);
    wait_for_label(&mut h, Role::CheckBox, ENABLE);
    click(&mut h, Role::CheckBox, ENABLE);
    click(&mut h, Role::Button, "OK");
    h.run();
    assert!(!h.state().is_watching_builds());
    assert!(statuses(&h).is_empty());
    assert_eq!(h.state().commits_with_builds(), 0);
    fx.cleanup();
}

/// One route for all the servers: each build is of the head commit.
fn every_server(sha: String) -> impl Fn(&Request) -> Answer + Send + Sync + 'static {
    move |request| {
        let line = request.line.as_str();
        if line.starts_with("GET /repos/o/r/actions/runs") {
            return github_route(sha.clone())(request);
        }
        if line.starts_with("GET /api/v4/projects/1/pipelines") {
            return ok(if line.contains("scope=finished") {
                format!(
                    r#"[{{"id":3,"sha":"{sha}","status":"failed",
"web_url":"https://gitlab.example/p/-/pipelines/3","created_at":"2024-01-01T10:00:00Z",
"updated_at":"2024-01-01T10:02:00Z"}}]"#
                )
            } else {
                "[]".to_owned()
            });
        }
        if line.starts_with("GET /api/projects/a/p/history") {
            return ok(format!(
                r#"{{"project":{{"repositoryName":"a/p","repositoryType":"gitHub"}},
"builds":[{{"buildId":4,"version":"1.0.4","status":"success","commitId":"{sha}",
"started":"2024-01-01T10:00:00Z","updated":"2024-01-01T10:03:00Z"}}]}}"#
            ));
        }
        if line.starts_with("GET /org/_apis/build/definitions") {
            return ok(r#"{"value":[{"id":1,"name":"CI"}]}"#);
        }
        if line.starts_with("GET /org/_apis/build/builds") {
            return ok(if line.contains("statusFilter=completed") {
                format!(
                    r#"{{"value":[{{"buildNumber":"20240101.1","sourceVersion":"{sha}",
"status":"completed","result":"partiallySucceeded","startTime":"2024-01-01T10:00:00Z",
"finishTime":"2024-01-01T10:04:00Z","definition":{{"name":"CI"}},
"_links":{{"web":{{"href":"https://azure.example/_build?buildId=1"}}}}}}]}}"#
                )
            } else {
                r#"{"value":[]}"#.to_owned()
            });
        }
        let xml = |body: String| Answer {
            status: 200,
            headers: "content-type: application/xml\r\n",
            body,
        };
        if line == "GET /guestAuth/app/rest/projects/p" {
            return xml(
                r#"<project><buildTypes><buildType id="B"/></buildTypes></project>"#.into(),
            );
        }
        if line.starts_with("GET /guestAuth/app/rest/buildTypes/id:B/builds/") {
            return xml(if line.contains("running:False") {
                r#"<builds><build id="8"/></builds>"#.into()
            } else {
                "<builds/>".into()
            });
        }
        if line == "GET /guestAuth/app/rest/builds/id:8" {
            return xml(format!(
                r#"<build id="8" status="FAILURE" webUrl="https://teamcity.example/8">
<statusText>Exit code 1</statusText><revisions><revision version="{sha}"/></revisions></build>"#
            ));
        }
        refuse(404, "", "")
    }
}

/// A server type, its fields and what its status says.
type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a str);

#[test]
fn every_server_shows_the_status_of_its_build() {
    let fx = Fixture::new("builds-every", false, None);
    let server = Server::new(every_server(fx.head()));
    let url = server.url.clone();
    let project = format!("{url}/org");
    let mut h = fx.app(Some(&url), NEVER);
    let servers: [Case; 5] = [
        (GITHUB, &GITHUB_FIELDS, "CI #12 (success)"),
        (
            GITLAB,
            &[("Gitlab.InstanceUrl", &url), ("Gitlab.ProjectId", "1")],
            "Failure",
        ),
        (
            APPVEYOR,
            &[
                ("AppVeyor.AppVeyorAccountName", "a"),
                ("AppVeyor.AppVeyorProjectName", "p"),
            ],
            "Success\n03:00\n1.0.4",
        ),
        (AZURE, &[("AzureDevOps.ProjectUrl", &project)], "20240101.1"),
        (
            TEAMCITY,
            &[
                ("TeamCity.BuildServerUrl", &url),
                ("TeamCity.ProjectName", "p"),
            ],
            "Exit code 1",
        ),
    ];
    for (kind, fields, text) in servers {
        set_up(&mut h, kind, fields);
        wait_for(&mut h, kind, |h| {
            statuses(h).iter().any(|s| s.contains(text))
        });
        assert_eq!(h.state().commits_with_builds(), 1, "{kind}");
    }
    fx.cleanup();
}

#[test]
fn a_running_build_is_followed_until_it_is_finished() {
    let fx = Fixture::new("builds-running", false, None);
    let done = Arc::new(AtomicBool::new(false));
    let head = fx.head();
    let now_done = Arc::clone(&done);
    let server = Server::new(move |request| {
        let done = now_done.load(Ordering::SeqCst);
        ok(match (request.line.contains("status=in_progress"), done) {
            (true, false) => github_run(&head, "in_progress", ""),
            (false, true) => github_run_at(&head, "completed", "failure", 2),
            _ => NO_RUNS.to_owned(),
        })
    });
    // Ten "seconds" between questions while builds run are 50 ms.
    let mut h = fx.app(Some(&server.url), Duration::from_millis(5));
    set_up(&mut h, GITHUB, &GITHUB_FIELDS);
    wait_for_status(&mut h, "(in_progress)");
    done.store(true, Ordering::SeqCst);
    wait_for_status(&mut h, "(failure)");
    let asked = server.lines();
    // The finished builds are asked for again with a date once something had run.
    assert!(
        asked
            .iter()
            .any(|l| l.contains("status=completed&created=")),
        "{asked:?}"
    );
    fx.cleanup();
}

#[test]
fn a_refused_server_asks_for_a_login_once_and_only_the_helper_keeps_it() {
    let fx = Fixture::new("builds-login", true, None);
    let head = fx.head();
    let server = Server::new(move |request| {
        if request.authorization != format!("Bearer {PLANTED}") {
            return refuse(401, "", r#"{"message":"Bad credentials"}"#);
        }
        github_route(head.clone())(request)
    });
    let mut h = fx.app(Some(&server.url), NEVER);
    set_up(&mut h, GITHUB, &GITHUB_FIELDS);
    wait_for_label(&mut h, Role::PasswordInput, "Bearer token:");
    h.run();
    // The helper was asked first, about a place of this server's own.
    let asked = fx.setup.helper_log("get");
    assert!(asked.contains(".gitext-build.invalid"), "{asked}");
    assert!(asked.contains("path=o/r"), "{asked}");
    assert!(!asked.contains("host=github.com"), "{asked}");
    // Closed: it does not come back by itself; the line in the list has the way to it.
    click(&mut h, Role::Button, "Cancel");
    for _ in 0..10 {
        h.step();
    }
    assert!(!has(&h, Role::PasswordInput, "Bearer token:"));
    label_with(&mut h, "Build status: the server refused the login");
    click(&mut h, Role::Button, "Credentials...");
    wait_for_label(&mut h, Role::PasswordInput, "Bearer token:");
    h.run();
    h.get_by_role_and_label(Role::PasswordInput, "Bearer token:")
        .click();
    h.step();
    h.get_by_role_and_label(Role::PasswordInput, "Bearer token:")
        .type_text(PLANTED);
    h.run();
    assert_unseen(&h, PLANTED);
    click(&mut h, Role::Button, "OK");
    wait_for_status(&mut h, "CI #12 (success)");
    wait_for(&mut h, "the helper to get the token", |_| {
        fx.setup.helper_log("store").contains(PLANTED)
    });
    assert!(
        fx.setup
            .helper_log("store")
            .contains("username=gitext-token")
    );
    assert_unseen(&h, PLANTED);
    assert!(!has(&h, Role::Button, "Credentials..."));
    drop(h);
    assert_unsaved(&fx.setup.root, PLANTED);
    assert_unsaved(&fx.repo, PLANTED);
    assert_unsaved(test_home(), PLANTED);
    fx.cleanup();
}

#[test]
fn a_typed_token_of_the_settings_page_goes_to_the_helper_alone() {
    let fx = Fixture::new("builds-token", true, None);
    let server = Server::new(github_route(fx.head()));
    let mut h = fx.app(Some(&server.url), NEVER);
    open_settings_page(&mut h);
    wait_for_label(&mut h, Role::ComboBox, "Build server type");
    pick_type(&mut h, GITHUB);
    replace_text(&mut h, "Owner", "o");
    replace_text(&mut h, "Repository", "r");
    h.get_by_role_and_label(Role::PasswordInput, "API Token")
        .click();
    h.step();
    h.get_by_role_and_label(Role::PasswordInput, "API Token")
        .type_text(PLANTED);
    h.run();
    assert_unseen(&h, PLANTED);
    click(&mut h, Role::CheckBox, ENABLE);
    click(&mut h, Role::Button, "OK");
    wait_for_status(&mut h, "CI #12 (success)");
    wait_for(&mut h, "the helper to get the token", |_| {
        fx.setup.helper_log("store").contains(PLANTED)
    });
    assert_eq!(
        server.request(&server.lines()[0]).authorization,
        format!("Bearer {PLANTED}")
    );
    assert_unseen(&h, PLANTED);
    drop(h);
    assert_unsaved(&fx.setup.root, PLANTED);
    assert_unsaved(&fx.repo, PLANTED);
    assert_unsaved(test_home(), PLANTED);
    fx.cleanup();
}

#[test]
fn a_server_that_fails_is_said_once_and_quietly() {
    let fx = Fixture::new("builds-errors", false, None);
    let mode = Arc::new(Mutex::new((404, "no")));
    let answers = Arc::clone(&mode);
    let server = Server::new(move |_| {
        let (status, body) = *answers.lock().unwrap();
        refuse(status, "", body)
    });
    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    };
    let mut h = fx.app(Some(&server.url), Duration::from_millis(2));
    for (status, body, part) in [(404, "no", "404"), (200, "{\"x", "could not be read")] {
        *mode.lock().unwrap() = (status, body);
        set_up(&mut h, GITHUB, &GITHUB_FIELDS);
        wait_for(&mut h, part, |h| said(h, part));
        // No box, no dialog.
        assert!(!has(&h, Role::Button, "OK"), "{status}");
        // One compact line in the corner: the commits stay readable.
        h.step();
        let p = gitext_ui::theme::palette();
        let boxes: Vec<egui::Rect> = painted(&h)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(r) if r.fill == p.tooltip_bg => Some(r.rect),
                _ => None,
            })
            .collect();
        assert!(!boxes.is_empty(), "{status}: no line");
        assert!(boxes.iter().all(|r| r.height() <= 30.0), "{boxes:?}");
        assert_eq!(h.state().commits_with_builds(), 0);
    }
    // Asked again after longer and longer pauses, and closed it stays closed.
    let before = server.lines().len();
    wait_for(&mut h, "another question", |_| {
        server.lines().len() > before
    });
    click(&mut h, Role::Button, "Hide the build server message");
    let before = server.lines().len();
    wait_for(&mut h, "one more question", |_| {
        server.lines().len() > before
    });
    h.step();
    assert!(!said(&h, "could not be read"));

    set_up(
        &mut h,
        GITLAB,
        &[("Gitlab.InstanceUrl", &closed), ("Gitlab.ProjectId", "1")],
    );
    wait_for(&mut h, "offline", |h| said(h, ""));
    assert!(!has(&h, Role::Button, "OK"));
    assert_unseen(&h, PLANTED);
    fx.cleanup();
}

#[test]
fn another_repository_drops_what_the_server_says_late() {
    let fx = Fixture::new("builds-switch", false, None);
    let other = make_commit_repo("builds-switch-other");
    let answer = Arc::new(AtomicBool::new(false));
    let wait = Arc::clone(&answer);
    let route = github_route(fx.head());
    let server = Server::new(move |request| {
        while !wait.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        route(request)
    });
    let mut h = fx.app(Some(&server.url), NEVER);
    set_up(&mut h, GITHUB, &GITHUB_FIELDS);
    wait_for(&mut h, "the question", |_| !server.lines().is_empty());
    press(&mut h, Modifiers::COMMAND, Key::O);
    replace_text(&mut h, "Directory:", other.to_str().unwrap());
    press(&mut h, Modifiers::NONE, Key::Enter);
    wait_until(&mut h, "the other history", |app| {
        loaded(app) && app.repo().is_some_and(|r| r.info.root() == other)
    });
    answer.store(true, Ordering::SeqCst);
    for _ in 0..40 {
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!h.state().is_watching_builds());
    assert_eq!(h.state().commits_with_builds(), 0);
    assert!(statuses(&h).is_empty());
    let _ = std::fs::remove_dir_all(&other);
    fx.cleanup();
}

#[test]
fn the_page_and_the_report_fit_the_smallest_window() {
    let fx = Fixture::new("builds-small", false, None);
    let server = Server::new(github_route(fx.head()));
    let mut h = fx.app(Some(&server.url), NEVER);
    set_up(&mut h, GITHUB, &GITHUB_FIELDS);
    wait_for_status(&mut h, "CI #12");
    h.set_size(Vec2::new(480.0, 320.0));
    h.run();
    press(&mut h, Modifiers::COMMAND, Key::Comma);
    wait_for_label(&mut h, Role::Button, "Apply");
    // The tree may be scrolled: the page is what matters here.
    click(&mut h, Role::Button, PAGE);
    h.run();
    for kind in [GITHUB, GITLAB, JENKINS, APPVEYOR, AZURE, TEAMCITY] {
        pick_type(&mut h, kind);
        for label in ["OK", "Cancel", "Apply"] {
            let bounds = h
                .get_by_role_and_label(Role::Button, label)
                .accesskit_node()
                .bounding_box()
                .unwrap();
            assert!(
                bounds.x0 >= 0.0 && bounds.x1 <= 480.0 && bounds.y1 <= 320.0,
                "{kind} {label}: {bounds:?}"
            );
        }
    }
    fx.cleanup();
}

#[test]
fn the_page_takes_suggestions_and_looks_fields_up_on_the_server() {
    let fx = Fixture::new("builds-lookups", false, None);
    run(
        &fx.repo,
        &[
            "remote",
            "add",
            "origin",
            "ssh://git@github.com/octo/tool.git",
        ],
    );
    run(
        &fx.repo,
        &[
            "remote",
            "add",
            "mirror",
            "https://lab.example/group/tool.git",
        ],
    );
    let server = Server::new(|request| {
        let line = request.line.as_str();
        let xml = |body: &str| Answer {
            status: 200,
            headers: "content-type: application/xml\r\n",
            body: body.to_owned(),
        };
        match line {
            "GET /api/v4/projects/group%2Ftool" => ok(r#"{"id":4711}"#),
            "GET /org/project/_apis/build/builds/5?api-version=2.0" => {
                ok(r#"{"definition":{"name":"Nightly"}}"#)
            }
            "GET /guestAuth/app/rest/projects" => {
                xml(r#"<projects><project id="_Root" name="Root"/>
<project id="ProjectA" name="Project A" parentProjectId="_Root"/></projects>"#)
            }
            "GET /guestAuth/app/rest/projects/_Root" => {
                xml(r#"<project id="_Root"><buildTypes/></project>"#)
            }
            "GET /guestAuth/app/rest/projects/ProjectA" => {
                xml(r#"<project id="ProjectA"><buildTypes>
<buildType id="BuildA" name="Build A" projectId="ProjectA"/></buildTypes></project>"#)
            }
            "GET /guestAuth/app/rest/buildTypes/id:BuildB" => {
                xml(r#"<buildType id="BuildB" projectId="ProjectB"/>"#)
            }
            _ => refuse(404, "", ""),
        }
    });
    let mut h = fx.app(None, NEVER);
    h.set_size(Vec2::new(923.0, 800.0));
    open_settings_page(&mut h);
    // GitHub's remote is suggested; nobody is asked.
    label_with(
        &mut h,
        "The remote \"origin\" points to GitHub Actions (octo, tool).",
    );
    click(&mut h, Role::Button, "Use it");
    h.run();
    assert_eq!(value_of(&h, "Owner"), "octo");
    assert_eq!(value_of(&h, "Repository"), "tool");
    assert!(server.lines().is_empty());

    pick_type(&mut h, GITLAB);
    assert_eq!(value_of(&h, "Instance URL"), "https://lab.example");
    replace_text(&mut h, "Instance URL", &server.url);
    click(&mut h, Role::Button, "Get Project ID from server");
    wait_for(&mut h, "the project", |h| {
        value_of(h, "Project ID") == "4711"
    });

    pick_type(&mut h, AZURE);
    let build = format!("{}/org/project/_build/results?buildId=5", server.url);
    replace_text(&mut h, "Build result URL", &build);
    let extract = "Extract data from a build result url";
    click(&mut h, Role::Button, extract);
    // Without a token only the address is taken.
    label_with(&mut h, "without API token");
    assert_eq!(
        value_of(&h, "Project Url"),
        format!("{}/org/project", server.url)
    );
    let asked = server.lines().len();
    h.get_by_role_and_label(Role::PasswordInput, "Rest Api Token")
        .click();
    h.step();
    h.get_by_role_and_label(Role::PasswordInput, "Rest Api Token")
        .type_text(PLANTED);
    h.run();
    h.get_by_role_and_label(Role::Button, extract)
        .click_accesskit();
    wait_for(&mut h, "the definition", |h| {
        value_of(h, "Build definition name") == "Nightly"
    });
    assert_eq!(server.lines().len(), asked + 1);
    assert_unseen(&h, PLANTED);

    pick_type(&mut h, TEAMCITY);
    replace_text(&mut h, "TeamCity server URL", &server.url);
    let by_url = "https://teamcity.example/viewType.html?buildTypeId=BuildB";
    replace_text(&mut h, "Build result URL", by_url);
    h.get_by_role_and_label(Role::Button, "Extract the data from the build url")
        .click_accesskit();
    wait_for(&mut h, "the build of the url", |h| {
        value_of(h, "Build Id Filter") == "BuildB"
    });
    assert_eq!(value_of(&h, "Project name"), "ProjectB");

    h.get_by_role_and_label(Role::Button, "Choose the build...")
        .click_accesskit();
    click(&mut h, Role::Button, "▶ Project A");
    wait_for_label(&mut h, Role::Button, "Build A (BuildA)");
    click(&mut h, Role::Button, "Build A (BuildA)");
    h.run();
    // The settings dialog below is greyed: its "OK" is not the one.
    h.query_all_by_role_and_label(Role::Button, "OK")
        .find(|n| !n.accesskit_node().is_disabled())
        .expect("the chooser's OK")
        .click();
    h.run();
    assert_eq!(value_of(&h, "Project name"), "ProjectA");
    assert_eq!(value_of(&h, "Build Id Filter"), "BuildA");
    // Cancelled, nothing of it is kept, and no server was ever switched on.
    click(&mut h, Role::Button, "Cancel");
    h.run();
    assert!(!h.state().is_watching_builds());
    assert_unsaved(&fx.setup.root, PLANTED);
    fx.cleanup();
}

#[test]
fn the_view_menu_hides_the_parts_of_the_column() {
    let fx = Fixture::new("builds-view", false, None);
    let server = Server::new(github_route(fx.head()));
    let mut h = fx.app(Some(&server.url), NEVER);
    set_up(&mut h, GITHUB, &GITHUB_FIELDS);
    wait_for_status(&mut h, "CI #12");
    for item in ["Show build status icon", "Show build status text"] {
        click(&mut h, Role::Button, "View");
        click(&mut h, Role::CheckBox, item);
        h.run();
    }
    assert!(statuses(&h).is_empty());
    click(&mut h, Role::Button, "View");
    click(&mut h, Role::CheckBox, "Show build status icon");
    h.run();
    assert_eq!(statuses(&h).len(), 1);
    fx.cleanup();
}
