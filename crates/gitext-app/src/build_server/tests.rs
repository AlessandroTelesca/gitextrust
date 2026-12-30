//! The adapters against a server of their own on this computer, with GE's sample data
//! (`tests/plugins/UnitTests/BuildServerIntegration`).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use serde_json::json;

use super::adapters::{self, Adapter, Names, Setup, teamcity};
use super::client::{Fail, Login};
use super::model::{BuildInfo, BuildStatus, commit};
use super::settings::{self, BuildSettings, ServerKind};
use crate::http::Cancel;

const SECRET: &str = "sec-7f3a";

struct Answer {
    status: u16,
    headers: String,
    body: String,
}

impl Answer {
    fn json(value: serde_json::Value) -> Self {
        Self::of(200, "content-type: application/json\r\n", value.to_string())
    }

    fn of(status: u16, headers: &str, body: impl Into<String>) -> Self {
        Self {
            status,
            headers: headers.to_owned(),
            body: body.into(),
        }
    }

    fn refuse(status: u16) -> Self {
        Self::of(status, "", "no")
    }
}

/// A server that answers each request line with what `route` says; the lines and the heads of
/// the requests are kept.
struct Server {
    url: String,
    seen: Arc<Mutex<Vec<(String, String)>>>,
}

impl Server {
    fn new(mut route: impl FnMut(&str) -> Answer + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let line = head.lines().next().unwrap_or_default();
                let line = line.trim_end_matches(" HTTP/1.1").to_owned();
                let answer = route(&line);
                log.lock().unwrap().push((line, head));
                let _ = write!(
                    stream,
                    "HTTP/1.1 {} X\r\n{}content-length: {}\r\nconnection: close\r\n\r\n{}",
                    answer.status,
                    answer.headers,
                    answer.body.len(),
                    answer.body
                );
            }
        });
        Self { url, seen }
    }

    fn lines(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .map(|s| s.0.clone())
            .collect()
    }

    fn heads(&self) -> String {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .map(|s| s.1.as_str())
            .collect()
    }
}

