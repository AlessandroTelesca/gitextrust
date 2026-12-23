//! Managing remotes: add, rename, remove, URLs, enable and disable, and which remote branch
//! each local branch pulls from.
//!
//! Port of `FormRemotes` (both tabs), `ConfigFileRemoteSettingsManager` and the
//! `TrackingRemote`/`MergeWith` setters of `GitRef`. [`list_remotes`](crate::list_remotes)
//! gives the URLs as git uses them; [`configured_remotes`] gives them as configured, which is
//! what an edit dialog shows.
//!
//! Every function blocks until git is done and only reads or writes the configuration (rename
//! and remove also move or delete refs). None of them talks to a remote: GE fetches after it
//! saved one, which is [`fetch`](fn@crate::fetch). Mistakes this module finds itself are
//! [`GitError::Io`] with [`InvalidInput`](io::ErrorKind::InvalidInput); what git refuses is
//! [`GitError::Failed`].
//!
//! # Disabled remotes
//!
//! As in GE a disabled remote is its `[remote "x"]` section renamed to `[-remote "x"]`, which
//! git ignores. **Unlike GE**, which runs `git remote remove` and writes the settings again,
//! the section is renamed in place: the remote-tracking branches and the `branch.<name>.remote`
//! and `.merge` settings of local branches survive, so enabling it restores everything.
//!
//! Not ported: the remote's colour and prefix (kept when a section is renamed, like any other
//! key), PuTTY keys.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::OsStrExt;

use crate::commit::printed;
use crate::error::{GitError, Result};
use crate::remote::redact_passwords;
use crate::runner::GitRunner;

/// A remote as it stands in the configuration.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RemoteConfig {
    /// `origin`.
    pub name: String,
    /// `remote.<name>.url`, before `url.*.insteadOf`; the last one if there are several. Empty
    /// if it has none.
    pub url: String,
    /// `remote.<name>.pushurl`; `None` if pushes go to `url`.
    pub push_url: Option<String>,
    /// Hidden from git, see the module documentation.
    pub disabled: bool,
}

/// What a local branch pulls from (the second tab of `FormRemotes`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchUpstream {
    /// Local branch, without `refs/heads/`.
    pub branch: String,
    /// `branch.<branch>.remote`.
    pub remote: Option<String>,
    /// `branch.<branch>.merge`, without `refs/heads/`.
    pub merge: Option<String>,
}

fn invalid(message: impl Into<String>) -> GitError {
    GitError::Io(io::Error::new(io::ErrorKind::InvalidInput, message.into()))
}

fn writer(runner: &GitRunner) -> GitRunner {
    runner.clone().with_read_only(false)
}

/// The `key value` pairs of `config -z --get-regexp`, in git's order.
fn settings(runner: &GitRunner, local: bool, pattern: &str) -> Result<Vec<(String, String)>> {
    let mut args = vec!["config", "-z"];
    if local {
        args.push("--local");
    }
    args.extend(["--get-regexp", pattern]);
    let out = runner.run(&args)?;
    match out.code {
        Some(0) => Ok(out
            .stdout
            .split(|&b| b == 0)
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                let text = String::from_utf8_lossy(entry);
                let (key, value) = text.split_once('\n').unwrap_or((&text, ""));
                (key.to_owned(), value.to_owned())
            })
            .collect()),
        // Nothing matches.
        Some(1) => Ok(Vec::new()),
        code => Err(GitError::Failed {
            args: args.join(" "),
            code,
            stderr: out.stderr_lossy(),
        }),
    }
}

/// `<prefix><name>.<variable>` split into the name (which may hold dots) and the variable.
fn split_key<'a>(key: &'a str, prefix: &str) -> Option<(&'a str, &'a str)> {
    key.strip_prefix(prefix)?.rsplit_once('.')
}

fn names(runner: &GitRunner) -> Result<Vec<String>> {
    let out = runner.run_ok(["remote"])?;
    Ok(out.stdout_lossy().lines().map(str::to_owned).collect())
}

/// The names of the disabled remotes (only the repository's own configuration counts).
fn disabled_names(runner: &GitRunner) -> Result<Vec<String>> {
    let mut found: Vec<String> = settings(runner, true, r"^-remote\.")?
        .iter()
        .filter_map(|(key, _)| Some(split_key(key, "-remote.")?.0.to_owned()))
        .collect();
    found.sort();
    found.dedup();
    Ok(found)
}

