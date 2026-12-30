//! The logins of build servers, with git's credential helpers and nowhere else.
//!
//! Each server has a place of its own there, below a host that ends in `.invalid` (which no real
//! server can have): the login git uses for the repository on the same computer is never
//! touched, and the login of one server is never found for another.

use gitext_git::{
    CancelToken, Credential, GitRunner, credential_approve, credential_fill_at,
    credential_helper_configured, credential_reject,
};
use gitext_i18n::tr;

use super::client::Login;
use super::settings::{self, BuildSettings, ServerKind};

/// The user name that says the password is a token.
const TOKEN_USER: &str = "gitext-token";

/// Where the helpers keep the login of one server.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Place {
    pub(crate) host: String,
    pub(crate) path: String,
    /// The server as it is named to the user.
    pub(crate) server: String,
}

/// The server's address of the settings, or the one that is always used. `appveyor` and
/// `github` are where the public services are asked.
pub(crate) fn address<'a>(
    kind: ServerKind,
    settings: &'a BuildSettings,
    github: &'a str,
    appveyor: &'a str,
) -> &'a str {
    match kind {
        ServerKind::GitHubActions => match settings.get(settings::GITHUB_API) {
            "" => github,
            set => set,
        },
        ServerKind::GitLab => settings.get(settings::GITLAB_URL),
        ServerKind::Jenkins => settings.get(settings::JENKINS_URL),
        ServerKind::AppVeyor => appveyor,
        ServerKind::AzureDevOps => settings.get(settings::AZURE_URL),
        ServerKind::TeamCity => settings.get(settings::TEAMCITY_URL),
    }
}

/// `address` with the scheme the program assumes, `https`, if none was written.
pub(crate) fn with_scheme(address: &str) -> String {
    let address = address.trim().trim_end_matches('/');
    if address.is_empty() || address.contains("://") {
        address.to_owned()
    } else {
        format!("https://{}", address.trim_start_matches('/'))
    }
}

/// The place of the login of the server of `kind` at `address`. `None` if there is no server
/// to speak of.
pub(crate) fn place(kind: ServerKind, settings: &BuildSettings, address: &str) -> Option<Place> {
    let address = with_scheme(&settings::without_login(address));
    let (scheme, rest) = address.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    if !matches!(scheme.as_str(), "http" | "https")
        || authority.is_empty()
        || address.contains(|c: char| c.is_control() || c.is_whitespace() && path.is_empty())
    {
        return None;
    }
    let authority = authority.to_ascii_lowercase();
    // `[::1]:8080` and `host:8080`: the port stays one, a colon of the host becomes a dash.
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => (host, Some(port)),
        _ => (authority.as_str(), None),
    };
    let host = host.trim_matches(['[', ']']).replace(':', "-");
    let mut stored = format!("{}.{scheme}.{host}.gitext-build.invalid", kind.word());
    if let Some(port) = port {
        stored.push(':');
        stored.push_str(port);
    }
    let path = match kind {
        ServerKind::GitHubActions => format!(
            "{}/{}",
            settings.get(settings::GITHUB_OWNER),
            settings.get(settings::GITHUB_REPOSITORY)
        ),
        ServerKind::GitLab | ServerKind::AzureDevOps => path.trim_matches('/').to_owned(),
        ServerKind::AppVeyor => settings.get(settings::APPVEYOR_ACCOUNT).to_owned(),
        // As GE: one login for a server.
        ServerKind::Jenkins | ServerKind::TeamCity => String::new(),
    };
    Some(Place {
        host: stored,
        path: path.trim_matches('/').replace(char::is_whitespace, "%20"),
        server: format!("{scheme}://{authority}"),
    })
}

/// What the helpers have for `place`. git asks nobody.
pub(crate) fn fill(git: &GitRunner, place: &Place, cancel: &CancelToken) -> Option<Login> {
    let found = credential_fill_at(git, &place.host, &place.path, cancel).ok()??;
    let (user, password) = (found.username()?, found.password()?.to_owned());
    Some(if user == TOKEN_USER {
        Login::Token(password)
    } else {
        Login::Password {
            user: user.to_owned(),
            password,
        }
    })
}

fn credential(place: &Place, login: &Login) -> Option<Credential> {
    let (user, password) = match login {
        Login::Guest => return None,
        Login::Password { user, password } => (user.as_str(), password.as_str()),
        Login::Token(token) => (TOKEN_USER, token.as_str()),
    };
    Credential::at(&place.host, &place.path, user, password)
}

/// Hand `login` to the helpers. `Ok(false)` if none is configured, so that it is not kept.
pub(crate) fn store(git: &GitRunner, place: &Place, login: &Login) -> Result<bool, String> {
    let Some(credential) = credential(place, login) else {
        return Err(tr("The login cannot be stored: it holds a line break.").to_owned());
    };
    if !credential_helper_configured(git, &place.host).map_err(|e| e.to_string())? {
        return Ok(false);
    }
    credential_approve(git, &credential).map_err(|e| e.to_string())?;
    Ok(true)
}

/// Make the helpers forget what they have for `place`.
pub(crate) fn forget(git: &GitRunner, place: &Place) -> Result<(), String> {
    let cancel = CancelToken::new();
    let found =
        credential_fill_at(git, &place.host, &place.path, &cancel).map_err(|e| e.to_string())?;
    match found {
        Some(credential) => credential_reject(git, &credential).map_err(|e| e.to_string()),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_server_has_a_place_of_its_own() {
        let mut settings = BuildSettings::default();
        let jenkins = place(
            ServerKind::Jenkins,
            &settings,
            "http://CI.example.com:8080/j",
        )
        .unwrap();
        assert_eq!(
            jenkins.host,
            "jenkins.http.ci.example.com.gitext-build.invalid:8080"
        );
        assert_eq!(jenkins.path, "");
        assert_eq!(jenkins.server, "http://ci.example.com:8080");
        let secure = place(ServerKind::Jenkins, &settings, "ci.example.com:8080").unwrap();
        assert_ne!(secure.host, jenkins.host);
        settings.set(settings::GITHUB_OWNER, "o");
        settings.set(settings::GITHUB_REPOSITORY, "r");
        let github = place(
            ServerKind::GitHubActions,
            &settings,
            "https://api.github.com",
        );
        assert_eq!(github.unwrap().path, "o/r");
        let v6 = place(ServerKind::TeamCity, &settings, "http://[::1]:81").unwrap();
        assert_eq!(v6.host, "teamcity.http.--1.gitext-build.invalid:81");
        assert_eq!(place(ServerKind::Jenkins, &settings, ""), None);
        assert_eq!(place(ServerKind::Jenkins, &settings, "ftp://ci"), None);
        // A login written into the address is neither part of the server nor of its name.
        for address in ["me:SECRET@ci:8080", "//me:SECRET@ci:8080"] {
            let found = place(ServerKind::Jenkins, &settings, address).unwrap();
            assert_eq!(found.server, "https://ci:8080", "{address}");
            assert!(!format!("{found:?}").contains("SECRET"), "{address}");
        }
    }
}
