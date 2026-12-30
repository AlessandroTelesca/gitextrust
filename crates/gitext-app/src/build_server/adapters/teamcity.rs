//! TeamCity: the builds of the build configurations of one or more projects, and the lists the
//! build chooser of the settings page shows. TeamCity answers in XML.

use gitext_i18n::{tr, trf};
use std::collections::HashSet;

use regex::Regex;

use super::{Adapter, Emit, Setup, object_id};
use crate::build_server::client::{Fail, Login, Server, basic, unreadable};
use crate::build_server::login::with_scheme;
use crate::build_server::model::{BuildInfo, BuildStatus};
use crate::build_server::settings::{TEAMCITY_FILTER, TEAMCITY_GUEST, TEAMCITY_PROJECT};
use crate::build_server::xml::{self, Element};
use crate::fmt;
use crate::http::Cancel;
use crate::web::{compact_time, encode_path, is_web_address, one_line};

/// A connection to a TeamCity server: the part of the address that stands for the login, and
/// the requests below it.
pub(crate) struct Connection {
    server: Server,
    prefix: &'static str,
}

impl Connection {
    pub(crate) fn new(address: &str, login: &Login, cancel: &Cancel) -> Result<Self, Fail> {
        let address = with_scheme(address);
        if address.is_empty() {
            return Err(Fail::Other(tr("the server URL is not set").to_owned()));
        }
        let mut headers = vec![("accept", "application/xml".to_owned())];
        let prefix = match login {
            Login::Guest => "guestAuth/",
            Login::Password { user, password } => {
                headers.push(("authorization", basic(user, password)));
                "httpAuth/"
            }
            Login::Token(token) => {
                headers.push(("authorization", format!("Bearer {token}")));
                ""
            }
        };
        Ok(Self {
            server: Server::new(&address, &headers, cancel)?,
            prefix,
        })
    }

    fn get(&self, path: &str) -> Result<Element, Fail> {
        let answer = self
            .server
            .get(&format!("{}app/rest/{path}", self.prefix))?;
        xml::parse(&String::from_utf8_lossy(&answer.body)).ok_or_else(unreadable)
    }

    /// The projects, archived ones left out.
    pub(crate) fn projects(&self) -> Result<Vec<Project>, Fail> {
        let root = self.get("projects")?;
        Ok(root
            .all("project")
            .filter(|p| p.attr("archived") != Some("true"))
            .filter_map(|p| {
                Some(Project {
                    id: one_line(p.attr("id")?),
                    name: one_line(p.attr("name")?),
                    parent: p.attr("parentProjectId").map(one_line),
                })
            })
            .collect())
    }

    /// The build configurations of a project, by its id or name.
    pub(crate) fn build_types(&self, project: &str) -> Result<Vec<BuildType>, Fail> {
        let root = self.get(&format!("projects/{}", encode_path(project)))?;
        let types = root.child("buildTypes").ok_or_else(unreadable)?;
        Ok(types
            .all("buildType")
            .filter_map(|t| {
                Some(BuildType {
                    id: one_line(t.attr("id")?),
                    name: one_line(t.attr("name").unwrap_or_default()),
                    project: one_line(t.attr("projectId").unwrap_or_default()),
                })
            })
            .collect())
    }

