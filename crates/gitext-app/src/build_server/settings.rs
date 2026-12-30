//! The build server settings of one repository on this machine. They live in the program's own
//! folder, `build-servers/<hash of the repository>/build-server.txt`, never in the repository:
//! what a repository brings along (`GitExtensions.settings`) only fills in the settings page,
//! and no server is asked before the user switched integration on there.
//!
//! No password or token is in here; those are with git's credential helpers.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::build_server::xml;
use crate::config::{ConfigDir, Line, Prefs};

/// The build servers, under GE's names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ServerKind {
    GitHubActions,
    GitLab,
    Jenkins,
    AppVeyor,
    AzureDevOps,
    TeamCity,
}

impl ServerKind {
    pub(crate) const ALL: [ServerKind; 6] = [
        Self::GitHubActions,
        Self::GitLab,
        Self::Jenkins,
        Self::AppVeyor,
        Self::AzureDevOps,
        Self::TeamCity,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::GitHubActions => "GitHub Actions",
            Self::GitLab => "Gitlab",
            Self::Jenkins => "Jenkins",
            Self::AppVeyor => "AppVeyor",
            Self::AzureDevOps => "Azure DevOps and Team Foundation Server (since TFS2015)",
            Self::TeamCity => "TeamCity",
        }
    }

    /// A short word for file and host names.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::GitHubActions => "github-actions",
            Self::GitLab => "gitlab",
            Self::Jenkins => "jenkins",
            Self::AppVeyor => "appveyor",
            Self::AzureDevOps => "azure-devops",
            Self::TeamCity => "teamcity",
        }
    }

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }

    /// The keys of this server's fields.
    pub(crate) fn keys(self) -> &'static [&'static str] {
        match self {
            Self::GitHubActions => &[GITHUB_API, GITHUB_OWNER, GITHUB_REPOSITORY],
            Self::GitLab => &[GITLAB_URL, GITLAB_PROJECT, GITLAB_PAGES],
            Self::Jenkins => &[JENKINS_URL, JENKINS_PROJECT, JENKINS_IGNORE],
            Self::AppVeyor => &[APPVEYOR_ACCOUNT, APPVEYOR_PROJECT, APPVEYOR_TESTS],
            Self::AzureDevOps => &[AZURE_URL, AZURE_DEFINITION, AZURE_REPOSITORY],
            Self::TeamCity => &[
                TEAMCITY_URL,
                TEAMCITY_PROJECT,
                TEAMCITY_FILTER,
                TEAMCITY_GUEST,
            ],
        }
    }
}

pub(crate) const GITHUB_API: &str = "GitHubActions.GitHubActionsApiUrl";
pub(crate) const GITHUB_OWNER: &str = "GitHubActions.GitHubActionsOwner";
pub(crate) const GITHUB_REPOSITORY: &str = "GitHubActions.GitHubActionsRepository";
pub(crate) const GITLAB_URL: &str = "Gitlab.InstanceUrl";
pub(crate) const GITLAB_PROJECT: &str = "Gitlab.ProjectId";
pub(crate) const GITLAB_PAGES: &str = "Gitlab.PagesLimit";
pub(crate) const JENKINS_URL: &str = "Jenkins.BuildServerUrl";
pub(crate) const JENKINS_PROJECT: &str = "Jenkins.ProjectName";
pub(crate) const JENKINS_IGNORE: &str = "Jenkins.IgnoreBuildBranch";
pub(crate) const APPVEYOR_ACCOUNT: &str = "AppVeyor.AppVeyorAccountName";
pub(crate) const APPVEYOR_PROJECT: &str = "AppVeyor.AppVeyorProjectName";
pub(crate) const APPVEYOR_TESTS: &str = "AppVeyor.AppVeyorLoadTestsResults";
pub(crate) const AZURE_URL: &str = "AzureDevOps.ProjectUrl";
pub(crate) const AZURE_DEFINITION: &str = "AzureDevOps.BuildDefinitionNameFilter";
pub(crate) const AZURE_REPOSITORY: &str = "AzureDevOps.RepositoryName";
pub(crate) const TEAMCITY_URL: &str = "TeamCity.BuildServerUrl";
pub(crate) const TEAMCITY_PROJECT: &str = "TeamCity.ProjectName";
pub(crate) const TEAMCITY_FILTER: &str = "TeamCity.BuildIdFilter";
pub(crate) const TEAMCITY_GUEST: &str = "TeamCity.LogAsGuest";

