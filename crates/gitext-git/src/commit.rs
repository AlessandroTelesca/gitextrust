//! Committing: the message, `git commit`, the message to amend and the commit template.
//!
//! Port of `Commands.Commit`, `CommitMessageManager.FormatCommitMessage` /
//! `WriteCommitMessageToFileAsync`, `CommitTemplateManager.LoadGitCommitTemplate` and
//! `GitModule.GetPreviousCommitMessages`.
//!
//! As in GE the message is written to `COMMITMESSAGE` in the git directory and passed with
//! `-F`, without `--cleanup`: git then applies `commit.cleanup` (by default it only trims white
//! space, so lines starting with `#` stay). Comment lines are removed here, when the message
//! started from a template.

use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

use crate::error::{GitError, Result};
use crate::object_id::ObjectId;
use crate::runner::{GitRunner, Output};

/// What to commit, and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitOptions {
    /// The message as typed.
    pub message: String,
    /// Replace the last commit.
    pub amend: bool,
    /// Give the amended commit the committer as its author, with the date of now
    /// (`--reset-author`). Only with [`amend`](Self::amend); git refuses it with an `author`.
    pub reset_author: bool,
    /// Skip the `pre-commit` and `commit-msg` hooks.
    pub no_verify: bool,
    /// Add a `Signed-off-by` line.
    pub sign_off: bool,
    /// `Name <email>` instead of the configured author.
    pub author: Option<String>,
    /// Commit although nothing is staged.
    pub allow_empty: bool,
    /// The message started from a template: lines starting with `#` are comments and removed.
    pub using_template: bool,
    /// Keep an empty line after the first one (GE's setting, on by default).
    pub ensure_second_line_empty: bool,
    /// Whether the commit is signed.
    pub gpg_sign: GpgSign,
}

/// The GPG choice of the commit dialog (GE's four entries).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum GpgSign {
    /// What `commit.gpgSign` says.
    #[default]
    Default,
    /// `--no-gpg-sign`.
    No,
    /// `--gpg-sign` with the default key.
    Yes,
    /// `--gpg-sign=<key>`; a blank key is the default one.
    Key(String),
}

impl Default for CommitOptions {
    fn default() -> Self {
        CommitOptions {
            message: String::new(),
            amend: false,
            reset_author: false,
            no_verify: false,
            sign_off: false,
            author: None,
            allow_empty: false,
            using_template: false,
            ensure_second_line_empty: true,
            gpg_sign: GpgSign::Default,
        }
    }
}

/// A successful commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitResult {
    /// The new HEAD.
    pub id: ObjectId,
    /// What git and the hooks printed.
    pub output: String,
}

/// Port of `CommitMessageManager.FormatCommitMessage`: every line ends with `\n`; with a
/// template the `#` lines are dropped; optionally an empty second line is inserted.
pub fn format_commit_message(
    message: &str,
    using_template: bool,
    ensure_second_line_empty: bool,
) -> String {
    let mut formatted = String::new();
    if message.is_empty() {
        return formatted;
    }
    let lines = message
        .split('\n')
        .filter(|line| !(using_template && line.starts_with('#')));
    for (number, line) in lines.enumerate() {
        if ensure_second_line_empty && number == 1 && !line.is_empty() {
            formatted.push('\n');
        }
        formatted.push_str(line);
        formatted.push('\n');
    }
    formatted
}

/// Both streams, stdout first.
pub(crate) fn printed(out: &Output) -> String {
    let mut text = out.stdout_lossy();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    text.trim_end().to_owned()
}

fn path_of_line(mut line: Vec<u8>) -> PathBuf {
    if line.last() == Some(&b'\n') {
        line.pop();
    }
    PathBuf::from(OsString::from_vec(line))
}

