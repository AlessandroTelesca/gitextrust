//! What the addresses of remotes and of build pages tell: GE's `GitHubRemoteParser`,
//! `GitlabRemoteParser`, `AzureDevOpsRemoteParser`, `ProjectUrlHelper` and the auto detectors.
//! Nothing here asks anybody.

use std::sync::LazyLock;

use regex::{Captures, Regex};

use crate::github::remotes;

macro_rules! regex {
    ($name:ident, $pattern:expr) => {
        static $name: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($pattern).expect("a fixed pattern"));
    };
}

regex!(
    GITLAB_HTTPS,
    r"https?://(?<host>[^/@]+)/(?<owner>.+)/(?<repo>[\w_\.\-]+)(?:\.git)?"
);
regex!(
    GITLAB_SSH,
    r"git(?:@|://)(?<host>[^/]+)[:/](?<owner>[^/]+)/(?<repo>[\w_\.\-]+)\.git"
);

regex!(
    AZURE_HTTPS,
    r"^https://[^@]*@dev\.azure\.com/(?<owner>[^/]*)/(?<project>[^/]*)/_git/(?<repo>.*)$"
);
regex!(
    AZURE_SSH,
    r"^git@ssh\.dev\.azure\.com:v\d/(?<owner>[^/]*)/(?<project>[^/]*)/(?<repo>.*)$"
);
regex!(
    VSTS_HTTPS,
    r"^https://(?<owner>[^.]*)\.visualstudio\.com(?:/DefaultCollection)?/(?<project>[^/]*)/_git/(?<repo>.*)$"
);
regex!(
    VSTS_SSH,
    r"^[^@]*@vs-ssh\.visualstudio\.com:v\d/(?<owner>[^/]*)/(?<project>[^/]*)/(?<repo>.*)$"
);

/// Owner and repository of a remote on github.com.
pub(crate) fn github(url: &str) -> Option<(String, String)> {
    let slug = remotes::parse(url, &[])?;
    Some((slug.owner, slug.name))
}

/// Host (with port), namespace and repository of a remote of a GitLab server.
pub(crate) fn gitlab(url: &str) -> Option<(String, String, String)> {
    let found = [&GITLAB_HTTPS, &GITLAB_SSH]
        .into_iter()
        .find_map(|r| r.captures(url))?;
    Some((
        found["host"].to_owned(),
        found["owner"].to_owned(),
        found["repo"].replace(".git", ""),
    ))
}

/// The project page and the repository name of a remote on Azure DevOps.
pub(crate) fn azure(url: &str) -> Option<(String, String)> {
    let found = [&AZURE_HTTPS, &AZURE_SSH, &VSTS_HTTPS, &VSTS_SSH]
        .into_iter()
        .find_map(|r| r.captures(url))?;
    let (owner, project) = (&found["owner"], &found["project"]);
    let lower = url.to_ascii_lowercase();
    let page = if lower.contains("dev.azure.com") {
        format!("https://dev.azure.com/{owner}/{project}")
    } else {
        format!("https://{owner}.visualstudio.com/{project}")
    };
    Some((page, found["repo"].to_owned()))
}

type Convert = fn(&Captures<'_>) -> String;

fn group<'a>(found: &Captures<'a>, name: &str) -> &'a str {
    found.name(name).map_or("", |m| m.as_str())
}

fn convert(value: &str, lookup: &[(&Regex, Convert)]) -> Option<String> {
    lookup
        .iter()
        .find_map(|(regex, convert)| regex.captures(value).map(|found| convert(&found)))
}

