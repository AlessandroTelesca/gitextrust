//! Cloning, and the branches of a repository that is not cloned yet.
//!
//! Port of `FormClone`, `Commands.Clone` and `PathUtil.GetRepositoryName`.
//!
//! [`clone_repository`] and [`list_remote_branches`] block until git is done; run them on a
//! thread of their own. They work like [`fetch`](fn@crate::fetch): [`ProgressEvent`]s on the
//! calling thread, password questions and cancelling through [`RemoteContext`]. The runner
//! only gives the directory git starts in (which need not be a repository) and the
//! environment; a relative source path is resolved against it.
//!
//! Which transports are allowed (`ext::`, `file://` for submodules) stays git's decision.
//!
//! What differs from GE: the destination is not created beforehand, so git removes it again if
//! the clone fails, and a destination that is not empty is refused before git runs. Nothing is
//! ever deleted here.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

use crate::error::{GitError, Result};
use crate::progress::ProgressEvent;
use crate::remote::{RemoteContext, RemoteResult, run};
use crate::runner::GitRunner;
use crate::worktrees::check_destination;

/// Which branch a clone checks out (the branch box of `FormClone`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum CloneBranch {
    /// The remote's HEAD.
    #[default]
    Default,
    /// `--branch`: a branch (or tag) name.
    Named(String),
    /// `--no-checkout`.
    NoCheckout,
}

/// Options of [`clone_repository`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CloneOptions {
    /// URL or local path.
    pub source: OsString,
    /// Absolute path of the new repository; missing or an empty directory.
    pub destination: PathBuf,
    /// What to check out.
    pub branch: CloneBranch,
    /// `--bare` (GE's "central repository").
    pub bare: bool,
    /// `--depth`. git ignores it for a local path (use `file://`).
    pub depth: Option<u32>,
    /// `--single-branch` or `--no-single-branch`; `None` passes neither, and git then takes a
    /// single branch with `depth`. GE passes `false` with its depth of 1.
    pub single_branch: Option<bool>,
    /// `--recurse-submodules`.
    pub recurse_submodules: bool,
}

/// What a clone that did not succeed left on the disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartialClone {
    /// The destination.
    pub directory: PathBuf,
    /// `false`: the clone made it, so it holds nothing else. `true`: it was there (empty)
    /// before; its content is from the clone.
    pub existed_before: bool,
}

/// A clone that git was started for.
#[derive(Debug)]
pub struct CloneResult {
    /// As from [`fetch`](fn@crate::fetch): the exit code and output, or
    /// [`GitError::Cancelled`] or another error.
    pub result: Result<RemoteResult>,
    /// The clone did not succeed and something is there. git cleans up after itself when it
    /// fails early, but keeps a clone whose checkout or submodules failed, and may be killed
    /// before it is done cleaning.
    pub partial: Option<PartialClone>,
}

fn invalid(message: impl Into<String>) -> GitError {
    GitError::Io(io::Error::new(io::ErrorKind::InvalidInput, message.into()))
}

/// A source that git cannot take for an option. Blanks around it are removed, unless it is an
/// existing path just so.
fn check_source(runner: &GitRunner, source: &OsStr) -> Result<OsString> {
    let mut bytes = source.as_bytes();
    if !runner.cwd().join(source).exists() {
        bytes = bytes.trim_ascii();
    }
    if bytes.is_empty() {
        return Err(invalid("no source given"));
    }
    if bytes.starts_with(b"-") || bytes.contains(&0) {
        return Err(invalid("the source cannot start with '-'"));
    }
    Ok(OsStr::from_bytes(bytes).to_owned())
}

/// git hands `user:password@host` to ssh without the `scheme://`, so ssh's messages show it
/// where [`redact_passwords`](crate::redact_passwords) cannot know it. These are the texts to
/// look for, as written and decoded, each with what to show instead.
fn secrets(source: &OsStr) -> Vec<(String, String)> {
    let text = source.to_string_lossy();
    let Some((_, rest)) = text.split_once("://") else {
        return Vec::new();
    };
    let authority = rest.split('/').next().unwrap_or_default();
    let Some((user_info, _)) = authority.rsplit_once('@') else {
        return Vec::new();
    };
    let kept_plus = user_info.replace('+', "%2B");
    let decoded = String::from_utf8_lossy(&url_decode(kept_plus.as_bytes())).into_owned();
    [user_info.to_owned(), decoded]
        .iter()
        .filter_map(|info| {
            let (user, password) = info.split_once(':')?;
            (!password.is_empty()).then(|| (format!("{info}@"), format!("{user}:***@")))
        })
        .collect()
}