/// The keys that hold an address.
const ADDRESSES: [&str; 5] = [GITHUB_API, GITLAB_URL, JENKINS_URL, AZURE_URL, TEAMCITY_URL];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BuildSettings {
    /// Which repository this is about; checked when it is read.
    pub(crate) repository: String,
    pub(crate) kind: Option<ServerKind>,
    /// "Enable build server integration": only with this a server is asked.
    pub(crate) enabled: bool,
    /// "Show build result page": the "Build Report" tab.
    pub(crate) show_report: bool,
    /// The login git's credential helpers have for the server is used.
    pub(crate) use_login: bool,
    values: BTreeMap<&'static str, String>,
}

/// An address as it may be stored: without a user or password written into it.
pub(crate) fn without_login(address: &str) -> String {
    let address = address.trim();
    let Some((scheme, rest)) = address.split_once("://") else {
        return address.to_owned();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    format!("{scheme}://{authority}{path}")
}

impl BuildSettings {
    pub(crate) fn get(&self, key: &str) -> &str {
        self.values.get(key).map_or("", String::as_str)
    }

    pub(crate) fn set(&mut self, key: &'static str, value: impl Into<String>) {
        let value = value.into();
        if value.is_empty() {
            self.values.remove(key);
        } else {
            self.values.insert(key, value);
        }
    }

    pub(crate) fn is_on(&self, key: &str) -> bool {
        self.get(key) == "true"
    }

    /// The server to ask, if integration is on.
    pub(crate) fn active(&self) -> Option<ServerKind> {
        self.kind.filter(|_| self.enabled)
    }

    /// The fields without blanks around them and without logins in the addresses.
    pub(crate) fn tidy(&mut self) {
        let keys: Vec<&'static str> = self.values.keys().copied().collect();
        for key in keys {
            let value = self.get(key).trim();
            let value = if ADDRESSES.contains(&key) {
                without_login(value)
            } else {
                value.to_owned()
            };
            self.set(key, value);
        }
    }

    /// The folder of the settings of the repository whose git folder is `common_dir`.
    fn folder(config: &ConfigDir, common_dir: &Path) -> ConfigDir {
        // FNV-1a: the same in every version of the program.
        let hash = common_dir
            .as_os_str()
            .as_encoded_bytes()
            .iter()
            .fold(0xcbf2_9ce4_8422_2325_u64, |hash, &byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
            });
        let path: PathBuf = config
            .path()
            .join("build-servers")
            .join(format!("{hash:016x}"));
        ConfigDir::new(path)
    }

    /// The saved settings of a repository; defaults, all off, if there are none.
    pub(crate) fn of(config: &ConfigDir, common_dir: &Path) -> std::io::Result<Self> {
        let name = common_dir.to_string_lossy();
        let saved = Self::try_load(&Self::folder(config, common_dir))?;
        Ok(if saved.repository == name {
            saved
        } else {
            Self {
                repository: name.into_owned(),
                ..Default::default()
            }
        })
    }

    /// Save what differs from `before`.
    pub(crate) fn store(
        &self,
        before: &Self,
        config: &ConfigDir,
        common_dir: &Path,
    ) -> std::io::Result<()> {
        let folder = Self::folder(config, common_dir);
        // A new file also needs the lines that did not change since `before`.
        let on_disk = Self::try_load(&folder)?;
        let before = if on_disk.repository == self.repository {
            before
        } else {
            &Self::default()
        };
        std::fs::create_dir_all(folder.path())?;
        self.save(&folder, before)
    }

    /// What the `GitExtensions.settings` file of a work tree says about the build server, to
    /// fill in the page with: never switched on, and an `http` address becomes `https`, as
    /// the user did not write it.
    pub(crate) fn from_tracked(work_tree: &Path) -> Option<Self> {
        let file = work_tree.join("GitExtensions.settings");
        let size = std::fs::metadata(&file).ok()?.len();
        if size > 1024 * 1024 {
            return None;
        }
        let root = xml::parse(&std::fs::read_to_string(file).ok()?)?;
        let mut found: BTreeMap<String, String> = BTreeMap::new();
        for item in root.all("item") {
            let text = |name: &str| Some(item.child(name)?.child("string")?.text.clone());
            if let (Some(key), Some(value)) = (text("key"), text("value")) {
                found.insert(key, value);
            }
        }
        let kind = ServerKind::from_name(found.get("BuildServer.Type")?)?;
        let mut settings = Self {
            kind: Some(kind),
            show_report: found
                .get("BuildServer.ShowBuildResultPage")
                .is_some_and(|v| v.eq_ignore_ascii_case("true")),
            ..Default::default()
        };
        for &key in kind.keys() {
            // GE writes `BuildServer.<type name>.<field>`.
            let field = key.rsplit_once('.').map_or(key, |(_, field)| field);
            let ge = format!("BuildServer.{}.{}", kind.name(), field);
            if let Some(value) = found.get(&ge) {
                let mut value = value.clone();
                if ADDRESSES.contains(&key) && value.to_ascii_lowercase().starts_with("http://") {
                    value = format!("https://{}", &value[7..]);
                }
                settings.set(key, value);
            }
        }
        settings.tidy();
        Some(settings)
    }
}