    /// One build configuration.
    pub(crate) fn build_type(&self, id: &str) -> Result<BuildType, Fail> {
        let root = self.get(&format!("buildTypes/id:{}", encode_path(id)))?;
        Ok(BuildType {
            id: id.to_owned(),
            name: one_line(root.attr("name").unwrap_or_default()),
            project: one_line(root.attr("projectId").ok_or_else(unreadable)?),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Project {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) parent: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BuildType {
    pub(crate) id: String,
    pub(crate) name: String,
    /// The id of the project it is in.
    pub(crate) project: String,
}

pub(super) struct TeamCity {
    connection: Connection,
    projects: Vec<String>,
    filter: Regex,
    log_as_guest: bool,
    /// The build configurations of the projects, once read.
    build_types: Option<Vec<String>>,
    /// Finished builds that were read: they do not change any more.
    done: HashSet<u64>,
}

impl TeamCity {
    pub(super) fn new(setup: &Setup<'_>) -> Result<Self, Fail> {
        let filter = Regex::new(setup.settings.get(TEAMCITY_FILTER).trim()).map_err(|_| {
            Fail::Other(tr("the \"Build Id Filter\" is not a regular expression").to_owned())
        })?;
        Ok(Self {
            connection: Connection::new(setup.address, setup.login, setup.cancel)?,
            projects: setup.names.projects(setup.settings.get(TEAMCITY_PROJECT)),
            filter,
            log_as_guest: setup.settings.is_on(TEAMCITY_GUEST),
            build_types: None,
            done: HashSet::new(),
        })
    }

    fn build_types(&mut self) -> Result<Vec<String>, Fail> {
        if let Some(types) = &self.build_types {
            return Ok(types.clone());
        }
        let mut all = Vec::new();
        for project in &self.projects {
            let types = self
                .connection
                .build_types(project)
                .map_err(|fail| match fail {
                    Fail::NotFound(_) => {
                        Fail::NotFound(trf("there is no project \"{0}\" (404)", &[&project]))
                    }
                    other => other,
                })?;
            all.extend(
                types
                    .into_iter()
                    .map(|t| t.id)
                    .filter(|id| self.filter.is_match(id)),
            );
        }
        self.build_types = Some(all.clone());
        Ok(all)
    }

    /// Read the builds `locator` asks for of every configuration. Returns how many are listed.
    fn builds(&mut self, locator: &str, running: bool, emit: Emit<'_>) -> Result<usize, Fail> {
        let mut ids: Vec<u64> = Vec::new();
        for build_type in self.build_types()? {
            let root = self.connection.get(&format!(
                "buildTypes/id:{}/builds/?locator=branch:(default:any){locator}",
                encode_path(&build_type)
            ))?;
            ids.extend(
                root.all("build")
                    .filter_map(|b| b.attr("id")?.parse::<u64>().ok()),
            );
        }
        // The newest first.
        ids.sort_unstable_by(|a, b| b.cmp(a));
        ids.dedup();
        let listed = ids.len();
        for id in ids {
            if !running && self.done.contains(&id) {
                continue;
            }
            let build = match self.connection.get(&format!("builds/id:{id}")) {
                Ok(build) => build,
                // Gone between the list and now.
                Err(Fail::NotFound(_)) => continue,
                Err(fail) => return Err(fail),
            };
            let Some(info) = read(&build, self.log_as_guest) else {
                continue;
            };
            if !running && build.attr("running") != Some("true") {
                self.done.insert(id);
            }
            if !info.commits.is_empty() {
                emit(info);
            }
        }
        Ok(listed)
    }
}

/// `CreateBuildInfo`.
fn read(build: &Element, log_as_guest: bool) -> Option<BuildInfo> {
    let status = match build.attr("status")? {
        "SUCCESS" => BuildStatus::Success,
        "FAILURE" => BuildStatus::Failure,
        _ => BuildStatus::Unknown,
    };
    let mut description = build.child("statusText").map_or("", |e| &e.text);
    if build.attr("running") == Some("true")
        && let Some(stage) = build
            .child("running-info")
            .and_then(|i| i.attr("currentStageText"))
    {
        description = stage;
    }
    let commits = build
        .child("revisions")
        .into_iter()
        .flat_map(|r| r.all("revision"))
        .filter_map(|r| object_id(r.attr("version")?))
        .collect();
    let url = build.attr("webUrl").map(|url| {
        let guest = if log_as_guest { "&guest=1" } else { "" };
        format!("{url}{guest}")
    });
    Some(BuildInfo {
        id: one_line(build.attr("id")?),
        start: build
            .child("startDate")
            .and_then(|e| compact_time(&e.text))
            .unwrap_or(0),
        duration: None,
        status,
        description: one_line(description),
        tooltip: None,
        commits,
        url: url.filter(|url| is_web_address(url)),
        pull_request_url: None,
    })
}

impl Adapter for TeamCity {
    fn running(&mut self, emit: Emit<'_>) -> Result<bool, Fail> {
        Ok(self.builds(",running:True", true, emit)? > 0)
    }

    fn finished(&mut self, since: Option<i64>, emit: Emit<'_>) -> Result<(), Fail> {
        let since = since.map_or_else(String::new, |since| {
            let at = fmt::format_civil(since.div_euclid(1000), 0);
            let compact: String = at
                .chars()
                .filter_map(|c| match c {
                    '-' | ':' => None,
                    ' ' => Some('T'),
                    digit => Some(digit),
                })
                .collect();
            format!(",sinceDate:{compact}-0000")
        });
        self.builds(&format!("{since},running:False"), false, emit)
            .map(|_| ())
    }
}