fn hide(text: &mut String, secrets: &[(String, String)]) {
    for (secret, shown) in secrets {
        if text.contains(secret.as_str()) {
            *text = text.replace(secret.as_str(), shown);
        }
    }
}

/// [`run`] that also keeps the source's password out of the events and the log.
fn run_hiding(
    runner: &GitRunner,
    args: &[impl AsRef<OsStr>],
    source: &OsStr,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<(RemoteResult, Vec<u8>)> {
    let secrets = secrets(source);
    let (mut result, stdout) = run(runner, args, context, |mut event| {
        match &mut event {
            ProgressEvent::Line(text) | ProgressEvent::Phase { name: text, .. } => {
                hide(text, &secrets);
            }
            ProgressEvent::Prompt(prompt) => hide(&mut prompt.text, &secrets),
        }
        on_event(event);
    })?;
    hide(&mut result.output_log, &secrets);
    Ok((result, stdout))
}

/// `Commands.Clone`.
fn clone_args(options: &CloneOptions, source: &OsStr) -> Result<Vec<OsString>> {
    let mut args: Vec<OsString> = vec!["clone".into(), "-v".into()];
    if options.bare {
        args.push("--bare".into());
    }
    if options.recurse_submodules {
        args.push("--recurse-submodules".into());
    }
    if let Some(depth) = options.depth {
        args.push(format!("--depth={depth}").into());
    }
    match options.single_branch {
        Some(true) => args.push("--single-branch".into()),
        Some(false) => args.push("--no-single-branch".into()),
        None => {}
    }
    args.push("--progress".into());
    match &options.branch {
        CloneBranch::Default => {}
        CloneBranch::NoCheckout => args.push("--no-checkout".into()),
        CloneBranch::Named(branch) => {
            let branch = branch.trim();
            if branch.is_empty() {
                return Err(invalid("no branch given"));
            }
            args.push(format!("--branch={branch}").into());
        }
    }
    args.push("--".into());
    args.push(source.to_owned());
    args.push(options.destination.clone().into_os_string());
    Ok(args)
}

/// Clones a repository. An `Err` means git was not started (bad options or destination);
/// everything after that is in the [`CloneResult`].
///
/// A source with a password in its URL is passed to git, which stores it in the new
/// repository's configuration; it is replaced by `***` in all events and in the log.
pub fn clone_repository(
    runner: &GitRunner,
    options: &CloneOptions,
    context: &RemoteContext,
    on_event: impl FnMut(ProgressEvent),
) -> Result<CloneResult> {
    let source = check_source(runner, &options.source)?;
    let destination = &options.destination;
    if !destination.is_absolute() {
        return Err(invalid("the destination must be an absolute path"));
    }
    check_destination(destination)?;
    let existed_before = destination.exists();
    let args = clone_args(options, &source)?;

    let result = run_hiding(runner, &args, &source, context, on_event).map(|(result, _)| result);
    let succeeded = result.as_ref().is_ok_and(RemoteResult::success);
    let left = !succeeded
        && match std::fs::read_dir(destination) {
            Ok(mut entries) => !existed_before || entries.next().is_some(),
            Err(_) => !existed_before && destination.exists(),
        };
    Ok(CloneResult {
        result,
        partial: left.then(|| PartialClone {
            directory: destination.clone(),
            existed_before,
        }),
    })
}

/// The branch names of a repository (`ls-remote --heads`), sorted as git prints them.
///
/// A git that fails is [`GitError::Failed`] with what it printed.
pub fn list_remote_branches(
    runner: &GitRunner,
    source: impl AsRef<OsStr>,
    context: &RemoteContext,
    on_event: impl FnMut(ProgressEvent),
) -> Result<Vec<String>> {
    let source = check_source(runner, source.as_ref())?;
    let args: [&OsStr; 4] = [
        "ls-remote".as_ref(),
        "--heads".as_ref(),
        "--".as_ref(),
        &source,
    ];
    let (result, stdout) = run_hiding(runner, &args, &source, context, on_event)?;
    if !result.success() {
        return Err(GitError::Failed {
            args: "ls-remote --heads".into(),
            code: result.exit,
            stderr: result.output_log.trim().to_owned(),
        });
    }
    Ok(String::from_utf8_lossy(&stdout)
        .lines()
        .filter_map(|line| line.split_once("\trefs/heads/"))
        .map(|(_, name)| name.to_owned())
        .collect())
}

/// `%XX` and `+` as in `WebUtility.UrlDecode`.
fn url_decode(text: &[u8]) -> Vec<u8> {
    let hex = |b: u8| char::from(b).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let escaped = match (text[i], text.get(i + 1), text.get(i + 2)) {
            (b'%', Some(&a), Some(&b)) => hex(a).zip(hex(b)),
            _ => None,
        };
        match escaped {
            Some((high, low)) => {
                out.push(high << 4 | low);
                i += 3;
            }
            None => {
                out.push(if text[i] == b'+' { b' ' } else { text[i] });
                i += 1;
            }
        }
    }
    out
}

