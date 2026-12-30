//! GitHub Actions: the workflow runs of a repository.

use gitext_i18n::tr;
use serde_json::Value;

use super::{Adapter, Emit, Newest, PAGES, Setup, object_id};
use crate::build_server::client::{Fail, Login, Server, text, unreadable, web_address};
use crate::build_server::model::{BuildInfo, BuildStatus};
use crate::build_server::settings::{GITHUB_OWNER, GITHUB_REPOSITORY};
use crate::web::{encode, iso_time};

const PAGE_SIZE: usize = 100;

pub(super) struct GitHubActions {
    server: Server,
    /// `repos/{owner}/{repository}`.
    repository: String,
    newest: Newest,
}

impl GitHubActions {
    pub(super) fn new(setup: &Setup<'_>) -> Result<Self, Fail> {
        let owner = setup.settings.get(GITHUB_OWNER).trim();
        let repository = setup.settings.get(GITHUB_REPOSITORY).trim();
        if owner.is_empty() || repository.is_empty() {
            return Err(Fail::Other(
                tr("the owner or the repository is not set").to_owned(),
            ));
        }
        let mut headers = vec![("x-github-api-version", "2022-11-28".to_owned())];
        match setup.login {
            Login::Token(token)
            | Login::Password {
                password: token, ..
            } => {
                headers.push(("authorization", format!("Bearer {token}")));
            }
            Login::Guest => {}
        }
        Ok(Self {
            server: Server::new(setup.address, &headers, setup.cancel)?,
            repository: format!("repos/{}/{}", encode(owner), encode(repository)),
            newest: Newest::default(),
        })
    }

    /// Every run of `status`, page by page.
    fn runs(&mut self, status: &str, since: Option<i64>, emit: Emit<'_>) -> Result<usize, Fail> {
        let created = since.map(|since| {
            let at = crate::fmt::format_civil(since.div_euclid(1000), 0).replace(' ', "T");
            format!("&created={}", encode(&format!(">={at}Z")))
        });
        let mut found = 0;
        for page in 1..=PAGES {
            let path = format!(
                "{}/actions/runs?page={page}&per_page={PAGE_SIZE}&status={status}{}",
                self.repository,
                created.as_deref().unwrap_or_default()
            );
            let (value, _) = self.server.json(&path)?;
            let runs = value["workflow_runs"].as_array().ok_or_else(unreadable)?;
            for run in runs {
                let Some((updated, build)) = read(run) else {
                    continue;
                };
                found += 1;
                if self.newest.take(build.commits[0], updated) {
                    emit(build);
                }
            }
            if runs.len() < PAGE_SIZE {
                break;
            }
        }
        Ok(found)
    }
}

impl Adapter for GitHubActions {
    fn running(&mut self, emit: Emit<'_>) -> Result<bool, Fail> {
        Ok(self.runs("in_progress", None, emit)? > 0)
    }

    fn finished(&mut self, since: Option<i64>, emit: Emit<'_>) -> Result<(), Fail> {
        self.runs("completed", since, emit).map(|_| ())
    }
}

/// One run, with when GitHub changed it last.
fn read(run: &Value) -> Option<(i64, BuildInfo)> {
    let commit = object_id(run["head_sha"].as_str()?)?;
    let time = |key: &str| run[key].as_str().and_then(iso_time);
    let start = time("run_started_at").or_else(|| time("created_at"));
    let updated = time("updated_at").unwrap_or(0);
    let status_word = text(&run["status"]);
    let conclusion = text(&run["conclusion"]);
    let status = map_status(status_word.as_deref(), conclusion.as_deref());
    let word = if status == BuildStatus::InProgress {
        status_word.unwrap_or_else(|| "in progress".to_owned())
    } else {
        conclusion
            .or(status_word)
            .unwrap_or_else(|| "unknown".to_owned())
    };
    let name = text(&run["name"]).unwrap_or_else(|| "workflow".to_owned());
    let number = run["run_number"].as_i64().unwrap_or(0);
    let build = BuildInfo {
        id: text(&run["id"]).unwrap_or_default(),
        start: start.unwrap_or(0),
        duration: start.map(|start| (updated - start).max(0)),
        status,
        description: format!("{name} #{number} ({word})"),
        tooltip: None,
        commits: vec![commit],
        url: web_address(&run["html_url"]),
        pull_request_url: None,
    };
    Some((updated, build))
}

fn map_status(status: Option<&str>, conclusion: Option<&str>) -> BuildStatus {
    if matches!(
        status,
        Some("in_progress" | "queued" | "requested" | "waiting" | "pending")
    ) {
        return BuildStatus::InProgress;
    }
    match conclusion {
        Some("success" | "skipped" | "neutral") => BuildStatus::Success,
        Some("failure" | "timed_out") => BuildStatus::Failure,
        Some("cancelled") => BuildStatus::Stopped,
        Some("action_required" | "stale") => BuildStatus::Unstable,
        _ => BuildStatus::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const SHA: &str = "ea6e12b9fbf6da0a558f62e1dc6eaf9d52c22f74";

    fn run(status: &str, conclusion: Option<&str>) -> Value {
        json!({
            "id": 1, "name": "CI Build", "head_sha": SHA, "status": status,
            "conclusion": conclusion, "run_number": 123,
            "html_url": "https://github.com/o/r/actions/runs/1",
            "created_at": "2023-07-16T12:59:00Z",
            "run_started_at": "2023-07-16T13:00:00Z",
            "updated_at": "2023-07-16T13:01:00Z",
        })
    }

    #[test]
    fn a_run_becomes_a_build() {
        let (_, build) = read(&run("completed", Some("success"))).unwrap();
        assert_eq!(build.description, "CI Build #123 (success)");
        assert_eq!(build.status, BuildStatus::Success);
        assert_eq!(build.duration, Some(60_000));
        assert_eq!(build.start, 1_689_512_400_000);
        assert_eq!(build.commits[0].to_hex().as_str(), SHA);
        let (_, build) = read(&run("in_progress", None)).unwrap();
        assert_eq!(build.description, "CI Build #123 (in_progress)");
        assert_eq!(build.status, BuildStatus::InProgress);
    }

    #[test]
    fn statuses_and_conclusions_are_mapped() {
        use BuildStatus as S;
        for status in ["in_progress", "queued", "requested", "waiting", "pending"] {
            assert_eq!(map_status(Some(status), None), S::InProgress);
        }
        for (conclusion, expected) in [
            ("success", S::Success),
            ("failure", S::Failure),
            ("timed_out", S::Failure),
            ("cancelled", S::Stopped),
            ("action_required", S::Unstable),
            ("stale", S::Unstable),
            ("skipped", S::Success),
            ("neutral", S::Success),
            ("other", S::Unknown),
        ] {
            assert_eq!(map_status(Some("completed"), Some(conclusion)), expected);
        }
    }
}