fn line(value: &str) -> Vec<String> {
    (!value.is_empty())
        .then(|| value.to_owned())
        .into_iter()
        .collect()
}

fn flag(on: bool) -> Vec<String> {
    vec![if on { "true" } else { "false" }.to_owned()]
}

impl Prefs for BuildSettings {
    const FILE: &'static str = "build-server.txt";

    fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for text in text.lines() {
            let Some((key, value)) = text.split_once('=') else {
                continue;
            };
            let on = value.trim() == "true";
            match key.trim() {
                "repository" => value.clone_into(&mut settings.repository),
                "BuildServer.Type" => settings.kind = ServerKind::from_name(value.trim()),
                "BuildServer.EnableIntegration" => settings.enabled = on,
                "BuildServer.ShowBuildResultPage" => settings.show_report = on,
                "use_login" => settings.use_login = on,
                key => {
                    let known = ServerKind::ALL
                        .iter()
                        .flat_map(|k| k.keys())
                        .find(|k| **k == key);
                    if let Some(&key) = known {
                        settings.set(key, value.trim());
                    }
                }
            }
        }
        settings
    }

    fn lines(&self) -> Vec<Line> {
        let mut lines = vec![
            ("repository", line(&self.repository)),
            (
                "BuildServer.Type",
                line(self.kind.map_or("", ServerKind::name)),
            ),
            ("BuildServer.EnableIntegration", flag(self.enabled)),
            ("BuildServer.ShowBuildResultPage", flag(self.show_report)),
            ("use_login", flag(self.use_login)),
        ];
        for &key in ServerKind::ALL.iter().flat_map(|k| k.keys()) {
            lines.push((key, line(self.get(key))));
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_in_an_address_is_not_kept() {
        assert_eq!(
            without_login(" https://user:secret@ci.example.com:8080/a@b "),
            "https://ci.example.com:8080/a@b"
        );
        assert_eq!(without_login("ci.example.com"), "ci.example.com");
    }

    #[test]
    fn settings_round_trip() {
        let mut settings = BuildSettings {
            repository: "/r/.git".to_owned(),
            kind: Some(ServerKind::TeamCity),
            enabled: true,
            show_report: true,
            use_login: false,
            ..Default::default()
        };
        settings.set(TEAMCITY_URL, "https://ci");
        settings.set(TEAMCITY_FILTER, "a=b|c");
        let text: String = settings
            .lines()
            .iter()
            .flat_map(|(k, v)| v.iter().map(move |v| format!("{k}={v}\n")))
            .collect();
        assert_eq!(BuildSettings::parse(&text), settings);
    }

    #[test]
    fn a_tracked_file_only_fills_in() {
        let dir = std::env::temp_dir().join(format!("gitext-build-tracked-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let item = |k: &str, v: &str| {
            format!(
                "<item><key><string>{k}</string></key><value><string>{v}</string></value></item>"
            )
        };
        let xml = format!(
            "<?xml version=\"1.0\"?><dictionary>{}{}{}{}</dictionary>",
            item("BuildServer.Type", "Jenkins"),
            item("BuildServer.EnableIntegration", "true"),
            item("BuildServer.Jenkins.BuildServerUrl", "http://u:p@ci:8080"),
            item("BuildServer.Jenkins.ProjectName", "a|b"),
        );
        std::fs::write(dir.join("GitExtensions.settings"), xml).unwrap();
        let settings = BuildSettings::from_tracked(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(settings.kind, Some(ServerKind::Jenkins));
        assert!(!settings.enabled);
        assert_eq!(settings.get(JENKINS_URL), "https://ci:8080");
        assert_eq!(settings.get(JENKINS_PROJECT), "a|b");
    }
}