regex!(
    PROJECT_VSTS_HTTPS,
    r"^(?<prot>(?:http|https))://(?<user>[^.@]+)(?:@[^.]*)?\.visualstudio\.com(?<port>:\d*)?(?:/DefaultCollection)?(?<project>(/[^/]+)?/[^/]+)/_(git|ssh)/(.+)$"
);
regex!(
    PROJECT_VSTS_SSH,
    r"^(?<user>[^.@]+)@vs-ssh\.visualstudio.com:v3(?:/[^/]*)?(?<project>/[^/]+)"
);
regex!(
    PROJECT_AZURE_HTTPS,
    r"^(?<prot>(?:http|https))://(?:[^.@]+@)?dev\.azure\.com(?<port>:\d*)?(?<project>(?:/[^/]+)?/[^/]+)/_(?:git|ssh)/(?:.+)$"
);
regex!(
    PROJECT_AZURE_SSH,
    r"^[^.@]+@ssh\.dev\.azure\.com:v3(?<project>(?:/[^/]+)?/[^/]+)"
);
regex!(
    PROJECT_TFS_SECONDARY,
    r"^(?<instanceurl>(?:http|https)://[^/]+(?::\d*)?(?:/[^/]+)+/DefaultCollection)(?<project>/[^/]+)/_(?:git|ssh)"
);
regex!(
    PROJECT_TFS_MAIN,
    r"^(?<instanceurl>(?:http|https)://[^/]+(?::\d*)?(?:/[^/]+)+/DefaultCollection)/_(?:git|ssh)(?<project>/[^/]+)"
);

/// The project page of an Azure DevOps or TFS repository address (`ProjectUrlHelper`).
pub(crate) fn azure_project(url: &str) -> Option<String> {
    let on_premise: Convert = |m| format!("{}{}", group(m, "instanceurl"), group(m, "project"));
    let lookup: [(&Regex, Convert); 6] = [
        (&PROJECT_VSTS_HTTPS, |m| {
            format!(
                "{}://{}.visualstudio.com{}{}",
                group(m, "prot"),
                group(m, "user"),
                group(m, "port"),
                group(m, "project")
            )
        }),
        (&PROJECT_VSTS_SSH, |m| {
            format!(
                "https://{}.visualstudio.com{}",
                group(m, "user"),
                group(m, "project")
            )
        }),
        (&PROJECT_AZURE_HTTPS, |m| {
            format!(
                "{}://dev.azure.com{}{}",
                group(m, "prot"),
                group(m, "port"),
                group(m, "project")
            )
        }),
        (&PROJECT_AZURE_SSH, |m| {
            format!("https://dev.azure.com{}", group(m, "project"))
        }),
        (&PROJECT_TFS_SECONDARY, on_premise),
        (&PROJECT_TFS_MAIN, on_premise),
    ];
    convert(url, &lookup)
}

regex!(
    TOKEN_VSTS,
    r"^(?<instanceurl>(?:http|https)://[^.@]+(?:@[^.]*)?\.visualstudio\.com(?::\d*)?)"
);
regex!(
    TOKEN_AZURE,
    r"^(?<instanceurl>(?:http|https)://dev\.azure\.com(?::\d*)?/[^/]+)"
);
regex!(
    TOKEN_TFS,
    r"^(?<instanceurl>(?:http|https)://[^/]+(?::\d*)?(?:/[^/]+)+)/[^/]+"
);

/// Where the personal access tokens of a project's server are made.
pub(crate) fn azure_token_page(project: &str) -> Option<String> {
    let page: Convert = |m| format!("{}/_details/security/tokens", group(m, "instanceurl"));
    let lookup: [(&Regex, Convert); 3] = [
        (&TOKEN_VSTS, page),
        (&TOKEN_AZURE, page),
        (&TOKEN_TFS, page),
    ];
    convert(project, &lookup)
}

regex!(
    AZURE_BUILD,
    r"^(?<projecturl>(?:http|https)://[^/]+(?::\d*)?(?:/[^/]+)+)/_build.*(?:&|\?)buildId=(?<buildid>\d+)"
);

/// The project page and the build of the address of a build result.
pub(crate) fn azure_build(url: &str) -> Option<(String, i32)> {
    let found = AZURE_BUILD.captures(url)?;
    let build = found["buildid"].parse().ok()?;
    Some((found["projecturl"].to_owned(), build))
}

regex!(QUERY_PART, r"(\?|&)(?<name>[^=&?]+)=(?<value>[^&#]+)");