/// The names of the disabled remotes, sorted: what a list of the active ones leaves out.
pub fn disabled_remotes(runner: &GitRunner) -> Result<Vec<String>> {
    disabled_names(runner)
}

/// The active and the disabled remotes, sorted by name (`LoadRemotes(loadDisabled: true)`).
pub fn configured_remotes(runner: &GitRunner) -> Result<Vec<RemoteConfig>> {
    let mut remotes = BTreeMap::new();
    for name in names(runner)? {
        remotes.insert(
            (name.clone(), false),
            RemoteConfig {
                name,
                ..RemoteConfig::default()
            },
        );
    }
    for name in disabled_names(runner)? {
        remotes.insert(
            (name.clone(), true),
            RemoteConfig {
                name,
                disabled: true,
                ..RemoteConfig::default()
            },
        );
    }
    let mut read = |local, pattern, prefix: &str, disabled| -> Result<()> {
        for (key, value) in settings(runner, local, pattern)? {
            let Some((name, variable)) = split_key(&key, prefix) else {
                continue;
            };
            let Some(remote) = remotes.get_mut(&(name.to_owned(), disabled)) else {
                continue;
            };
            match variable {
                "url" => remote.url = value,
                "pushurl" => remote.push_url = (!value.is_empty()).then_some(value),
                _ => {}
            }
        }
        Ok(())
    };
    read(false, r"^remote\.", "remote.", false)?;
    read(true, r"^-remote\.", "-remote.", true)?;
    Ok(remotes.into_values().collect())
}

/// The trimmed name, if git can use it for a remote.
fn check_name(runner: &GitRunner, name: &str) -> Result<std::result::Result<String, String>> {
    let name = name.trim();
    if name.is_empty() {
        return Ok(Err("Enter remote name.".into()));
    }
    let bad = || Ok(Err(format!("“{name}” is not a valid remote name.")));
    if name.starts_with('-') || name.contains('\0') {
        return bad();
    }
    // git's own test (`valid_remote_name`).
    let spec = format!("refs/remotes/{name}/test");
    if !runner.run(["check-ref-format", &spec])?.success() {
        return bad();
    }
    Ok(Ok(name.to_owned()))
}

/// Checks a name for a new or renamed remote: the trimmed name, or why it cannot be used (badly
/// formed, or an active or disabled remote has it).
pub fn validate_remote_name(runner: &GitRunner, name: &str) -> std::result::Result<String, String> {
    let text = |e: GitError| e.to_string();
    let name = check_name(runner, name).map_err(text)??;
    if names(runner).map_err(text)?.contains(&name) {
        return Err(format!("An active remote named \"{name}\" already exists."));
    }
    if disabled_names(runner).map_err(text)?.contains(&name) {
        return Err(format!(
            "An inactive remote named \"{name}\" already exists."
        ));
    }
    Ok(name)
}

/// A URL or path that git cannot take for an option. Surrounding ASCII blanks are removed, as
/// GE does. Which transports are allowed stays git's decision (`protocol.allow`).
fn check_url(url: &OsStr) -> Result<OsString> {
    let url = url.as_bytes().trim_ascii();
    if url.is_empty() {
        return Err(invalid("no URL given"));
    }
    if url.starts_with(b"-") || url.contains(&0) {
        return Err(invalid("a URL cannot start with '-'"));
    }
    Ok(OsStr::from_bytes(url).to_owned())
}

/// Runs a command that has a URL among its arguments: the error names it `what` instead of
/// repeating them, as a URL may hold a password.
fn run_with_url(runner: &GitRunner, what: &str, args: &[&OsStr]) -> Result<()> {
    let out = writer(runner).run(args)?;
    if out.success() {
        Ok(())
    } else {
        Err(GitError::Failed {
            args: what.into(),
            code: out.code,
            stderr: redact_passwords(&out.stderr_lossy()).into_owned(),
        })
    }
}

fn set(runner: &GitRunner, key: &str, value: &OsStr) -> Result<()> {
    let args = [
        OsStr::new("config"),
        OsStr::new("--replace-all"),
        OsStr::new(key),
        value,
    ];
    run_with_url(runner, &format!("config --replace-all {key}"), &args)
}

