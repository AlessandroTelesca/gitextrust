//! Jenkins: the builds of one or more jobs, with their commits and test results.

use gitext_i18n::{tr, trf};
use std::collections::HashMap;

use regex::Regex;
use serde_json::Value;

use super::{Adapter, Emit, Setup, object_id};
use crate::build_server::client::{Fail, Login, Server, basic, text, unreadable, web_address};
use crate::build_server::login::with_scheme;
use crate::build_server::model::{BuildInfo, BuildStatus, format_duration};
use crate::build_server::settings::{JENKINS_IGNORE, JENKINS_PROJECT};
use crate::web::encode_path;

const BUILD_TREE: &str = "number,result,timestamp,url,actions[lastBuiltRevision[SHA1,branch[name]],\
                          totalCount,failCount,skipCount],building,duration";

struct Job {
    /// As the settings name it, with a `?m` for a multibranch pipeline.
    name: String,
    /// When its last build started; 0 or less: all of it is to be read.
    last: i64,
}

pub(super) struct Jenkins {
    server: Server,
    jobs: Vec<Job>,
    ignore: Option<Regex>,
}

/// The path and the query that ask for `job`: only when its last build started, or all of its
/// builds too.
fn request(job: &str, builds: bool) -> String {
    let (name, post) = match job.split_once('?') {
        Some((name, post)) => (name, Some(post.trim_end_matches('/'))),
        None => (job, None),
    };
    let mut tree = "lastBuild[timestamp]".to_owned();
    let mut depth = 1;
    match post {
        // A multibranch pipeline.
        Some("m") => {
            if builds {
                depth = 2;
                tree = format!("jobs[{tree},builds[{BUILD_TREE}]]");
            } else {
                tree = format!("jobs[{tree}]");
            }
        }
        // A tree of the user's own.
        Some(own) => tree = encode_path(own),
        None if builds => tree = format!("{tree},builds[{BUILD_TREE}]"),
        None => {}
    }
    let name = encode_path(name.trim_matches('/')).replace('#', "%23");
    format!("job/{name}/api/json?depth={depth}&tree={tree}")
}

/// The builds of an answer and when the newest started; 0 if it says nothing.
fn builds_of(answer: &Value) -> (i64, Vec<&Value>) {
    let mut newest = 0;
    let mut builds = Vec::new();
    if let Some(list) = answer["builds"].as_array() {
        builds.extend(list);
    } else if let Some(jobs) = answer["jobs"].as_array() {
        for job in jobs {
            builds.extend(job["builds"].as_array().into_iter().flatten());
            newest = newest.max(job["lastBuild"]["timestamp"].as_i64().unwrap_or(0));
        }
    }
    if newest == 0 {
        newest = answer["lastBuild"]["timestamp"].as_i64().unwrap_or(0);
    }
    (newest, builds)
}

/// One build; `None` for one of an ignored branch or one that cannot be read.
fn read(build: &Value, ignore: Option<&Regex>) -> Option<BuildInfo> {
    let id = text(&build["number"]).unwrap_or_default();
    let start = build["timestamp"].as_i64()?;
    let mut commits = Vec::new();
    let mut tests = String::new();
    for action in build["actions"].as_array().into_iter().flatten() {
        let revision = &action["lastBuiltRevision"];
        if !revision.is_null() {
            commits.push(object_id(revision["SHA1"].as_str()?)?);
            let ignored = revision["branch"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|b| {
                    let name = b["name"].as_str().unwrap_or_default();
                    !name.trim().is_empty() && ignore.is_some_and(|ignore| ignore.is_match(name))
                });
            if ignored {
                return None;
            }
        }
        if let Some(total) = action["totalCount"].as_i64().filter(|&total| total != 0) {
            let failed = action["failCount"].as_i64().unwrap_or(0);
            let skipped = action["skipCount"].as_i64().unwrap_or(0);
            tests = format!("{total} tests ({failed} failed, {skipped} skipped)");
        }
    }
    let running = build["building"].as_bool()?;
    let duration = if running {
        None
    } else {
        Some(build["duration"].as_i64()?)
    };
    // GE's names of the status.
    let (status, word) = match (running, build["result"].as_str()) {
        (true, _) => (BuildStatus::InProgress, "InProgress"),
        (false, Some("SUCCESS")) => (BuildStatus::Success, "Success"),
        (false, Some("FAILURE")) => (BuildStatus::Failure, "Failure"),
        (false, Some("UNSTABLE")) => (BuildStatus::Unstable, "Unstable"),
        (false, Some("ABORTED")) => (BuildStatus::Stopped, "Stopped"),
        (false, _) => (BuildStatus::Unknown, "Unknown"),
    };
    let description = format!("#{id} {} {tests} {word}", format_duration(duration));
    Some(BuildInfo {
        id,
        start,
        duration,
        status,
        description,
        tooltip: None,
        commits,
        url: web_address(&build["url"]),
        pull_request_url: None,
    })
}

