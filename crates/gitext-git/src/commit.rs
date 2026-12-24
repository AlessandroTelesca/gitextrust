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
}

impl Default for CommitOptions {
    fn default() -> Self {
        CommitOptions {
            message: String::new(),
            amend: false,
            no_verify: false,
            sign_off: false,
            author: None,
            allow_empty: false,
            using_template: false,
            ensure_second_line_empty: true,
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
        (options.no_verify, "--no-verify"),
        (options.sign_off, "--signoff"),
        (options.allow_empty, "--allow-empty"),
    ];
    args.extend(flags.iter().filter(|f| f.0).map(|f| f.1.into()));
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
