//! Which remotes are GitHub's, by their URL (`GitHubRemoteParser`), and which URLs and names
//! from a server may be given to git.

/// Where github.com's repositories are, under either of its other names.
pub(crate) const GITHUB: &str = "github.com";

/// A repository on GitHub or a GitHub Enterprise server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Slug {
    /// `github.com`, or an Enterprise host, lower case, with the port if its web pages have one.
    pub(crate) host: String,
    pub(crate) owner: String,
    pub(crate) name: String,
}

impl Slug {
    pub(crate) fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    /// Whether both are the same repository: GitHub ignores case.
    pub(crate) fn is(&self, other: &Slug) -> bool {
        self.host == other.host
            && self.owner.eq_ignore_ascii_case(&other.owner)
            && self.name.eq_ignore_ascii_case(&other.name)
    }
}

/// An account or organisation name that may be put into an address or used as a remote name.
pub(crate) fn valid_owner(owner: &str) -> bool {
    !owner.is_empty()
        && !owner.starts_with('-')
        && owner
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A repository name that may be put into an address.
pub(crate) fn valid_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// A branch name from a server that may be put into a refspec or shown in a box: what
/// `git check-ref-format --branch` takes, and nothing that reads as an option or a full ref.
pub(crate) fn valid_branch(name: &str) -> bool {
    let bad =
        |c: char| c.is_control() || matches!(c, ' ' | '~' | '^' | ':' | '?' | '*' | '[' | '\\');
    !matches!(name, "" | "@" | "HEAD")
        && !name.starts_with(['-', '+'])
        && !name.starts_with("refs/")
        && !name.ends_with('.')
        && !name.contains("..")
        && !name.contains("@{")
        && !name.contains(bad)
        && name
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
}

/// `url` as scheme (`ssh` for the `user@host:path` form), host with port, and path.
fn split(url: &str) -> Option<(String, &str, &str)> {
    if let Some((scheme, rest)) = url.split_once("://") {
        let (authority, path) = rest.split_once('/')?;
        let server = authority.rsplit_once('@').map_or(authority, |(_, s)| s);
        return Some((scheme.to_ascii_lowercase(), server, path));
    }
    // `[user@]host:path`, as git tells it from a local path: no `/` before the `:`.
    let (server, path) = url.split_once(':')?;
    if server.contains('/') || path.starts_with(':') {
        return None;
    }
    let host = server.rsplit_once('@').map_or(server, |(_, h)| h);
    Some(("ssh".to_owned(), host, path))
}

/// The configured host that `server` (`host[:port]`) of a URL of `scheme` stands for.
fn known_host(scheme: &str, server: &str, hosts: &[String]) -> Option<String> {
    let server = server.to_ascii_lowercase();
    let web = matches!(scheme, "https" | "http");
    let (host, port) = match server.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => (host, Some(port)),
        _ => (server.as_str(), None),
    };
    if matches!(host, "github.com" | "www.github.com" | "ssh.github.com") {
        return Some(GITHUB.to_owned());
    }
    let mut configured = hosts.iter().map(|h| h.to_ascii_lowercase());
    if web {
        // The port of the web pages is part of the host; the default one may be left out.
        let default = if scheme == "https" { "443" } else { "80" };
        let plain = port.is_none_or(|p| p == default);
        configured.find(|h| *h == server || (plain && h == host))
    } else {
        // ssh has its own port.
        configured.find(|h| h.split(':').next() == Some(host))
    }
}