/// Commits the index. Hooks run as usual, in the user's locale, but without a controlling
/// terminal: a `pinentry` or hook that would ask on one fails instead of waiting unseen.
///
/// A failure (a hook, an empty message, nothing staged, conflicts) is [`GitError::Failed`]; its
/// `stderr` holds everything git and the hooks printed, stdout included. The message then stays
/// in `COMMITMESSAGE`, as in GE.
pub fn commit(runner: &GitRunner, options: &CommitOptions) -> Result<CommitResult> {
    let file = runner.run_ok(["rev-parse", "--git-path", "COMMITMESSAGE"])?;
    let file = runner.cwd().join(path_of_line(file.stdout));
    std::fs::write(
        &file,
        format_commit_message(
            &options.message,
            options.using_template,
            options.ensure_second_line_empty,
        ),
    )?;

    // The message is written as UTF-8, whatever the repository says.
    let mut args: Vec<OsString> = ["-c", "i18n.commitEncoding=UTF-8", "commit"]
        .iter()
        .map(OsString::from)
        .collect();
    let flags = [
        (options.amend, "--amend"),
        (options.amend && options.reset_author, "--reset-author"),
        (options.no_verify, "--no-verify"),
        (options.sign_off, "--signoff"),
        (options.allow_empty, "--allow-empty"),
    ];
    args.extend(flags.iter().filter(|f| f.0).map(|f| f.1.into()));
    match &options.gpg_sign {
        GpgSign::Default => {}
        GpgSign::No => args.push("--no-gpg-sign".into()),
        GpgSign::Yes => args.push("--gpg-sign".into()),
        GpgSign::Key(key) if key.trim().is_empty() => args.push("--gpg-sign".into()),
        GpgSign::Key(key) => args.push(format!("--gpg-sign={}", key.trim()).into()),
    }
    let author = options.author.as_deref().unwrap_or_default();
    let author = author.trim().trim_matches('"');
    if !author.is_empty() {
        args.push(format!("--author={author}").into());
    }
    args.push("-F".into());
    args.push((&file).into());

    let writer = runner.clone().with_read_only(false).with_user_locale();
    let out = writer.run_detached(&args)?;
    if !out.success() {
        return Err(GitError::Failed {
            args: args
                .iter()
                .map(|a| a.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" "),
            code: out.code,
            stderr: printed(&out),
        });
    }
    // GE forgets the message once it is committed (`ResetCommitMessageAsync`).
    let _ = std::fs::remove_file(&file);

    let head = runner.run_ok(["rev-parse", "--verify", "HEAD"])?;
    let id = head
        .stdout_lossy()
        .trim()
        .parse()
        .map_err(|_| GitError::Parse("unexpected rev-parse output".into()))?;
    Ok(CommitResult {
        id,
        output: printed(&out),
    })
}

/// The message of the last commit, trimmed, to prefill an amend; `None` on an unborn branch.
pub fn last_commit_message(runner: &GitRunner) -> Result<Option<String>> {
    let out = runner.run([
        "log",
        "-1",
        "--no-show-signature",
        "--encoding=UTF-8",
        "--format=%B",
        "HEAD",
        "--",
    ])?;
    Ok(out.success().then(|| out.stdout_lossy().trim().to_owned()))
}

/// GE's "commit message history" of the commit window (`GetPreviousCommitMessages`): the
/// messages of the last `count` commits of HEAD, newest first, without empty ones. With
/// `mine_only` only of commits whose author is `user.name <user.email>`. Empty on an unborn
/// branch.
pub fn previous_commit_messages(
    runner: &GitRunner,
    count: usize,
    mine_only: bool,
) -> Result<Vec<String>> {
    let mut args = vec![
        "-c".to_owned(),
        "log.showSignature=false".to_owned(),
        "log".to_owned(),
        "-z".to_owned(),
        format!("--max-count={count}"),
        "--encoding=UTF-8".to_owned(),
        "--format=%B".to_owned(),
    ];
    if mine_only {
        let setting = |key: &str| -> Result<String> {
            let out = runner.run(["config", "--get", key])?;
            Ok(out.stdout_lossy().trim_end_matches('\n').to_owned())
        };
        let mut pattern = String::new();
        let author = format!("{} <{}>", setting("user.name")?, setting("user.email")?);
        for c in author.chars() {
            if ".[\\*^$".contains(c) {
                pattern.push('\\');
            }
            pattern.push(c);
        }
        args.push("--basic-regexp".to_owned());
        args.push(format!("--author=^{pattern}$"));
    }
    args.push("HEAD".to_owned());
    args.push("--".to_owned());
    let out = runner.run(args)?;
    if !out.success() {
        return Ok(Vec::new());
    }
    Ok(out
        .stdout
        .split(|&b| b == 0)
        .map(|m| String::from_utf8_lossy(m).trim_end_matches('\n').to_owned())
        .filter(|m| !m.trim().is_empty())
        .collect())
}