/// The directory name `FormClone` proposes for a source (`PathUtil.GetRepositoryName`): its
/// last component without `.git`, decoded for a URL. Empty if there is none, as for
/// `host:repo`; keep what the user had then.
pub fn clone_directory_name(source: impl AsRef<OsStr>) -> OsString {
    let source = source.as_ref().as_bytes();
    let is_url = source.windows(3).any(|w| w == b"://")
        || source
            .get(..4)
            .is_some_and(|s| s.eq_ignore_ascii_case(b"git@"));
    let path = if is_url {
        url_decode(source)
    } else {
        source.to_vec()
    };
    let end = path.iter().rposition(|&b| b != b'/').map_or(0, |i| i + 1);
    let path = &path[..end];
    let path = path.strip_suffix(b".git").unwrap_or(path);
    let name = match path.iter().rposition(|&b| b == b'/') {
        Some(slash) => &path[slash + 1..],
        None => &[],
    };
    if matches!(name, b"." | b"..") || name.contains(&0) {
        return OsString::new();
    }
    OsString::from_vec(name.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    // `PathUtilTest.GetRepositoryNameTest` (without the Windows paths).
    #[test]
    fn ge_repository_names() {
        for (source, name) in [
            (
                "https://github.com/gitextensions/gitextensions.git",
                "gitextensions",
            ),
            ("https://github.com/jeffqc/gitextensions", "gitextensions"),
            ("git://mygitserver/git/test.git", "test"),
            ("ssh://john.doe@mygitserver/git/test.git", "test"),
            (
                "git@anotherserver.mysubnet.com:project/somerepo.git",
                "somerepo",
            ),
            ("http://h/project/Hello+G%C3%BCnter.git", "Hello Günter"),
            ("git@h.com:project/Hello+G%C3%BCnter.git", "Hello Günter"),
            ("/dev/my_repo", "my_repo"),
            ("/dev/Hello+G%C3%BCnter", "Hello+G%C3%BCnter"),
            ("//networkshare/folder1/gitextensions/", "gitextensions"),
            ("https://h/a/%2e%2e", ""),
            ("host:repo.git", ""),
            ("", ""),
        ] {
            assert_eq!(clone_directory_name(source), name, "{source}");
        }
    }

    #[test]
    fn passwords_without_their_scheme() {
        let found = |source: &str| {
            let mut text = "me:p%40s+@host: me:p@s+@host: denied".to_owned();
            hide(&mut text, &secrets(OsStr::new(source)));
            text
        };
        assert_eq!(
            found("ssh://me:p%40s+@host/r"),
            "me:***@host: me:***@host: denied"
        );
        for harmless in ["ssh://git@host/r", "host:path", "/a:b@c"] {
            assert!(secrets(OsStr::new(harmless)).is_empty(), "{harmless}");
        }
    }

    // `CommandsTests.CloneCmd`.
    #[test]
    fn ge_clone_arguments() {
        let line = |options: CloneOptions| {
            let args = clone_args(&options, OsStr::new("from")).unwrap();
            let words: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
            words.join(" ")
        };
        let to = || CloneOptions {
            destination: "to".into(),
            ..CloneOptions::default()
        };
        assert_eq!(line(to()), "clone -v --progress -- from to");
        assert_eq!(
            line(CloneOptions {
                bare: true,
                recurse_submodules: true,
                depth: Some(1),
                single_branch: Some(false),
                branch: CloneBranch::Named("-x".into()),
                ..to()
            }),
            "clone -v --bare --recurse-submodules --depth=1 --no-single-branch --progress \
             --branch=-x -- from to"
        );
        assert_eq!(
            line(CloneOptions {
                single_branch: Some(true),
                branch: CloneBranch::NoCheckout,
                ..to()
            }),
            "clone -v --single-branch --progress --no-checkout -- from to"
        );
    }
}