/// The `buildTypeId` of the address of a TeamCity build page.
pub(crate) fn teamcity_build_type(url: &str) -> Option<String> {
    QUERY_PART
        .captures_iter(url)
        .find(|c| &c["name"] == "buildTypeId")
        .map(|c| c["value"].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    // tests/.../GitlabIntegration.Tests/GitlabRemoteParserTests.cs
    #[test]
    fn gitlab_com_remotes() {
        for url in [
            "https://gitlab.com/owner/repo.git/",
            "http://gitlab.com/owner/repo.git/",
            "https://gitlab.com/owner/repo/",
            "ssh://git@gitlab.com/owner/repo.git/",
            "git@gitlab.com/owner/repo.git/",
        ] {
            let found = gitlab(url).expect(url);
            let found = (found.0.as_str(), found.1.as_str(), found.2.as_str());
            assert_eq!(found, ("gitlab.com", "owner", "repo"), "{url}");
        }
    }

    #[test]
    fn self_hosted_gitlab_remotes() {
        for (url, host) in [
            ("https://example.com/owner/repo.git/", "example.com"),
            (
                "http://gitlab.example.com/owner/repo.git/",
                "gitlab.example.com",
            ),
            ("https://repo.example.com/owner/repo/", "repo.example.com"),
            ("https://192.168.1.11/owner/repo/", "192.168.1.11"),
            (
                "https://repo.192.168.1.11:5896/owner/repo/",
                "repo.192.168.1.11:5896",
            ),
        ] {
            let found = gitlab(url).expect(url);
            let found = (found.0.as_str(), found.1.as_str(), found.2.as_str());
            assert_eq!(found, (host, "owner", "repo"), "{url}");
        }
        assert_eq!(
            gitlab("https://owner@dev.bad.com/owner/project/_git/repo"),
            None
        );
        let (host, owner, repo) =
            gitlab("https://dev.bad.com/groupname/groupname/repo.git").unwrap();
        assert_eq!(
            (host.as_str(), owner.as_str(), repo.as_str()),
            ("dev.bad.com", "groupname/groupname", "repo")
        );
    }

    #[test]
    fn github_remotes() {
        for url in [
            "https://github.com/gitextensions/gitextensions.git",
            "https://user@github.com/gitextensions/gitextensions",
            "git@github.com:gitextensions/gitextensions.git",
            "ssh://git@github.com/gitextensions/gitextensions",
        ] {
            let (owner, repo) = github(url).expect(url);
            assert_eq!(
                (owner.as_str(), repo.as_str()),
                ("gitextensions", "gitextensions")
            );
        }
        assert_eq!(github("https://gitlab.com/owner/repo.git"), None);
        assert_eq!(github("/srv/git/repo.git"), None);
    }

    #[test]
    fn azure_remotes() {
        for (url, page) in [
            (
                "https://org@dev.azure.com/org/project/_git/repo",
                "https://dev.azure.com/org/project",
            ),
            (
                "git@ssh.dev.azure.com:v3/org/project/repo",
                "https://dev.azure.com/org/project",
            ),
            (
                "https://org.visualstudio.com/DefaultCollection/project/_git/repo",
                "https://org.visualstudio.com/project",
            ),
            (
                "org@vs-ssh.visualstudio.com:v3/org/project/repo",
                "https://org.visualstudio.com/project",
            ),
        ] {
            let found = azure(url).expect(url);
            assert_eq!(
                (found.0.as_str(), found.1.as_str()),
                (page, "repo"),
                "{url}"
            );
        }
        assert_eq!(azure("https://github.com/org/repo"), None);
    }

    // tests/.../AzureDevOpsIntegration.Tests/ProjectUrlHelperTests.cs
    #[test]
    fn project_pages_of_azure_remotes() {
        const VS: &str = "visualstudio.com";
        for (url, page) in [
            (
                format!("https://user.{VS}/DefaultCollection/MyProject/_git/MyProject"),
                format!("https://user.{VS}/MyProject"),
            ),
            (
                format!("http://user.{VS}/DefaultCollection/MyProject/_git/MyProject"),
                format!("http://user.{VS}/MyProject"),
            ),
            (
                format!("https://user.{VS}/MyProject/_git/MyProject"),
                format!("https://user.{VS}/MyProject"),
            ),
            (
                format!("http://user.{VS}/MyProject/_git/MyProject"),
                format!("http://user.{VS}/MyProject"),
            ),
            (
                format!("user@vs-ssh.{VS}:v3/user/MyProject/MyProject"),
                format!("https://user.{VS}/MyProject"),
            ),
            (
                "https://user@dev.azure.com/user/MyProject/_git/MyProject".to_owned(),
                "https://dev.azure.com/user/MyProject".to_owned(),
            ),
            (
                "http://user@dev.azure.com/user/MyProject/_git/MyProject".to_owned(),
                "http://dev.azure.com/user/MyProject".to_owned(),
            ),
            (
                "git@ssh.dev.azure.com:v3/user/MyProject/MyProject".to_owned(),
                "https://dev.azure.com/user/MyProject".to_owned(),
            ),
            (
                "https://somehost:8080/tfs/DefaultCollection/_git/MyProject".to_owned(),
                "https://somehost:8080/tfs/DefaultCollection/MyProject".to_owned(),
            ),
            (
                "http://somehost:8080/tfs/DefaultCollection/_git/MyProject".to_owned(),
                "http://somehost:8080/tfs/DefaultCollection/MyProject".to_owned(),
            ),
            (
                "https://somehost:8080/tfs/DefaultCollection/MyProject/_git/SecondaryRepo"
                    .to_owned(),
                "https://somehost:8080/tfs/DefaultCollection/MyProject".to_owned(),
            ),
            (
                "http://somehost:8080/tfs/DefaultCollection/MyProject/_git/SecondaryRepo"
                    .to_owned(),
                "http://somehost:8080/tfs/DefaultCollection/MyProject".to_owned(),
            ),
        ] {
            assert_eq!(azure_project(&url), Some(page), "{url}");
        }
        for url in [
            "",
            "notAurl",
            "https://www.google.de",
            "https://github.com/example/project.git",
            "git@github.com:example/project.git",
            "https://user@bitbucket.org/example/project.git",
            "git@bitbucket.org:example/project.git",
        ] {
            assert_eq!(azure_project(url), None, "{url}");
        }
    }

    #[test]
    fn token_pages_of_azure_projects() {
        for (project, page) in [
            (
                "https://user.visualstudio.com/MyProject",
                "https://user.visualstudio.com/_details/security/tokens",
            ),
            (
                "http://user.visualstudio.com/MyProject",
                "http://user.visualstudio.com/_details/security/tokens",
            ),
            (
                "https://dev.azure.com/user/MyProject",
                "https://dev.azure.com/user/_details/security/tokens",
            ),
            (
                "http://dev.azure.com/user/MyProject",
                "http://dev.azure.com/user/_details/security/tokens",
            ),
            (
                "https://somehost:8080/tfs/DefaultCollection/MyProject",
                "https://somehost:8080/tfs/DefaultCollection/_details/security/tokens",
            ),
            (
                "http://somehost:8080/tfs/DefaultCollection/MyProject",
                "http://somehost:8080/tfs/DefaultCollection/_details/security/tokens",
            ),
        ] {
            assert_eq!(azure_token_page(project).as_deref(), Some(page));
        }
        for bad in ["", "notAurl", "https://www.google.de"] {
            assert_eq!(azure_token_page(bad), None, "{bad}");
        }
    }

    #[test]
    fn build_pages_of_azure() {
        for (url, project, build) in [
            (
                "https://user.visualstudio.com/MyProject/_build/results?buildId=42&view=results",
                "https://user.visualstudio.com/MyProject",
                42,
            ),
            (
                "http://dev.azure.com/user/MyProject/_build/results?buildId=42&view=results",
                "http://dev.azure.com/user/MyProject",
                42,
            ),
            (
                "https://somehost:8080/tfs/DefaultCollection/MyProject/_build/index?buildId=1&view=summary",
                "https://somehost:8080/tfs/DefaultCollection/MyProject",
                1,
            ),
            (
                "http://somehost:8080/tfs/DefaultCollection/MyProject/_build/index?buildId=987&view=summary",
                "http://somehost:8080/tfs/DefaultCollection/MyProject",
                987,
            ),
        ] {
            assert_eq!(azure_build(url), Some((project.to_owned(), build)), "{url}");
        }
        for bad in ["", "notAurl", "https://www.google.de"] {
            assert_eq!(azure_build(bad), None, "{bad}");
        }
    }

    #[test]
    fn build_type_of_a_teamcity_page() {
        let url = "http://ci/viewLog.html?buildId=7&buildTypeId=Git_Build&tab=x";
        assert_eq!(teamcity_build_type(url).as_deref(), Some("Git_Build"));
        assert_eq!(teamcity_build_type("http://ci/?buildId=7"), None);
    }
}