fn completed(status: BuildStatus) -> bool {
    matches!(
        status,
        BuildStatus::Success | BuildStatus::Failure | BuildStatus::Unstable
    )
}

/// Whether a build of `new` status is to be shown for a commit that has one of `old` status in
/// the same answer: a completed one stays, one in progress goes before an aborted one.
fn better(new: BuildStatus, old: Option<BuildStatus>) -> bool {
    match old {
        None => true,
        Some(old) if completed(old) => false,
        Some(old) => {
            completed(new) || (old != BuildStatus::InProgress && new == BuildStatus::InProgress)
        }
    }
}

impl Jenkins {
    pub(super) fn new(setup: &Setup<'_>) -> Result<Self, Fail> {
        let address = with_scheme(setup.address);
        if address.is_empty() {
            return Err(Fail::Other(tr("the server URL is not set").to_owned()));
        }
        let mut headers = Vec::new();
        match setup.login {
            Login::Password { user, password } => {
                headers.push(("authorization", basic(user, password)));
            }
            Login::Token(token) => headers.push(("authorization", format!("Bearer {token}"))),
            Login::Guest => {}
        }
        let ignore = match setup.settings.get(JENKINS_IGNORE).trim() {
            "" => None,
            pattern => Some(Regex::new(pattern).map_err(|_| {
                Fail::Other(
                    tr("\"Ignore build for branch\" is not a regular expression").to_owned(),
                )
            })?),
        };
        let jobs = setup
            .names
            .projects(setup.settings.get(JENKINS_PROJECT))
            .into_iter()
            .map(|name| Job { name, last: -1 })
            .collect();
        Ok(Self {
            server: Server::new(&address, &headers, setup.cancel)?,
            jobs,
            ignore,
        })
    }

    /// What one job has that is new.
    fn job(
        server: &Server,
        ignore: Option<&Regex>,
        job: &mut Job,
        shown: &mut HashMap<gitext_git::ObjectId, BuildStatus>,
        emit: Emit<'_>,
    ) -> Result<bool, Fail> {
        // Only when the last build started is asked first: that costs the server little.
        if job.last > 0 {
            let (value, _) = server.json(&request(&job.name, false))?;
            if builds_of(&value).0 <= job.last {
                return Ok(false);
            }
        }
        let (value, _) = server.json(&request(&job.name, true))?;
        if !value.is_object() {
            return Err(unreadable());
        }
        let (newest, builds) = builds_of(&value);
        if newest <= 0 {
            return Ok(false);
        }
        job.last = newest;
        let mut running = false;
        for build in builds.into_iter().filter_map(|b| read(b, ignore)) {
            if build.status == BuildStatus::InProgress {
                running = true;
                // Ask for everything next time.
                job.last = 0;
            }
            let mut any = false;
            for &commit in &build.commits {
                if better(build.status, shown.get(&commit).copied()) {
                    any = true;
                    shown.insert(commit, build.status);
                }
            }
            if any {
                emit(build);
            }
        }
        Ok(running)
    }
}

impl Adapter for Jenkins {
    fn running(&mut self, emit: Emit<'_>) -> Result<bool, Fail> {
        let mut shown = HashMap::new();
        let mut running = false;
        let mut failed = None;
        for job in &mut self.jobs {
            match Self::job(&self.server, self.ignore.as_ref(), job, &mut shown, emit) {
                Ok(job_running) => running |= job_running,
                Err(Fail::NotFound(_)) => {
                    failed = Some(Fail::NotFound(trf(
                        "there is no job \"{0}\" on the server (404)",
                        &[&job.name],
                    )));
                }
                Err(fail) => return Err(fail),
            }
        }
        match failed {
            Some(fail) => Err(fail),
            None => Ok(running),
        }
    }