fn settings_of(kind: ServerKind, values: &[(&'static str, &str)]) -> BuildSettings {
    let mut settings = BuildSettings::default();
    settings.kind = Some(kind);
    settings.enabled = true;
    for (key, value) in values {
        settings.set(key, *value);
    }
    settings
}

fn adapter(
    settings: &BuildSettings,
    address: &str,
    login: &Login,
) -> Result<Box<dyn Adapter>, Fail> {
    let names = Names {
        folder: "repo".to_owned(),
        ..Default::default()
    };
    let cancel = Cancel::default();
    adapters::build(
        settings.kind.expect("a kind"),
        &Setup {
            settings,
            address,
            login,
            cancel: &cancel,
            names: &names,
        },
    )
}

fn running(adapter: &mut dyn Adapter) -> (bool, Vec<BuildInfo>) {
    let mut builds = Vec::new();
    let running = adapter.running(&mut |b| builds.push(b)).expect("an answer");
    (running, builds)
}

fn finished(adapter: &mut dyn Adapter, since: Option<i64>) -> Vec<BuildInfo> {
    let mut builds = Vec::new();
    adapter
        .finished(since, &mut |b| builds.push(b))
        .expect("an answer");
    builds
}

// --- GitLab ----------------------------------------------------------------------------------

/// `GitlabAdapterTestData`.
const SHAS: [&str; 7] = [
    "ea6e12b9fbf6da0a558f62e1dc6eaf9d52c22f74",
    "0ecc29cbb3ceaa4d12411ceadae9c500e93c9255",
    "4ed8079785c070fdaf273771511901e4746c7164",
    "afe7fd31ae5156f1aff74874693c0fec7b8cd50a",
    "df0b59d03b11ee5d70c0db11bfcf99fc862df56f",
    "2b2fb529ba9f24646e5a3a6daf1c42a27940ac26",
    "cd4090d807d75f165a3cf0000a1773422fdf56ca",
];

fn pipeline(id: usize) -> serde_json::Value {
    json!({"id": id, "sha": SHAS[id - 1]})
}

/// The seventh pipeline, running and then finished.
fn seventh(status: &str, updated: &str) -> serde_json::Value {
    json!({
        "id": 7, "sha": SHAS[6], "status": status,
        "created_at": "2023-07-16T13:00:00Z", "updated_at": updated,
        "web_url": "https://gitlab.example.com/p/-/pipelines/7",
    })
}

fn page(items: Vec<serde_json::Value>, headers: &str) -> Answer {
    Answer::of(200, headers, serde_json::Value::from(items).to_string())
}

fn gitlab(server: &Server, pages: &str) -> Box<dyn Adapter> {
    let settings = settings_of(
        ServerKind::GitLab,
        &[
            (settings::GITLAB_PROJECT, "12"),
            (settings::GITLAB_PAGES, pages),
        ],
    );
    let login = Login::Token(SECRET.to_owned());
    adapter(&settings, &server.url, &login).expect("an adapter")
}

fn ids(builds: &[BuildInfo]) -> Vec<&str> {
    builds.iter().map(|b| b.id.as_str()).collect()
}

#[test]
fn gitlab_loads_an_empty_list_and_one_pipeline() {
    let server = Server::new(|_| page(vec![], "x-total-pages: 1\r\n"));
    assert!(finished(gitlab(&server, "").as_mut(), None).is_empty());
    assert_eq!(
        server.lines(),
        ["GET /api/v4/projects/12/pipelines?scope=finished&page=1&per_page=100"]
    );
    assert!(
        server
            .heads()
            .to_lowercase()
            .contains(&format!("private-token: {SECRET}"))
    );

    let server = Server::new(|_| page(vec![pipeline(1)], "x-total-pages: 1\r\n"));
    let builds = finished(gitlab(&server, "").as_mut(), None);
    assert_eq!(
        builds,
        [BuildInfo {
            id: "1".to_owned(),
            duration: None,
            commits: vec![commit(SHAS[0])],
            ..Default::default()
        }]
    );
}

#[test]
fn gitlab_loads_two_pages_and_passes_no_pipeline_twice() {
    for (first, expected) in [([6, 5, 4], 6), ([5, 4, 3], 5)] {
        let server = Server::new(move |line| {
            let ids = if line.contains("&page=1&") {
                first
            } else {
                [3, 2, 1]
            };
            page(ids.map(pipeline).to_vec(), "x-total-pages: 2\r\n")
        });
        let builds = finished(gitlab(&server, "").as_mut(), None);
        assert_eq!(builds.len(), expected);
        assert_eq!(server.lines().len(), 2);
    }
}

#[test]
fn gitlab_keeps_to_the_limit_of_pages() {
    for (total, limit, requests) in [
        (true, "", 3),
        (true, "2", 2),
        (false, "", 3),
        (false, "2", 2),
    ] {
        let server = Server::new(move |line| {
            let at: usize = line
                .split("&page=")
                .nth(1)
                .and_then(|p| p.split('&').next())
                .and_then(|p| p.parse().ok())
                .unwrap();
            let headers = if total {
                "x-total-pages: 3\r\n".to_owned()
            } else if at < 3 {
                format!("x-next-page: {}\r\n", at + 1)
            } else {
                "x-next-page: \r\n".to_owned()
            };
            page(vec![pipeline(at)], &headers)
        });
        finished(gitlab(&server, limit).as_mut(), None);
        assert_eq!(server.lines().len(), requests, "{total} {limit}");
    }
}

#[test]
fn gitlab_passes_on_what_changed_between_finished_and_running() {
    let calls = Arc::new(Mutex::new(0));
    let server = Server::new(move |line| {
        let mut calls = calls.lock().unwrap();
        *calls += 1;
        let items = if line.contains("scope=running") {
            vec![seventh("running", "2023-07-16T13:01:00Z")]
        } else if *calls == 1 {
            vec![pipeline(1)]
        } else {
            vec![pipeline(1), seventh("success", "2023-07-16T13:01:30Z")]
        };
        page(items, "")
    });
    let mut adapter = gitlab(&server, "");
    assert_eq!(ids(&finished(adapter.as_mut(), None)), ["1"]);
    let (is_running, builds) = running(adapter.as_mut());
    assert!(is_running);
    assert_eq!(builds[0].status, BuildStatus::InProgress);
    assert_eq!(builds[0].duration, Some(60_000));
    let builds = finished(adapter.as_mut(), Some(1_689_512_400_000));
    assert_eq!(ids(&builds), ["7"]);
    assert_eq!(builds[0].status, BuildStatus::Success);
    assert_eq!(builds[0].duration, Some(90_000));
    assert!(server.lines()[2].contains("?updated_after=2023-07-16T13%3A00%3A00Z&scope=finished"));
}

#[test]
fn gitlab_needs_a_whole_address() {
    for address in ["", "   ", "gitlab.example.com", "../relative/path"] {
        let settings = settings_of(ServerKind::GitLab, &[]);
        assert!(
            adapter(&settings, address, &Login::Guest).is_err(),
            "{address:?}"
        );
    }
}

#[test]
fn gitlab_project_id_is_asked_by_name() {
    let server = Server::new(|_| Answer::json(json!({"id": 4711})));
    let cancel = Cancel::default();
    let id = adapters::project_id(&server.url, &Login::Guest, &cancel, "group/sub/name");
    assert_eq!(id, Ok(4711));
    assert_eq!(server.lines(), ["GET /api/v4/projects/group%2Fsub%2Fname"]);
}

// --- Azure DevOps ----------------------------------------------------------------------------

fn azure_build(number: &str, sha: &str, start: Option<&str>, status: &str) -> serde_json::Value {
    let mut build = json!({
        "buildNumber": number, "sourceVersion": sha, "status": status,
        "definition": {"name": "CI"},
        "_links": {"web": {"href": format!("https://dev.example/_build?buildId={number}")}},
    });
    if let Some(start) = start {
        build["startTime"] = start.into();
    }
    if status == "completed" {
        build["result"] = "succeeded".into();
        build["finishTime"] = "2024-01-01T10:05:00Z".into();
    }
    build
}

fn azure(server: &Server, filter: &str) -> Box<dyn Adapter> {
    let url = format!("{}/org/project", server.url);
    let settings = settings_of(
        ServerKind::AzureDevOps,
        &[
            (settings::AZURE_URL, &url),
            (settings::AZURE_DEFINITION, filter),
        ],
    );
    let login = Login::Token(SECRET.to_owned());
    adapter(&settings, &url, &login).expect("an adapter")
}

/// `AzureDevOpsAdapterTests`: one running build for a commit, the one that started first.
#[test]
fn azure_takes_one_running_build_for_each_commit() {
    let server = Server::new(|line| {
        if line.contains("/definitions") {
            return Answer::json(json!({"value": [{"id": 3, "name": "CI"}]}));
        }
        Answer::json(json!({"value": [
            azure_build("waits", SHAS[0], None, "notStarted"),
            azure_build("later", SHAS[0], Some("2010-01-03T00:00:00Z"), "inProgress"),
            azure_build("first", SHAS[0], Some("2010-01-01T00:00:00Z"), "inProgress"),
            azure_build("other", SHAS[1], None, "notStarted"),
        ]}))
    });
    let (is_running, builds) = running(azure(&server, "").as_mut());
    assert!(is_running);
    assert_eq!(ids(&builds), ["first", "other"]);
    assert!(builds.iter().all(|b| b.status == BuildStatus::InProgress));
    // A token is the password of a user without a name.
    let basic = super::client::basic("", SECRET);
    assert!(server.heads().contains(&basic));
}

#[test]
fn azure_finds_definitions_by_expression_and_follows_continuations() {
    let server = Server::new(|line| {
        if line.contains("/definitions") && line.contains("&name=") {
            Answer::json(json!({"value": []}))
        } else if line.contains("/definitions") {
            Answer::json(
                json!({"value": [{"id": 1, "name": "nightly"}, {"id": 2, "name": "CI-9"}]}),
            )
        } else if line.contains("continuationToken=next") {
            Answer::json(json!({"value": [
                azure_build("2", SHAS[1], Some("2024-01-01T10:00:00Z"), "completed"),
            ]}))
        } else {
            Answer::of(
                200,
                "x-ms-continuationtoken: next\r\n",
                json!({"value": [
                    azure_build("1", SHAS[0], Some("2024-01-01T10:00:00Z"), "completed"),
                ]})
                .to_string(),
            )
        }
    });
    let mut adapter = azure(&server, r"CI-\d");
    // GE leaves out its first question for finished builds.
    assert!(finished(adapter.as_mut(), Some(0)).is_empty());
    assert!(server.lines().is_empty());
    let builds = finished(adapter.as_mut(), None);
    assert_eq!(ids(&builds), ["1", "2"]);
    assert_eq!(builds[0].status, BuildStatus::Success);
    assert_eq!(builds[0].description, "05:00 1");
    assert_eq!(builds[0].tooltip.as_deref(), Some("1 ✔ - 05:00 [CI]"));
    let lines = server.lines();
    assert!(
        lines[2].contains("&definitions=2&statusFilter=completed"),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .all(|l| l.starts_with("GET /org/project/_apis/"))
    );
}

#[test]
fn azure_reads_the_definition_of_a_build_and_a_login_page_is_a_refusal() {
    let server = Server::new(|_| Answer::json(json!({"definition": {"name": "CI"}})));
    let cancel = Cancel::default();
    let name = adapters::definition_of_build(&server.url, &Login::Guest, &cancel, 5);
    assert_eq!(name.as_deref(), Ok("CI"));
    assert_eq!(
        server.lines(),
        ["GET /_apis/build/builds/5?api-version=2.0"]
    );
    for answer in [
        (203, ""),
        (200, "content-type: text/html; charset=utf-8\r\n"),
    ] {
        let server = Server::new(move |_| Answer::of(answer.0, answer.1, "<html/>"));
        let name = adapters::definition_of_build(&server.url, &Login::Guest, &cancel, 5);
        assert!(matches!(name, Err(Fail::Unauthorized(_))), "{name:?}");
    }
}

// --- TeamCity --------------------------------------------------------------------------------

fn xml(body: &str) -> Answer {
    Answer::of(200, "content-type: application/xml\r\n", body)
}

/// The sample of GE's build chooser test, and a build.
fn teamcity_route(line: &str) -> Answer {
    let path = line.trim_start_matches("GET /guestAuth/app/rest/");
    let path = path.trim_start_matches("GET /httpAuth/app/rest/");
    match path {
        "projects" => xml(r#"<projects>
            <project id="_Root" name="Root" />
            <project id="ProjectA" name="Project A" parentProjectId="_Root" />
            </projects>"#),
        "projects/_Root" => xml(r#"<project id="_Root"><buildTypes /></project>"#),
        "projects/ProjectA" => xml(r#"<project id="ProjectA"><buildTypes>
            <buildType id="BuildA" name="Build A" projectId="ProjectA" />
            </buildTypes></project>"#),
        "buildTypes/id:BuildA" => xml(r#"<buildType id="BuildA" projectId="ProjectA" />"#),
        path if path.starts_with("buildTypes/id:BuildA/builds/") => {
            if path.contains("running:True") {
                xml(r#"<builds count="0" />"#)
            } else {
                xml(r#"<builds count="1"><build id="42" /></builds>"#)
            }
        }
        "builds/id:42" => xml(&format!(
            r#"<build id="42" status="SUCCESS" webUrl="https://tc.example/viewLog.html?buildId=42">
            <statusText>Tests passed: 3</statusText>
            <startDate>20240101T100000+0000</startDate>
            <revisions><revision version="{}" /></revisions></build>"#,
            SHAS[0]
        )),
        _ => Answer::refuse(404),
    }
}

#[test]
fn teamcity_lists_projects_and_build_configurations_for_the_chooser() {
    let server = Server::new(teamcity_route);
    let cancel = Cancel::default();
    let connection = teamcity::Connection::new(&server.url, &Login::Guest, &cancel).unwrap();
    let projects = connection.projects().unwrap();
    assert_eq!(projects.len(), 2);
    assert_eq!(projects[1].parent.as_deref(), Some("_Root"));
    assert!(connection.build_types("_Root").unwrap().is_empty());
    let types = connection.build_types("ProjectA").unwrap();
    assert_eq!(
        (types[0].id.as_str(), types[0].name.as_str()),
        ("BuildA", "Build A")
    );
    assert_eq!(connection.build_type("BuildA").unwrap().project, "ProjectA");
}

#[test]
fn teamcity_reads_builds_once_they_are_finished() {
    let server = Server::new(teamcity_route);
    let settings = settings_of(
        ServerKind::TeamCity,
        &[
            (settings::TEAMCITY_PROJECT, "ProjectA"),
            (settings::TEAMCITY_GUEST, "true"),
        ],
    );
    let login = Login::Password {
        user: "me".to_owned(),
        password: SECRET.to_owned(),
    };
    let mut adapter = adapter(&settings, &server.url, &login).unwrap();
    assert!(!running(adapter.as_mut()).0);
    let builds = finished(adapter.as_mut(), Some(1_704_103_200_000));
    assert_eq!(builds.len(), 1);
    assert_eq!(builds[0].status, BuildStatus::Success);
    assert_eq!(builds[0].description, "Tests passed: 3");
    assert_eq!(builds[0].start, 1_704_103_200_000);
    assert_eq!(
        builds[0].url.as_deref(),
        Some("https://tc.example/viewLog.html?buildId=42&guest=1")
    );
    // A finished build is not read again.
    assert!(finished(adapter.as_mut(), None).is_empty());
    let lines = server.lines();
    assert_eq!(
        lines.iter().filter(|l| l.ends_with("builds/id:42")).count(),
        1
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains(",sinceDate:20240101T100000-0000,running:False"))
    );
    assert!(
        lines.iter().all(|l| l.starts_with("GET /httpAuth/")),
        "{lines:?}"
    );
}

// --- every server ----------------------------------------------------------------------------

/// Each server with settings that make it ask `url`.
fn every_server(url: &str) -> Vec<(ServerKind, BuildSettings, String)> {
    let owner: &[(&'static str, &str)] = &[
        (settings::GITHUB_OWNER, "o"),
        (settings::GITHUB_REPOSITORY, "r"),
    ];
    let azure = [(settings::AZURE_URL, url)];
    [
        (ServerKind::GitHubActions, owner),
        (ServerKind::GitLab, &[(settings::GITLAB_PROJECT, "1")]),
        (ServerKind::Jenkins, &[(settings::JENKINS_PROJECT, "p")]),
        (
            ServerKind::AppVeyor,
            &[
                (settings::APPVEYOR_ACCOUNT, "a"),
                (settings::APPVEYOR_PROJECT, "p"),
            ],
        ),
        (ServerKind::AzureDevOps, &azure),
        (ServerKind::TeamCity, &[(settings::TEAMCITY_PROJECT, "p")]),
    ]
    .into_iter()
    .map(|(kind, values)| (kind, settings_of(kind, values), url.to_owned()))
    .collect()
}

/// The first question of each server's adapter.
fn first_failure(settings: &BuildSettings, address: &str) -> Fail {
    let login = Login::Token(SECRET.to_owned());
    let mut adapter = match adapter(settings, address, &login) {
        Ok(adapter) => adapter,
        Err(fail) => return fail,
    };
    let running = adapter.running(&mut |b| panic!("{b:?}"));
    match running {
        Err(fail) => fail,
        Ok(_) => adapter
            .finished(None, &mut |b| panic!("{b:?}"))
            .expect_err("a failure"),
    }
}

/// Whether a failure is the one expected.
type Expected = fn(&Fail) -> bool;

#[test]
fn every_server_says_what_went_wrong_without_the_login() {
    let answers: [(u16, &str, Expected); 5] = [
        (401, "no", |f| matches!(f, Fail::Unauthorized(_))),
        // GitLab says this for what a login may not see.
        (404, "no", |f| {
            matches!(f, Fail::NotFound(_) | Fail::Unauthorized(_))
        }),
        (200, "{\"truncated\":", |f| matches!(f, Fail::Other(_))),
        (500, "boom", |f| matches!(f, Fail::Other(_))),
        (429, "slow down", |f| matches!(f, Fail::Other(_))),
    ];
    for (status, body, expected) in answers {
        let server = Server::new(move |_| Answer::of(status, "", body));
        for (kind, settings, address) in every_server(&server.url) {
            let fail = first_failure(&settings, &address);
            assert!(expected(&fail), "{kind:?} {status}: {fail:?}");
            assert!(!fail.text().contains(SECRET), "{kind:?}: {fail:?}");
        }
    }
}

#[test]
fn every_server_that_cannot_be_reached_is_an_ordinary_failure() {
    // Nothing listens there any more.
    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    };
    for (kind, settings, address) in every_server(&closed) {
        let fail = first_failure(&settings, &address);
        assert!(matches!(fail, Fail::Other(_)), "{kind:?}: {fail:?}");
        assert!(!fail.text().contains(SECRET), "{kind:?}: {fail:?}");
    }
}

/// The login goes to the server of the settings only.
#[test]
fn a_redirect_to_another_server_does_not_get_the_login() {
    let other = Server::new(|_| Answer::json(json!([])));
    let to = other.url.replace("127.0.0.1", "localhost");
    let server = Server::new(move |_| Answer::of(302, &format!("location: {to}/x\r\n"), ""));
    for (_, settings, address) in every_server(&server.url) {
        let login = Login::Token(SECRET.to_owned());
        if let Ok(mut adapter) = adapter(&settings, &address, &login) {
            let _ = adapter.running(&mut |_| {});
        }
    }
    assert!(!other.heads().contains(SECRET));
    assert!(!other.heads().to_lowercase().contains("authorization"));
    assert!(!other.heads().to_lowercase().contains("private-token"));
}
