//! AppVeyor: the build history of one or more projects.

use gitext_i18n::{tr, trf};
use std::collections::{HashMap, HashSet};

use serde_json::Value;

use super::{Adapter, Emit, Setup, object_id};
use crate::build_server::client::{Fail, Login, Server, text, unreadable};
use crate::build_server::model::{BuildInfo, BuildStatus, format_duration};
use crate::build_server::settings::{APPVEYOR_ACCOUNT, APPVEYOR_PROJECT, APPVEYOR_TESTS};
use crate::web::{encode, encode_path, iso_time};

/// Where the pages of the builds are, whatever answers the requests.
const WEB: &str = "https://ci.appveyor.com";
const RECORDS: u32 = 25;

/// What the history says of one build.
struct Build {
    info: BuildInfo,
    /// `account/project`.
    project: String,
    version: String,
    pull_request: Option<(String, String)>,
}

pub(super) struct AppVeyor {
    server: Server,
    account: String,
    token_v2: bool,
    /// `account/project`; read from the account if the settings name none.
    projects: Vec<String>,
    load_tests: bool,
    /// The test results of finished builds, which do not change.
    tests: HashMap<String, String>,
}

impl AppVeyor {
    pub(super) fn new(setup: &Setup<'_>) -> Result<Self, Fail> {
        let account = setup.settings.get(APPVEYOR_ACCOUNT).trim().to_owned();
        let token = match setup.login {
            Login::Token(token)
            | Login::Password {
                password: token, ..
            } => Some(token),
            Login::Guest => None,
        };
        let headers: Vec<(&str, String)> = token
            .map(|token| ("authorization", format!("Bearer {token}")))
            .into_iter()
            .collect();
        let projects: Vec<String> = setup
            .names
            .replace(setup.settings.get(APPVEYOR_PROJECT))
            .split('|')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .filter_map(|p| match (p.contains('/'), account.is_empty()) {
                (true, _) => Some(p.to_owned()),
                (false, false) => Some(format!("{account}/{p}")),
                (false, true) => None,
            })
            .collect();
        if projects.is_empty() && (account.is_empty() || token.is_none()) {
            return Err(Fail::Other(
                tr("name the projects (account/project), or an account and its token").to_owned(),
            ));
        }
        Ok(Self {
            server: Server::new(setup.address, &headers, setup.cancel)?,
            token_v2: token.is_some_and(|t| t.starts_with("v2.")),
            account,
            projects,
            load_tests: setup.settings.is_on(APPVEYOR_TESTS),
            tests: HashMap::new(),
        })
    }

    /// Every project of the account.
    fn account_projects(&self) -> Result<Vec<String>, Fail> {
        // A "v2." token is of one account and has to name it.
        let path = if self.token_v2 {
            format!("api/account/{}/projects/", encode(&self.account))
        } else {
            "api/projects/".to_owned()
        };
        let (value, _) = self.server.json(&path)?;
        Ok(value
            .as_array()
            .ok_or_else(unreadable)?
            .iter()
            .filter_map(|p| text(&p["slug"]))
            .map(|slug| format!("{}/{slug}", self.account))
            .collect())
    }

    /// The test results and the status of one build.
    fn details(&mut self, build: &mut Build) -> Result<(), Fail> {
        let finished = build.info.status != BuildStatus::InProgress;
        if finished && let Some(tests) = self.tests.get(&build.info.id) {
            let tests = tests.clone();
            describe(build, &tests);
            return Ok(());
        }
        let path = format!(
            "api/projects/{}/build/{}",
            encode_path(&build.project),
            encode(&build.version)
        );
        let (value, _) = self.server.json(&path)?;
        let job = value["build"]["jobs"]
            .as_array()
            .and_then(|jobs| jobs.last());
        let mut tests = String::new();
        if let Some(job) = job {
            let count = |key: &str| job[key].as_i64().unwrap_or(0);
            let total = count("testsCount");
            if total != 0 {
                let failed = count("failedTestsCount");
                let skipped = total - count("passedTestsCount");
                tests = format!("{total} tests");
                if failed != 0 || skipped != 0 {
                    tests.push_str(&format!(" ( {failed} failed, {skipped} skipped )"));
                }
            }
        }
        if finished {
            self.tests.insert(build.info.id.clone(), tests.clone());
        }
        describe(build, &tests);
        Ok(())
    }
}

