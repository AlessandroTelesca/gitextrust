//! Azure DevOps and Team Foundation Server: the builds of a project's build definitions.

use gitext_i18n::tr;
use std::collections::HashMap;

use regex::Regex;
use serde_json::Value;

use super::{Adapter, Emit, PAGES, Setup, object_id};
use crate::build_server::client::{Fail, Login, Server, basic, text, unreadable, web_address};
use crate::build_server::login::with_scheme;
use crate::build_server::model::{BuildInfo, BuildStatus, format_duration};
use crate::build_server::settings::{AZURE_DEFINITION, AZURE_REPOSITORY, AZURE_URL};
use crate::fmt;
use crate::http::Cancel;
use crate::web::{encode, encode_path, iso_time};

const PROPERTIES: &str =
    "properties=sourceVersion,status,buildNumber,result,definition,_links,startTime,finishTime";

pub(super) struct Azure {
    server: Server,
    filter: String,
    repository: String,
    /// The ids of the definitions, once read.
    definitions: Option<String>,
    /// GE skips the first of its two questions for finished builds: the second asks for all.
    asked_finished: bool,
}

fn server(project: &str, login: &Login, cancel: &Cancel) -> Result<Server, Fail> {
    let address = with_scheme(project);
    if address.is_empty() {
        return Err(Fail::Other(tr("the project URL is not set").to_owned()));
    }
    let header = match login {
        // A personal access token is the password of a user without a name.
        Login::Token(token) => Some(basic("", token)),
        Login::Password { user, password } => Some(basic(user, password)),
        Login::Guest => None,
    };
    let headers: Vec<(&str, String)> = header
        .map(|value| ("authorization", value))
        .into_iter()
        .collect();
    Server::new(&encode_path(&address), &headers, cancel)
}

/// The name of the definition of the build `build` of the project at `project`, for the
/// settings page.
pub(crate) fn definition_of_build(
    project: &str,
    login: &Login,
    cancel: &Cancel,
    build: i32,
) -> Result<String, Fail> {
    let server = server(project, login, cancel)?;
    let (value, _) = server.json(&format!("_apis/build/builds/{build}?api-version=2.0"))?;
    text(&value["definition"]["name"]).ok_or_else(unreadable)
}

/// The `value` list of an answer.
fn list(value: &Value) -> Result<&Vec<Value>, Fail> {
    value["value"].as_array().ok_or_else(unreadable)
}

