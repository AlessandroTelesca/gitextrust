//! One module for each build server: how it is asked and how its answers are read (GE's
//! `plugins/BuildServerIntegration`).

mod appveyor;
mod azure;
mod github;
mod gitlab;
mod jenkins;
pub(crate) mod teamcity;

pub(crate) use azure::definition_of_build;
pub(crate) use gitlab::project_id;

use std::collections::HashMap;

use gitext_git::ObjectId;

use super::client::{Fail, Login};
use super::model::BuildInfo;
use super::settings::{BuildSettings, ServerKind};
use crate::http::Cancel;

/// Lists are read page by page, this many at most.
pub(crate) const PAGES: usize = 50;

/// Where each build goes as soon as it is read.
pub(crate) type Emit<'a> = &'a mut dyn FnMut(BuildInfo);

/// A build server as the watcher asks it. Every call blocks.
pub(crate) trait Adapter {
    /// The builds that are not finished. Returns whether there is one in progress, which makes
    /// the watcher ask again soon.
    fn running(&mut self, emit: Emit<'_>) -> Result<bool, Fail>;

    /// The finished builds since `since` (milliseconds since the unix epoch), or all.
    fn finished(&mut self, since: Option<i64>, emit: Emit<'_>) -> Result<(), Fail>;
}

/// What an adapter is made of.
pub(crate) struct Setup<'a> {
    pub(crate) settings: &'a BuildSettings,
    /// The server's address, see [`super::login::address`].
    pub(crate) address: &'a str,
    pub(crate) login: &'a Login,
    pub(crate) cancel: &'a Cancel,
    /// What `{cRepoProject}` and `{cRepoShortName}` stand for, and the folder of the
    /// repository.
    pub(crate) names: &'a Names,
}

/// The names of the repository that settings may use.
#[derive(Clone, Debug, Default)]
pub(crate) struct Names {
    /// The folder before the repository in the remote's address.
    pub(crate) project: String,
    /// The repository in the remote's address.
    pub(crate) repository: String,
    /// The folder of the work tree.
    pub(crate) folder: String,
}

impl Names {
    /// GE's `ReplaceVariables`.
    pub(crate) fn replace(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for (variable, value) in [
            ("{cRepoProject}", &self.project),
            ("{cRepoShortName}", &self.repository),
        ] {
            if !value.trim().is_empty() {
                text = text.replace(variable, value);
            }
        }
        text
    }

    /// The project names of a `|` separated field; the folder's name if it is empty.
    pub(crate) fn projects(&self, field: &str) -> Vec<String> {
        let field = match field.trim() {
            "" => &self.folder,
            set => set,
        };
        self.replace(field)
            .split('|')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect()
    }
}

pub(crate) fn build(kind: ServerKind, setup: &Setup<'_>) -> Result<Box<dyn Adapter>, Fail> {
    Ok(match kind {
        ServerKind::GitHubActions => Box::new(github::GitHubActions::new(setup)?),
        ServerKind::GitLab => Box::new(gitlab::GitLab::new(setup)?),
        ServerKind::Jenkins => Box::new(jenkins::Jenkins::new(setup)?),
        ServerKind::AppVeyor => Box::new(appveyor::AppVeyor::new(setup)?),
        ServerKind::AzureDevOps => Box::new(azure::Azure::new(setup)?),
        ServerKind::TeamCity => Box::new(teamcity::TeamCity::new(setup)?),
    })
}

/// What of each commit was passed on last: a build goes on again only if the server changed it
/// later (GE's `_loadedItems`).
#[derive(Default)]
pub(crate) struct Newest(HashMap<ObjectId, i64>);

impl Newest {
    pub(crate) fn take(&mut self, id: ObjectId, updated: i64) -> bool {
        match self.0.get(&id) {
            Some(&old) if old >= updated => false,
            _ => {
                self.0.insert(id, updated);
                true
            }
        }
    }
}

/// The commit `text` names, if it is a full id.
pub(crate) fn object_id(text: &str) -> Option<ObjectId> {
    ObjectId::from_hex(text.trim().as_bytes())
}