    /// Jenkins has one answer for both: all of it comes with the running ones.
    fn finished(&mut self, _since: Option<i64>, _emit: Emit<'_>) -> Result<(), Fail> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn fixture(name: &str) -> BuildInfo {
        let text = match name {
            "success" => include_str!(
                "../../../tests/fixtures/build_server/JenkinsResult_freestyle_success.json"
            ),
            "failure" => include_str!(
                "../../../tests/fixtures/build_server/JenkinsResult_freestyle_failure.json"
            ),
            "running" => include_str!(
                "../../../tests/fixtures/build_server/JenkinsResult_freestyle_running.json"
            ),
            "tests" => {
                include_str!("../../../tests/fixtures/build_server/JenkinsResult_with_tests.json")
            }
            _ => include_str!(
                "../../../tests/fixtures/build_server/JenkinsResult_with_branches.json"
            ),
        };
        let value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap();
        read(&value, None).unwrap()
    }

    // tests/.../JenkinsIntegration.Tests
    #[test]
    fn jenkins_answers_are_read() {
        let build = fixture("success");
        assert_eq!(build.id, "42");
        assert_eq!(build.status, BuildStatus::Success);
        assert_eq!(build.duration, Some(600_000));
        assert_eq!(
            build.commits[0].to_hex().as_str(),
            "d4295d591a45c67d812aa1c4fa17b6a0f2ea3114"
        );
        assert_eq!(
            build.url.as_deref(),
            Some("https://jenkins.example.com/job/my-project/42/")
        );
        assert_eq!(
            crate::fmt::format_civil(build.start / 1000, 0)[..4],
            *"2019"
        );
        assert!(build.description.starts_with("#42 10:00"));

        let build = fixture("failure");
        assert_eq!((build.id.as_str(), build.duration), ("43", Some(120_000)));
        assert_eq!(build.status, BuildStatus::Failure);
        assert_eq!(
            build.commits[0].to_hex().as_str(),
            "a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b0"
        );

        let build = fixture("running");
        assert_eq!(
            (build.status, build.duration),
            (BuildStatus::InProgress, None)
        );

        let build = fixture("tests");
        assert_eq!(build.status, BuildStatus::Unstable);
        for part in ["100 tests", "2 failed", "5 skipped"] {
            assert!(build.description.contains(part), "{}", build.description);
        }

        let build = fixture("branches");
        assert_eq!(
            build.commits[0].to_hex().as_str(),
            "e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2e3f4"
        );
    }

    #[test]
    fn builds_of_ignored_branches_are_left_out() {
        let value = json!({"number": 1, "timestamp": 1, "building": false, "duration": 1,
            "actions": [{"lastBuiltRevision": {"SHA1": "e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2e3f4",
                "branch": [{"name": "origin/wip/x"}]}}]});
        assert!(read(&value, Some(&Regex::new("wip/").unwrap())).is_none());
        assert!(read(&value, Some(&Regex::new("main").unwrap())).is_some());
    }

    #[test]
    fn completed_builds_of_a_commit_stay() {
        use BuildStatus as S;
        assert!(better(S::Stopped, None));
        assert!(!better(S::Success, Some(S::Failure)));
        assert!(better(S::Success, Some(S::InProgress)));
        assert!(better(S::InProgress, Some(S::Stopped)));
        assert!(!better(S::Stopped, Some(S::InProgress)));
    }

    #[test]
    fn jobs_and_multibranch_pipelines_are_asked() {
        assert_eq!(
            request("My Job", false),
            "job/My%20Job/api/json?depth=1&tree=lastBuild[timestamp]"
        );
        assert_eq!(
            request("folder/job/x?m", false),
            "job/folder/job/x/api/json?depth=1&tree=jobs[lastBuild[timestamp]]"
        );
        assert!(request("x?m", true).starts_with(
            "job/x/api/json?depth=2&tree=jobs[lastBuild[timestamp],builds[number,result,"
        ));
    }
}