fn ids<'a>(definitions: impl Iterator<Item = &'a Value>) -> String {
    definitions
        .filter_map(|d| d["id"].as_i64())
        .map(|id| id.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

impl Azure {
    pub(super) fn new(setup: &Setup<'_>) -> Result<Self, Fail> {
        let project = setup.names.replace(setup.settings.get(AZURE_URL));
        Ok(Self {
            server: server(&project, setup.login, setup.cancel)?,
            filter: setup.settings.get(AZURE_DEFINITION).trim().to_owned(),
            repository: setup.settings.get(AZURE_REPOSITORY).trim().to_owned(),
            definitions: None,
            asked_finished: false,
        })
    }

    /// `&repositoryId=...`, if the repository is named and found.
    fn repository_filter(&self) -> Result<String, Fail> {
        if self.repository.is_empty() {
            return Ok(String::new());
        }
        let path = format!(
            "_apis/git/repositories/{}?api-version=6.0",
            encode(&self.repository)
        );
        match self.server.json(&path) {
            Ok((value, _)) => Ok(text(&value["id"])
                .map(|id| format!("&repositoryId={}&repositoryType=TfsGit", encode(&id)))
                .unwrap_or_default()),
            Err(fail @ (Fail::Unauthorized(_) | Fail::Cancelled)) => Err(fail),
            Err(_) => Ok(String::new()),
        }
    }

    fn definitions(&mut self) -> Result<String, Fail> {
        if let Some(definitions) = &self.definitions {
            return Ok(definitions.clone());
        }
        let pattern = match self.filter.as_str() {
            "" => None,
            filter => Some(filter),
        };
        let repository = self.repository_filter()?;
        let name = pattern.map_or_else(String::new, |p| format!("&name={}", encode(p)));
        let path = format!("_apis/build/definitions?api-version=6.0{name}{repository}");
        let (value, _) = self.server.json(&path)?;
        let mut found = ids(list(&value)?.iter());
        if found.is_empty()
            && let Some(pattern) = pattern
        {
            // Not a name of the server's kind: a regular expression.
            let pattern = Regex::new(pattern).map_err(|_| {
                Fail::Other(tr("the build definition name is not a regular expression").to_owned())
            })?;
            let path = format!("_apis/build/definitions?api-version=6.0{repository}");
            let (value, _) = self.server.json(&path)?;
            found = ids(list(&value)?.iter().filter(|d| {
                d["name"]
                    .as_str()
                    .is_some_and(|name| pattern.is_match(name))
            }));
        }
        if found.is_empty() {
            return Err(Fail::Other(
                tr("there is no such build definition").to_owned(),
            ));
        }
        self.definitions = Some(found.clone());
        Ok(found)
    }

    /// Every build of a query, following the continuation tokens.
    fn builds(&mut self, status: &str, rest: &str) -> Result<Vec<Value>, Fail> {
        let definitions = self.definitions()?;
        let query = format!(
            "_apis/build/builds?{PROPERTIES}&definitions={definitions}&statusFilter={status}{rest}"
        );
        let mut all = Vec::new();
        let mut path = query.clone();
        for _ in 0..PAGES {
            let (value, answer) = self.server.json(&path)?;
            all.extend(list(&value)?.iter().cloned());
            match answer.header("x-ms-continuationtoken") {
                Some(token) => path = format!("{query}&continuationToken={}", encode(token)),
                None => break,
            }
        }
        Ok(all)
    }
}

/// The builds of each commit, in the order the commits first appear.
fn by_commit(builds: &[Value]) -> Vec<Vec<&Value>> {
    let mut at: HashMap<&str, usize> = HashMap::new();
    let mut groups: Vec<Vec<&Value>> = Vec::new();
    for build in builds {
        let commit = build["sourceVersion"].as_str().unwrap_or_default();
        let group = *at.entry(commit).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[group].push(build);
    }
    groups
}

fn time(build: &Value, key: &str) -> Option<i64> {
    build[key].as_str().and_then(iso_time)
}

fn map_result(result: Option<&str>) -> BuildStatus {
    match result {
        Some("failed") => BuildStatus::Failure,
        Some("canceled") => BuildStatus::Stopped,
        Some("succeeded") => BuildStatus::Success,
        Some("partiallySucceeded") => BuildStatus::Unstable,
        _ => BuildStatus::Unknown,
    }
}

fn symbol(word: Option<&str>) -> &'static str {
    match word {
        Some("failed") => "❌",
        Some("canceled" | "cancelling") => "⏹",
        Some("succeeded") => "✔",
        Some("partiallySucceeded") => "❗",
        Some("inProgress") => "▶",
        Some("notStarted") => "⏸",
        Some("postponed") => "⏱",
        _ => "❓",
    }
}

/// `CreateBuildInfo`; `now` in milliseconds is when a running build is measured.
fn read(build: &Value, now: i64) -> Option<BuildInfo> {
    let status = build["status"].as_str();
    let start = time(build, "startTime");
    let in_progress = status != Some("completed");
    let measured = !matches!(status, None | Some("none" | "notStarted" | "postponed"));
    let duration = start.filter(|_| measured).and_then(|start| {
        let end = if status == Some("inProgress") {
            Some(now)
        } else {
            time(build, "finishTime")
        };
        end.map(|end| (end - start).max(0))
    });
    let shown = match (measured && start.is_some(), duration) {
        (true, None) => "???".to_owned(),
        _ => format_duration(duration),
    };
    let number = text(&build["buildNumber"]).unwrap_or_default();
    let word = if in_progress {
        status
    } else {
        build["result"].as_str()
    };
    let definition = text(&build["definition"]["name"]).unwrap_or_default();
    let mut tooltip = format!("{number} {} - {shown} [{definition}]", symbol(word));
    let mut commit = build["sourceVersion"].as_str()?.to_owned();
    let mut pull_request_url = None;
    // A build of a pull request names the merge: the commit is among its parameters.
    if build["reason"].as_str() == Some("validateShelveset") {
        let parameters: Value = build["parameters"]
            .as_str()
            .and_then(|p| serde_json::from_str(p).ok())
            .unwrap_or_default();
        if let Some(source) = parameters["system.pullRequest.sourceCommitId"]
            .as_str()
            .filter(|s| !s.is_empty())
        {
            source.clone_into(&mut commit);
        }
        if let Some(id) =
            text(&parameters["system.pullRequest.pullRequestId"]).filter(|id| !id.is_empty())
        {
            tooltip.push_str(&format!("\nPR #{id}"));
            pull_request_url = build["repository"]["url"]
                .as_str()
                .map(|url| format!("{url}/pullrequest/{}", encode(&id)))
                .filter(|url| crate::web::is_web_address(url));
        }
    }
    Some(BuildInfo {
        id: number.clone(),
        start: start.unwrap_or(0),
        duration,
        status: if in_progress {
            BuildStatus::InProgress
        } else {
            map_result(build["result"].as_str())
        },
        description: format!("{shown} {number}"),
        tooltip: Some(tooltip),
        commits: vec![object_id(&commit)?],
        url: web_address(&build["_links"]["web"]["href"]),
        pull_request_url,
    })
}

impl Adapter for Azure {
    fn running(&mut self, emit: Emit<'_>) -> Result<bool, Fail> {
        let builds = self.builds(
            "cancelling,inProgress,none,notStarted,postponed",
            "&api-version=2.0",
        )?;
        let now = fmt::now_unix() * 1000;
        for commit in by_commit(&builds) {
            // The one that started first, else one that waits.
            let chosen = commit
                .iter()
                .filter(|b| time(b, "startTime").is_some())
                .min_by_key(|b| time(b, "startTime"))
                .or_else(|| commit.first());
            if let Some(build) = chosen.and_then(|b| read(b, now)) {
                emit(build);
            }
        }
        Ok(!builds.is_empty())
    }

    fn finished(&mut self, since: Option<i64>, emit: Emit<'_>) -> Result<(), Fail> {
        if !std::mem::replace(&mut self.asked_finished, true) {
            return Ok(());
        }
        let rest = match since {
            Some(since) => {
                let at = fmt::format_civil(since.div_euclid(1000), 0).replace(' ', "T");
                format!("&minTime={at}&api-version=4.1")
            }
            None => "&api-version=2.0".to_owned(),
        };
        let builds = self.builds("completed", &rest)?;
        let now = fmt::now_unix() * 1000;
        for commit in by_commit(&builds) {
            let latest = commit.iter().max_by_key(|b| time(b, "finishTime"));
            if let Some(build) = latest.and_then(|b| read(b, now)) {
                emit(build);
            }
        }
        Ok(())
    }
}