/// GE's "Generate a list of changes in submodules": a commit message for the staged changes of
/// the submodules among `staged`, or `None` if none of them is a submodule that moved from one
/// commit to another. `runner` must be rooted at the work tree.
pub fn submodule_changes_message(runner: &GitRunner, staged: &[PathBuf]) -> Result<Option<String>> {
    let args = [
        "config",
        "-f",
        ".gitmodules",
        "-z",
        "--get-regexp",
        r"^submodule\..*\.path$",
    ];
    // Fails without a `.gitmodules`.
    let config = runner.run(args)?;
    let names: Vec<(String, PathBuf)> = config
        .stdout_lossy()
        .split('\0')
        .filter_map(|entry| entry.split_once('\n'))
        .filter_map(|(key, path)| {
            let name = key.strip_prefix("submodule.")?.strip_suffix(".path")?;
            Some((name.to_owned(), PathBuf::from(path)))
        })
        .collect();
    // Name, path and the commits before and after.
    let mut moved: Vec<(&str, &PathBuf, String, String)> = Vec::new();
    for path in staged {
        let Some((name, _)) = names.iter().find(|(_, p)| p == path) else {
            continue;
        };
        if !runner.cwd().join(path).is_dir() {
            continue;
        }
        let diff = runner.run_ok([
            OsString::from("--literal-pathspecs"),
            "diff".into(),
            "--no-ext-diff".into(),
            "--cached".into(),
            "--submodule=short".into(),
            "--".into(),
            path.into(),
        ])?;
        let diff = diff.stdout_lossy();
        let commit = |sign: &str| {
            diff.lines().find_map(|line| {
                let rest = line.strip_prefix(sign)?;
                let id = rest.strip_prefix("Subproject commit ")?;
                Some(id.trim_end_matches("-dirty").to_owned())
            })
        };
        if let (Some(from), Some(to)) = (commit("-"), commit("+")) {
            moved.push((name, path, from, to));
        }
    }
    if moved.is_empty() {
        return Ok(None);
    }
    let list: Vec<&str> = moved.iter().map(|m| m.0).collect();
    let plural = if list.len() == 1 { "" } else { "s" };
    let mut message = format!("Submodule{plural} {} updated\n\n", list.join(", "));
    for (_, path, from, to) in &moved {
        message.push_str(&format!("Submodule {}:\n", path.display()));
        let range = format!("{from}...{to}");
        let log = runner.in_dir(runner.cwd().join(path)).run([
            "log",
            "--no-show-signature",
            "--pretty=format:    %m %h - %s",
            "--no-merges",
            &range,
            "--",
        ])?;
        let log = log.stdout_lossy();
        if log.is_empty() {
            let short = to.get(..7).unwrap_or(to);
            message.push_str(&format!("    * Revision changed to {short}\n"));
        } else {
            message.push_str(log.trim_end());
            message.push('\n');
        }
        message.push('\n');
    }
    Ok(Some(message.trim_end().to_owned()))
}

/// The content of the `commit.template` file, or `None` if none is configured. `~` is expanded;
/// a relative path starts at the work tree root. A configured but unreadable file is an error
/// naming it. Commit a message that started from it with [`CommitOptions::using_template`].
pub fn commit_template(runner: &GitRunner) -> Result<Option<String>> {
    let args = ["config", "--path", "--get", "commit.template"];
    let out = runner.run(args)?;
    match out.code {
        Some(0) => {}
        // Not set.
        Some(1) => return Ok(None),
        code => {
            return Err(GitError::Failed {
                args: args.join(" "),
                code,
                stderr: out.stderr_lossy(),
            });
        }
    }
    let path = path_of_line(out.stdout);
    if path.as_os_str().is_empty() {
        return Ok(None);
    }
    let path = runner.cwd().join(path);
    match std::fs::read(&path) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(e) => Err(GitError::Io(io::Error::new(
            e.kind(),
            format!("commit.template {}: {e}", path.display()),
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cases of `CommitMessageManagerTests.FormatCommitMessage` (without the four with a
    /// null message).
    #[test]
    fn format_commit_message_cases() {
        let long = "1\n\n2\n3\n4\n5\n\n7\n\n\n10\n";
        let cases: &[(&str, bool, bool, &str)] = &[
            ("", false, false, ""),
            ("", true, false, ""),
            ("", false, true, ""),
            ("", true, true, ""),
            ("\n", false, false, "\n\n"),
            ("\n", true, false, "\n\n"),
            ("\n", false, true, "\n\n"),
            ("\n", true, true, "\n\n"),
            ("1", true, false, "1\n"),
            ("#1", false, false, "#1\n"),
            ("#1", true, false, ""),
            ("1\n\n3", false, false, "1\n\n3\n"),
            ("1\n\n3", false, true, "1\n\n3\n"),
            ("1\n2\n3", false, false, "1\n2\n3\n"),
            ("1\n2\n3", false, true, "1\n\n2\n3\n"),
            ("#0\n1\n\n3", true, false, "1\n\n3\n"),
            ("#0\n1\n\n3", true, true, "1\n\n3\n"),
            ("#0\n1\n2\n3", true, false, "1\n2\n3\n"),
            ("#0\n1\n2\n3", true, true, "1\n\n2\n3\n"),
            ("#0\n1\n#0\n2\n3", true, true, "1\n\n2\n3\n"),
            ("1\n2\n3\n4\n5\n\n7\n\n\n10", true, true, long),
            ("1\n2\n3\n4\n5\n\n7\n\n\n10", false, true, long),
            (
                "1\n2\n3\n4\n5\n\n7\n\n\n10\n",
                false,
                true,
                "1\n\n2\n3\n4\n5\n\n7\n\n\n10\n\n",
            ),
        ];
        for &(message, template, second, expected) in cases {
            assert_eq!(
                format_commit_message(message, template, second),
                expected,
                "{message:?} {template} {second}"
            );
        }
    }
}
