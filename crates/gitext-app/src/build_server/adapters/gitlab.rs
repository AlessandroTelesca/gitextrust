//! GitLab: the pipelines of a project.

use gitext_i18n::tr;
use serde_json::Value;

use super::{Adapter, Emit, Newest, PAGES, Setup, object_id};
use crate::build_server::client::{Fail, Login, Server, text, unreadable, web_address};
use crate::build_server::model::{BuildInfo, BuildStatus};
use crate::build_server::settings::{GITLAB_PAGES, GITLAB_PROJECT};
use crate::http::Cancel;
use crate::web::{encode, iso_time};

pub(super) struct GitLab {
    server: Server,
    project: u64,
    /// The most pages of a list that are read.
    limit: usize,
    newest: Newest,
}

/// The server of the instance at `address`, which has to be a whole address.
fn server(address: &str, login: &Login, cancel: &Cancel) -> Result<Server, Fail> {
    if !address.contains("://") {
        return Err(Fail::Other(
            tr("the instance URL is not a whole address, such as https://gitlab.com").to_owned(),
        ));
    }
    let mut headers = Vec::new();
    match login {
        Login::Token(token)
        | Login::Password {
            password: token, ..
        } => {
            headers.push(("private-token", token.clone()));
        }
        Login::Guest => {}
    }
    Server::new(address, &headers, cancel)
}

/// GitLab says "not found" for what the login may not see (GE).
fn hidden_is_unauthorized(fail: Fail) -> Fail {
    match fail {
        Fail::NotFound(_) => Fail::Unauthorized(
            tr("the project was not found, or the token may not see it (404)").to_owned(),
        ),
        other => other,
    }
}

/// The number of the project `namespace/name` of the instance at `address`.
pub(crate) fn project_id(
    address: &str,
    login: &Login,
    cancel: &Cancel,
    project: &str,
) -> Result<u64, Fail> {
    let server = server(address, login, cancel)?;
    let path = format!("api/v4/projects/{}", encode(project));
    let (value, _) = server.json(&path).map_err(hidden_is_unauthorized)?;
    value["id"].as_u64().ok_or_else(unreadable)
}

impl GitLab {
    pub(super) fn new(setup: &Setup<'_>) -> Result<Self, Fail> {
        let number = |key: &str| setup.settings.get(key).trim().parse::<u64>().unwrap_or(0);
        let limit = match number(GITLAB_PAGES) {
            0 => PAGES,
            set => usize::try_from(set).unwrap_or(PAGES).min(PAGES),
        };
        Ok(Self {
            server: server(setup.address.trim(), setup.login, setup.cancel)?,
            project: number(GITLAB_PROJECT),
            limit,
            newest: Newest::default(),
        })
    }

    /// Returns how many pipelines there are of `scope`.
    fn pipelines(
        &mut self,
        scope: &str,
        since: Option<i64>,
        emit: Emit<'_>,
    ) -> Result<usize, Fail> {
        let after = since.map(|since| {
            let at = crate::fmt::format_civil(since.div_euclid(1000), 0).replace(' ', "T");
            format!("updated_after={}&", encode(&format!("{at}Z")))
        });
        let mut page = 1;
        let mut total = None;
        let mut found = 0;
        loop {
            let path = format!(
                "api/v4/projects/{}/pipelines?{}scope={scope}&page={page}&per_page=100",
                self.project,
                after.as_deref().unwrap_or_default()
            );
            let (value, answer) = self.server.json(&path).map_err(hidden_is_unauthorized)?;
            for pipeline in value.as_array().ok_or_else(unreadable)? {
                let Some((updated, build)) = read(pipeline) else {
                    continue;
                };
                found += 1;
                if self.newest.take(build.commits[0], updated) {
                    emit(build);
                }
            }
            let header = |name: &str| answer.header(name).and_then(|v| v.parse::<usize>().ok());
            if page == 1 {
                total = header("x-total-pages").filter(|&total| total > 1);
            }
            let next = match total {
                Some(total) => Some(page + 1).filter(|&next| next <= total),
                None => header("x-next-page").filter(|&next| next > page),
            };
            match next {
                Some(next) if next <= self.limit => page = next,
                _ => break,
            }
        }
        Ok(found)
    }
}

impl Adapter for GitLab {
    fn running(&mut self, emit: Emit<'_>) -> Result<bool, Fail> {
        Ok(self.pipelines("running", None, emit)? > 0)
    }

    fn finished(&mut self, since: Option<i64>, emit: Emit<'_>) -> Result<(), Fail> {
        self.pipelines("finished", since, emit).map(|_| ())
    }
}

/// One pipeline, with when GitLab changed it last.
fn read(pipeline: &Value) -> Option<(i64, BuildInfo)> {
    let commit = object_id(pipeline["sha"].as_str()?)?;
    let time = |key: &str| pipeline[key].as_str().and_then(iso_time);
    let updated = time("updated_at").unwrap_or(0);
    let status = match pipeline["status"].as_str() {
        Some("running") => BuildStatus::InProgress,
        Some("success") => BuildStatus::Success,
        Some("failed") => BuildStatus::Failure,
        Some("canceled") => BuildStatus::Stopped,
        _ => BuildStatus::Unknown,
    };
    let build = BuildInfo {
        id: text(&pipeline["id"]).unwrap_or_default(),
        // GE leaves it out: what is read last for a commit counts.
        start: 0,
        duration: time("created_at").map(|created| (updated - created).max(0)),
        status,
        description: String::new(),
        tooltip: None,
        commits: vec![commit],
        url: web_address(&pipeline["web_url"]),
        pull_request_url: None,
    };
    Some((updated, build))
}
