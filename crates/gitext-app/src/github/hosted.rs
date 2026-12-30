//! The remotes of a repository that are on GitHub (GE's `GetHostedRemotesForModule`): what the
//! pull request windows, "Add upstream remote" and the menu choose from.

use gitext_git::{GitRunner, Remote, list_remotes};

use super::remotes::{self, Slug};

/// The remote a fork's parent is added as (GE's `UpstreamConventionName`).
pub(crate) const UPSTREAM: &str = "upstream";

/// A remote on github.com or one of the Enterprise servers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HostedRemote {
    pub(crate) name: String,
    pub(crate) slug: Slug,
    /// Its address is `http(s)`, else ssh.
    pub(crate) https: bool,
}

/// The remotes of a repository, as far as GitHub is concerned.
#[derive(Clone, Debug, Default)]
pub(crate) struct Remotes {
    /// Those on GitHub, sorted by name.
    pub(crate) hosted: Vec<HostedRemote>,
    /// Every active remote.
    pub(crate) all: Vec<Remote>,
    /// The checked-out branch; `None` on a detached head.
    pub(crate) branch: Option<String>,
    /// The remote the checked-out branch belongs to.
    pub(crate) current: Option<String>,
    /// No working directory.
    pub(crate) bare: bool,
}

impl Remotes {
    pub(crate) fn hosted_by_name(&self, name: &str) -> Option<&HostedRemote> {
        self.hosted.iter().find(|r| r.name == name)
    }

    /// The remote of the current branch if it is on GitHub, else the first one.
    pub(crate) fn preferred(&self) -> Option<&HostedRemote> {
        let current = self.current.as_deref();
        current
            .and_then(|name| self.hosted_by_name(name))
            .or_else(|| self.hosted.first())
    }
}

/// The remote `name` on GitHub, by the address it is configured with (GE) or, where that is an
/// alias of `url.*.insteadOf`, the one git makes of it.
pub(crate) fn hosted(
    remote: &Remote,
    configured: Option<&str>,
    hosts: &[String],
) -> Option<HostedRemote> {
    [configured, Some(remote.fetch_url.as_str())]
        .into_iter()
        .flatten()
        .find_map(|url| {
            Some(HostedRemote {
                name: remote.name.clone(),
                slug: remotes::parse(url, hosts)?,
                https: url.trim().to_ascii_lowercase().starts_with("http"),
            })
        })
}

/// Read the remotes of the repository of `runner`. Runs git: not for the UI thread.
pub(crate) fn read(runner: &GitRunner, hosts: &[String]) -> Result<Remotes, String> {
    let all = list_remotes(runner).map_err(|e| e.to_string())?;
    let output = |args: &[&str]| -> Result<String, String> {
        let out = runner.run(args).map_err(|e| e.to_string())?;
        Ok(out.stdout_lossy())
    };
    let config = output(&["config", "-z", "--get-regexp", r"^remote\..*\.url$"])?;
    let configured: Vec<(&str, &str)> = config
        .split('\0')
        .filter_map(|entry| entry.split_once('\n'))
        .filter_map(|(key, url)| {
            let name = key.strip_prefix("remote.")?.strip_suffix(".url")?;
            Some((name, url))
        })
        .collect();
    // The first of several URLs is the one git fetches from.
    let url_of = |name: &str| configured.iter().find(|(n, _)| *n == name).map(|c| c.1);
    let branch = output(&["symbolic-ref", "--quiet", "HEAD"])?;
    let branch = branch.trim().strip_prefix("refs/heads/").map(str::to_owned);
    let current = match &branch {
        Some(branch) => {
            let key = format!("branch.{branch}.remote");
            let remote = output(&["config", "--get", &key])?;
            Some(remote.trim().to_owned()).filter(|r| !r.is_empty())
        }
        None => None,
    };
    let bare = output(&["rev-parse", "--is-bare-repository"])?;
    Ok(Remotes {
        hosted: all
            .iter()
            .filter_map(|r| hosted(r, url_of(&r.name), hosts))
            .collect(),
        all,
        branch,
        current,
        bare: bare.starts_with("true"),
    })
}