fn unset(runner: &GitRunner, key: &str) -> Result<()> {
    let out = writer(runner).run(["config", "--unset-all", key])?;
    match out.code {
        // 5: it was not set.
        Some(0 | 5) => Ok(()),
        code => Err(GitError::Failed {
            args: format!("config --unset-all {key}"),
            code,
            stderr: out.stderr_lossy(),
        }),
    }
}

fn get(runner: &GitRunner, key: &str) -> Result<Option<Vec<u8>>> {
    let out = runner.run(["config", "-z", "--get", key])?;
    Ok(out.success().then(|| {
        let mut value = out.stdout;
        value.pop_if(|&mut b| b == 0);
        value
    }))
}

/// `git remote add`. A `push_url` equal to `url` is not written.
pub fn add_remote(
    runner: &GitRunner,
    name: &str,
    url: impl AsRef<OsStr>,
    push_url: Option<&OsStr>,
) -> Result<()> {
    let name = validate_remote_name(runner, name).map_err(invalid)?;
    let url = check_url(url.as_ref())?;
    let push_url = push_url.map(check_url).transpose()?;
    let args = [
        OsStr::new("remote"),
        OsStr::new("add"),
        OsStr::new("--"),
        OsStr::new(&name),
        &url,
    ];
    run_with_url(runner, &format!("remote add {name}"), &args)?;
    if let Some(push_url) = push_url.filter(|p| *p != url) {
        set(runner, &format!("remote.{name}.pushurl"), &push_url)?;
    }
    Ok(())
}

/// Changes the URLs of an active remote; `push_url` `None` (or equal to `url`) means pushes go
/// to `url`.
///
/// A value that already is the configured one is not written, so a remote with several `url` or
/// `pushurl` lines keeps them; a changed value replaces all of them.
pub fn set_remote_urls(
    runner: &GitRunner,
    name: &str,
    url: impl AsRef<OsStr>,
    push_url: Option<&OsStr>,
) -> Result<()> {
    let url = check_url(url.as_ref())?;
    let push_url = push_url.map(check_url).transpose()?.filter(|p| *p != url);
    if !names(runner)?.iter().any(|n| n == name) {
        return Err(invalid(format!("no remote named '{name}'")));
    }
    let key = format!("remote.{name}.url");
    if get(runner, &key)?.as_deref() != Some(url.as_bytes()) {
        set(runner, &key, &url)?;
    }
    let key = format!("remote.{name}.pushurl");
    match push_url {
        Some(push_url) => {
            if get(runner, &key)?.as_deref() != Some(push_url.as_bytes()) {
                set(runner, &key, &push_url)?;
            }
        }
        None => unset(runner, &key)?,
    }
    Ok(())
}

/// `git remote rename`: the section, the remote-tracking branches and the branches' settings.
/// Returns git's warnings (a non-default fetch refspec is not rewritten).
pub fn rename_remote(runner: &GitRunner, old: &str, new: &str) -> Result<String> {
    if !names(runner)?.iter().any(|n| n == old) {
        return Err(invalid(format!("no remote named '{old}'")));
    }
    let new = validate_remote_name(runner, new).map_err(invalid)?;
    let out = writer(runner).run_ok(["remote", "rename", "--", old, &new])?;
    Ok(printed(&out))
}

/// `git remote remove` of an active remote. **Also deletes its remote-tracking branches and the
/// upstream settings of the branches that used it.** Returns git's notes.
pub fn remove_remote(runner: &GitRunner, name: &str) -> Result<String> {
    if !names(runner)?.iter().any(|n| n == name) {
        return Err(invalid(format!("no remote named '{name}'")));
    }
    let out = writer(runner).run_ok(["remote", "remove", "--", name])?;
    Ok(printed(&out))
}

/// Deletes the settings of a disabled remote.
pub fn remove_disabled_remote(runner: &GitRunner, name: &str) -> Result<()> {
    if !disabled_names(runner)?.iter().any(|n| n == name) {
        return Err(invalid(format!("no inactive remote named '{name}'")));
    }
    remove_section(runner, &format!("-remote.{name}"))
}

fn remove_section(runner: &GitRunner, section: &str) -> Result<()> {
    writer(runner).run_ok(["config", "--local", "--remove-section", "--", section])?;
    Ok(())
}