fn map_status(status: Option<&str>) -> BuildStatus {
    match status {
        Some("success") => BuildStatus::Success,
        Some("failed") => BuildStatus::Failure,
        Some("cancelled") => BuildStatus::Stopped,
        Some("queued" | "running") => BuildStatus::InProgress,
        _ => BuildStatus::Unknown,
    }
}

/// The description and the tooltip (`AppVeyorBuildInfo.UpdateDescription`).
fn describe(build: &mut Build, tests: &str) {
    let info = &mut build.info;
    let duration = format_duration(info.duration);
    let request = match &build.pull_request {
        Some((id, _)) => format!(" PR#{id}"),
        None => String::new(),
    };
    info.description = format!("{duration} {tests}{request} {}", build.version);
    let mut tooltip = vec![match info.status {
        BuildStatus::InProgress => "In progress...".to_owned(),
        BuildStatus::Success => "Success".to_owned(),
        BuildStatus::Failure => "Failure".to_owned(),
        BuildStatus::Stopped => "Stopped".to_owned(),
        BuildStatus::Unstable => "Unstable".to_owned(),
        BuildStatus::Unknown => "Unknown".to_owned(),
    }];
    if info.duration.is_some() {
        tooltip.push(duration);
    }
    if !tests.is_empty() {
        tooltip.push(tests.to_owned());
    }
    if let Some((id, title)) = &build.pull_request {
        tooltip.push(format!("PR#{id}: {title}"));
    }
    tooltip.push(build.version.clone());
    info.tooltip = Some(tooltip.join("\n"));
}

/// Where the pull request is, by the kind of the repository.
fn pull_request_url(kind: &str, repository: &str, id: &str) -> Option<String> {
    let url = match kind.to_ascii_lowercase().as_str() {
        "bitbucket" => format!("https://bitbucket.org/{repository}/pull-requests/{id}"),
        "github" => format!("https://github.com/{repository}/pull/{id}"),
        "gitlab" => format!("https://gitlab.com/{repository}/merge_requests/{id}"),
        _ => return None,
    };
    crate::web::is_web_address(&url).then_some(url)
}

/// The builds of a history answer.
fn read(project: &str, history: &Value) -> Result<Vec<Build>, Fail> {
    let repository = history["project"]["repositoryName"].as_str();
    let kind = history["project"]["repositoryType"].as_str();
    let builds = history["builds"].as_array().ok_or_else(unreadable)?;
    Ok(builds
        .iter()
        .filter_map(|b| {
            let value = |key: &str| text(&b[key]);
            let commit = value("pullRequestHeadCommitId").or_else(|| value("commitId"))?;
            let commit = object_id(&commit)?;
            let version = value("version")?;
            let status = map_status(b["status"].as_str());
            let time = |key: &str| b[key].as_str().and_then(iso_time);
            let started = time("started");
            let duration =
                matches!(status, BuildStatus::Success | BuildStatus::Failure).then(|| {
                    let from = started.or_else(|| time("created"));
                    from.zip(time("updated")).map_or(0, |(from, to)| to - from)
                });
            let request = value("pullRequestId");
            let pull_request_url = match (kind, repository, &request) {
                (Some(kind), Some(repository), Some(id)) => pull_request_url(kind, repository, id),
                _ => None,
            };
            let url = format!(
                "{WEB}/project/{}/build/{}",
                encode_path(project),
                encode_path(&version)
            );
            let mut build = Build {
                info: BuildInfo {
                    id: value("buildId").unwrap_or_else(|| version.clone()),
                    start: started.unwrap_or(0),
                    duration,
                    status,
                    description: String::new(),
                    tooltip: None,
                    commits: vec![commit],
                    url: crate::web::is_web_address(&url).then_some(url),
                    pull_request_url,
                },
                project: project.to_owned(),
                version,
                pull_request: request.map(|id| (id, value("pullRequestName").unwrap_or_default())),
            };
            describe(&mut build, "");
            Some(build)
        })
        .collect())
}