/// The repository `url` points at, if it is on github.com or one of `hosts`.
pub(crate) fn parse(url: &str, hosts: &[String]) -> Option<Slug> {
    let url = url.trim();
    if url.contains(|c: char| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let (scheme, server, path) = split(url)?;
    if !matches!(
        scheme.as_str(),
        "https" | "http" | "ssh" | "git" | "git+ssh" | "ssh+git"
    ) {
        return None;
    }
    let host = known_host(&scheme, server, hosts)?;
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.split_once('/')?;
    (valid_owner(owner) && valid_name(name)).then(|| Slug {
        host,
        owner: owner.to_owned(),
        name: name.to_owned(),
    })
}

/// `url`, sent by the server as the address of `slug`, if it is that and may be given to git:
/// `https`, `ssh` or `user@host:path`, nothing that git reads as an option, a local path or a
/// program to run (`ext::`).
pub(crate) fn clone_url(url: &str, slug: &Slug) -> Option<String> {
    if url.starts_with('-') || url.contains("::") {
        return None;
    }
    let (scheme, ..) = split(url)?;
    let allowed = matches!(scheme.as_str(), "https" | "ssh");
    let hosts = [slug.host.clone()];
    (allowed && parse(url, &hosts)?.is(slug)).then(|| url.to_owned())
}

/// The name of a host of the settings, without a scheme or slashes; `None` if it is none.
pub(crate) fn normalize_host(text: &str) -> Option<String> {
    let text = text.trim().to_ascii_lowercase();
    let text = text.strip_prefix("https://").unwrap_or(&text);
    let text = text.trim_end_matches('/');
    let (host, port) = match text.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (text, None),
    };
    let label = |l: &str| {
        !l.is_empty()
            && !l.starts_with('-')
            && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    let port_ok = port.is_none_or(|p| p.parse::<u16>().is_ok());
    (host.split('.').all(label) && port_ok).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slug(host: &str, owner: &str, name: &str) -> Option<Slug> {
        Some(Slug {
            host: host.to_owned(),
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }

    #[test]
    fn github_urls_of_every_form_are_understood() {
        for url in [
            "https://github.com/me/repo",
            "https://github.com/me/repo.git",
            "https://github.com/me/repo/",
            "HTTPS://GitHub.com/me/repo.git",
            "https://www.github.com/me/repo",
            "https://user@github.com/me/repo.git",
            "https://user:pass@github.com:443/me/repo.git",
            "ssh://git@github.com/me/repo.git",
            "ssh://git@github.com:22/me/repo",
            "ssh://git@ssh.github.com:443/me/repo.git",
            "git@github.com:me/repo.git",
            "github.com:me/repo",
            "git@github.com:/me/repo",
            "git://github.com/me/repo.git",
        ] {
            assert_eq!(parse(url, &[]), slug("github.com", "me", "repo"), "{url}");
        }
        assert_eq!(
            parse("https://github.com/a-b/x.y_z-1.git", &[]),
            slug("github.com", "a-b", "x.y_z-1")
        );
    }

    #[test]
    fn enterprise_hosts_are_those_of_the_settings() {
        let hosts = ["git.corp.example".to_owned(), "ghe.test:8443".to_owned()];
        let of = |url| parse(url, &hosts);
        assert_eq!(
            of("https://git.corp.example/o/r.git"),
            slug("git.corp.example", "o", "r")
        );
        assert_eq!(
            of("git@git.corp.example:o/r"),
            slug("git.corp.example", "o", "r")
        );
        assert_eq!(
            of("https://ghe.test:8443/o/r"),
            slug("ghe.test:8443", "o", "r")
        );
        assert_eq!(
            of("ssh://git@ghe.test:2222/o/r"),
            slug("ghe.test:8443", "o", "r")
        );
        assert_eq!(of("https://ghe.test/o/r"), None);
        assert_eq!(of("https://other.example/o/r"), None);
        assert_eq!(parse("https://git.corp.example/o/r", &[]), None);
    }

    #[test]
    fn other_urls_and_path_tricks_are_not_repositories() {
        for url in [
            "",
            "/home/me/repo",
            "../repo",
            "./github.com:me/repo",
            "file:///github.com/me/repo",
            "ext::sh -c id",
            "https://github.com.evil.test/me/repo",
            "https://evil.test/github.com/me/repo",
            "https://github.com@evil.test/me/repo",
            "https://github.com/me",
            "https://github.com/me/repo/tree/main",
            "https://github.com/me/..",
            "https://github.com/../repo",
            "https://github.com/-me/repo",
            "git@github.com:me/re po",
            "gh:me/repo",
        ] {
            assert_eq!(parse(url, &[]), None, "{url}");
        }
    }

    #[test]
    fn urls_of_the_server_are_checked_before_git_gets_them() {
        let of = slug("github.com", "me", "repo").unwrap();
        for good in [
            "https://github.com/me/repo.git",
            "ssh://git@github.com/me/repo.git",
            "git@github.com:me/repo.git",
        ] {
            assert_eq!(clone_url(good, &of).as_deref(), Some(good));
        }
        for bad in [
            "https://github.com/me/other.git",
            "https://evil.test/me/repo.git",
            "http://github.com/me/repo.git",
            "git://github.com/me/repo.git",
            "file:///tmp/me/repo",
            "ext::sh -c 'id' github.com/me/repo",
            "-uexploit@github.com:me/repo",
            "--upload-pack=x:me/repo",
        ] {
            assert_eq!(clone_url(bad, &of), None, "{bad}");
        }
    }

    #[test]
    fn branch_names_of_the_server_are_checked() {
        for good in ["main", "feature/x-1", "a@b", "ümlaut", "x{y}", "v1.2"] {
            assert!(valid_branch(good), "{good}");
        }
        for bad in [
            "",
            "@",
            "HEAD",
            "-d",
            "+main",
            "refs/heads/x",
            "a..b",
            "a b",
            "a:b",
            "a~1",
            "a^",
            "a?",
            "a*",
            "a[0]",
            "a\\b",
            "a@{1}",
            "a.",
            "/a",
            "a/",
            "a//b",
            ".a",
            "a/.b",
            "a.lock",
            "a.lock/b",
            "a\u{7}",
        ] {
            assert!(!valid_branch(bad), "{bad}");
        }
    }

    #[test]
    fn hosts_of_the_settings_are_host_names() {
        assert_eq!(
            normalize_host(" https://Git.Example.com/ ").as_deref(),
            Some("git.example.com")
        );
        assert_eq!(normalize_host("ghe:8443").as_deref(), Some("ghe:8443"));
        for bad in [
            "",
            "a b",
            "example.com/x",
            "-x.com",
            "a..b",
            "user@host",
            "h:port",
        ] {
            assert_eq!(normalize_host(bad), None, "{bad}");
        }
    }
}