/// Disables or enables a remote (`ToggleRemoteState`), see the module documentation. Does
/// nothing if it already is in that state.
///
/// Disabling needs the remote to be in the repository's own configuration, and replaces the
/// settings of an earlier disabled remote of the same name, as GE does. Enabling is refused
/// while an active remote has the name.
pub fn set_remote_enabled(runner: &GitRunner, name: &str, enabled: bool) -> Result<()> {
    let local_active = settings(runner, true, r"^remote\.")?
        .iter()
        .any(|(key, _)| split_key(key, "remote.").is_some_and(|(n, _)| n == name));
    let disabled = disabled_names(runner)?.iter().any(|n| n == name);
    let (from, to) = if enabled {
        if !disabled {
            return if local_active {
                Ok(())
            } else {
                Err(invalid(format!("no inactive remote named '{name}'")))
            };
        }
        if local_active {
            return Err(invalid(format!(
                "An active remote named \"{name}\" already exists."
            )));
        }
        (format!("-remote.{name}"), format!("remote.{name}"))
    } else {
        if !local_active {
            return if disabled {
                Ok(())
            } else {
                Err(invalid(format!(
                    "'{name}' is not a remote of this repository's configuration"
                )))
            };
        }
        if disabled {
            remove_section(runner, &format!("-remote.{name}"))?;
        }
        (format!("remote.{name}"), format!("-remote.{name}"))
    };
    writer(runner).run_ok(["config", "--local", "--rename-section", "--", &from, &to])?;
    Ok(())
}

fn local_branches(runner: &GitRunner) -> Result<Vec<String>> {
    let out = runner.run_ok(["for-each-ref", "--format=%(refname)", "refs/heads"])?;
    Ok(out
        .stdout_lossy()
        .lines()
        .filter_map(|l| l.strip_prefix("refs/heads/"))
        .map(str::to_owned)
        .collect())
}

/// What each local branch pulls from, in branch name order.
pub fn branch_upstreams(runner: &GitRunner) -> Result<Vec<BranchUpstream>> {
    let config = settings(runner, false, r"^branch\.")?;
    let value = |branch: &str, variable: &str| {
        // The last one wins.
        config
            .iter()
            .rev()
            .find(|(key, _)| split_key(key, "branch.") == Some((branch, variable)))
            .map(|(_, value)| value.clone())
            .filter(|v| !v.is_empty())
    };
    Ok(local_branches(runner)?
        .into_iter()
        .map(|branch| BranchUpstream {
            remote: value(&branch, "remote"),
            merge: value(&branch, "merge").map(|m| {
                m.strip_prefix("refs/heads/")
                    .map_or(m.clone(), str::to_owned)
            }),
            branch,
        })
        .collect())
}

fn check_upstream<'a>(runner: &GitRunner, branch: &str, value: &'a str) -> Result<&'a str> {
    let value = value.trim();
    if value.starts_with('-') || value.contains(['\0', '\n']) {
        return Err(invalid(format!("'{value}' is not a valid value")));
    }
    if !local_branches(runner)?.iter().any(|b| b == branch) {
        return Err(invalid(format!("no local branch named '{branch}'")));
    }
    Ok(value)
}

/// Sets or (`None`, empty) unsets `branch.<branch>.remote`. As in GE, setting a remote for a
/// branch without a merge setting makes it merge the branch of its own name.
pub fn set_branch_remote(runner: &GitRunner, branch: &str, remote: Option<&str>) -> Result<()> {
    let remote = check_upstream(runner, branch, remote.unwrap_or_default())?;
    let key = format!("branch.{branch}.remote");
    if remote.is_empty() {
        return unset(runner, &key);
    }
    set(runner, &key, OsStr::new(remote))?;
    let key = format!("branch.{branch}.merge");
    if get(runner, &key)?.is_none_or(|v| v.is_empty()) {
        set(runner, &key, OsStr::new(&format!("refs/heads/{branch}")))?;
    }
    Ok(())
}

/// Sets or (`None`, empty) unsets `branch.<branch>.merge`: a branch name on the remote, or a
/// full ref.
pub fn set_branch_merge(runner: &GitRunner, branch: &str, merge: Option<&str>) -> Result<()> {
    let merge = check_upstream(runner, branch, merge.unwrap_or_default())?;
    let key = format!("branch.{branch}.merge");
    if merge.is_empty() {
        return unset(runner, &key);
    }
    let full = if merge.starts_with("refs/") {
        merge.to_owned()
    } else {
        format!("refs/heads/{merge}")
    };
    set(runner, &key, OsStr::new(&full))
}