impl Adapter for AppVeyor {
    fn running(&mut self, emit: Emit<'_>) -> Result<bool, Fail> {
        if self.projects.is_empty() {
            self.projects = self.account_projects()?;
        }
        let mut builds = Vec::new();
        let mut failed = None;
        for project in &self.projects {
            let path = format!(
                "api/projects/{}/history?recordsNumber={RECORDS}",
                encode_path(project)
            );
            match self
                .server
                .json(&path)
                .and_then(|(value, _)| read(project, &value))
            {
                Ok(found) => builds.extend(found),
                Err(Fail::NotFound(_)) => {
                    failed = Some(Fail::NotFound(trf(
                        "there is no project \"{0}\" (404)",
                        &[&project],
                    )));
                }
                Err(fail) => return Err(fail),
            }
        }
        // The newest of each commit.
        builds.sort_by_key(|b| std::cmp::Reverse(b.info.start));
        let mut seen = HashSet::new();
        builds.retain(|b| seen.insert(b.info.commits[0]));
        let mut running = false;
        for mut build in builds {
            running |= build.info.status == BuildStatus::InProgress;
            if self.load_tests
                && matches!(
                    build.info.status,
                    BuildStatus::Success | BuildStatus::Failure | BuildStatus::InProgress
                )
            {
                // Without them the build is shown all the same.
                match self.details(&mut build) {
                    Ok(()) | Err(Fail::NotFound(_) | Fail::Other(_)) => {}
                    Err(fail) => return Err(fail),
                }
            }
            emit(build.info);
        }
        match failed {
            Some(fail) => Err(fail),
            None => Ok(running),
        }
    }

    /// The history has everything: it comes with the running ones.
    fn finished(&mut self, _since: Option<i64>, _emit: Emit<'_>) -> Result<(), Fail> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(text: &str) -> Build {
        let value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap();
        let mut builds = read("gitextensions/gitextensions", &value).unwrap();
        assert_eq!(builds.len(), 1);
        builds.remove(0)
    }

    // tests/.../AppVeyorIntegration.Tests
    #[test]
    fn a_master_build_is_read() {
        let build = fixture(include_str!(
            "../../../tests/fixtures/build_server/AppVeyorResult_master.json"
        ));
        let info = &build.info;
        assert_eq!(info.id, "22798682");
        assert_eq!(
            info.commits[0].to_hex().as_str(),
            "d4295d591a45c67d812aa1c4fa17b6a0f2ea3114"
        );
        assert_eq!(build.version, "3.1.0.5443");
        assert_eq!(Some(info.start), iso_time("2019-03-04T10:01:28.860Z"));
        // GE has 612026: it subtracts before it drops what is below a millisecond.
        assert!(
            (612_025..=612_027).contains(&info.duration.unwrap()),
            "{:?}",
            info.duration
        );
        assert_eq!(info.status, BuildStatus::Success);
        assert!(build.pull_request.is_none());
        assert_eq!(info.pull_request_url, None);
        assert_eq!(
            info.url.as_deref(),
            Some("https://ci.appveyor.com/project/gitextensions/gitextensions/build/3.1.0.5443")
        );
    }

    #[test]
    fn a_pull_request_build_is_read() {
        let build = fixture(include_str!(
            "../../../tests/fixtures/build_server/AppVeyorResult_pull_request_build.json"
        ));
        assert_eq!(build.info.id, "22800457");
        assert_eq!(
            build.info.commits[0].to_hex().as_str(),
            "dfc541e7eda18a9eb620a0a352e1d6fe0141b34d"
        );
        assert_eq!(build.version, "3.1.0.5444");
        assert!(build.info.description.ends_with("PR#6326 3.1.0.5444"));
        assert!(build.info.tooltip.as_deref().is_some_and(|t| {
            t.contains("PR#6326: Being able to navigate to a PR page of an AppVeyor build")
        }));
        assert_eq!(
            build.info.pull_request_url.as_deref(),
            Some("https://github.com/gitextensions/gitextensions/pull/6326")
        );
    }

    #[test]
    fn an_empty_answer_has_no_builds() {
        let value = serde_json::json!({});
        assert!(read("a/b", &value).is_err());
        let value = serde_json::json!({"builds": []});
        assert!(read("a/b", &value).unwrap().is_empty());
    }
}
