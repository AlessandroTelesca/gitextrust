//! Rebasing, including interactive rebase without a terminal editor.
//!
//! Port of `Commands.Rebase`, `ContinueRebase`, `SkipRebase`, `AbortRebase`, `EditTodoRebase`
//! and `FormRebase`. Continue, skip and abort are in
//! [`sequencer`](crate::continue_operation). How to use the interactive mode: [`TodoList`].

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::error::{GitError, Result};
use crate::object_id::ObjectId;
use crate::progress::ProgressEvent;
use crate::remote::{RemoteContext, git_paths};
use crate::runner::GitRunner;
use crate::sequencer::{
    Before, Operation, OperationResult, RebaseProgress, commit_id, editor_command, invalid,
    message_dir, no_editor, operation_state, rebase_head_name, run_shown, sh_quote,
};

/// Where the messages of an interactive rebase are kept, in the git directory.
pub(crate) const MESSAGE_DIR: &str = "gitextrust-rebase";

/// What to rebase, and how (`Commands.RebaseOptions`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RebaseOptions {
    /// The new base.
    pub onto: String,
    /// Only the commits after this one are moved (`--onto <onto> <from>`). `None` moves those
    /// that are not in [`onto`](Self::onto).
    pub from: Option<String>,
    /// The branch to rebase, which gets checked out; `None` rebases the current one. A commit
    /// that is not a local branch detaches HEAD.
    pub branch: Option<String>,
    /// `-i`: see the [interactive rebase](TodoList).
    pub interactive: bool,
    /// Move `fixup!` and `squash!` commits to their targets (interactive only). GE ticks it if
    /// `rebase.autosquash` is not set.
    pub autosquash: bool,
    /// `--rebase-merges`: recreate merge commits instead of leaving them out.
    pub rebase_merges: bool,
    /// Set uncommitted changes aside and apply them again afterwards. If applying them
    /// conflicts, git keeps the stash entry and the outcome is
    /// [`Outcome::Conflicts`](crate::Outcome::Conflicts).
    pub autostash: bool,
    /// Author dates become now (`--ignore-date`). Wins over
    /// [`committer_date_is_author_date`](Self::committer_date_is_author_date).
    pub ignore_date: bool,
    /// Committer dates become the author dates.
    pub committer_date_is_author_date: bool,
    /// Move the branches that point at rebased commits too (git 2.38, see
    /// [`supports_update_refs`]). `None` leaves it to `rebase.updateRefs`.
    pub update_refs: Option<bool>,
}

/// What a step of the todo list does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TodoCommand {
    /// Use the commit.
    Pick,
    /// Use it with another message.
    Reword,
    /// Use it and stop to amend it.
    Edit,
    /// Meld it into the previous commit, both messages.
    Squash,
    /// Meld it into the previous commit, keeping that message.
    Fixup,
    /// `fixup -C`: meld it, keeping only this commit's message (an `amend!` commit).
    FixupMessage,
    /// `fixup -c`: as `-C`; the message is not edited here either.
    FixupEditMessage,
    /// Leave it out.
    Drop,
    /// Run [`TodoItem::argument`] in a shell; the rebase stops if it fails.
    Exec,
    /// Stop here.
    Break,
    /// Name the current commit ([`TodoItem::argument`]); used with `--rebase-merges`.
    Label,
    /// Go back to a label.
    Reset,
    /// Merge the labels in [`TodoItem::argument`], with the message of [`TodoItem::commit`].
    Merge,
    /// `merge -c`: the same, to be reworded.
    MergeReword,
    /// Move the ref [`TodoItem::argument`] here when the rebase is done.
    UpdateRef,
    /// Nothing; git's list when there is nothing to do.
    Noop,
}

impl TodoCommand {
    /// The words git writes.
    fn words(self) -> &'static str {
        match self {
            TodoCommand::Pick => "pick",
            TodoCommand::Reword => "reword",
            TodoCommand::Edit => "edit",
            TodoCommand::Squash => "squash",
            TodoCommand::Fixup => "fixup",
            TodoCommand::FixupMessage => "fixup -C",
            TodoCommand::FixupEditMessage => "fixup -c",
            TodoCommand::Drop => "drop",
            TodoCommand::Exec => "exec",
            TodoCommand::Break => "break",
            TodoCommand::Label => "label",
            TodoCommand::Reset => "reset",
            TodoCommand::Merge => "merge -C",
            TodoCommand::MergeReword => "merge -c",
            TodoCommand::UpdateRef => "update-ref",
            TodoCommand::Noop => "noop",
        }
    }

    /// Melds into the previous commit.
    fn is_follower(self) -> bool {
        matches!(
            self,
            TodoCommand::Squash
                | TodoCommand::Fixup
                | TodoCommand::FixupMessage
                | TodoCommand::FixupEditMessage
        )
    }

    /// Makes a commit of its own.
    fn is_head(self) -> bool {
        matches!(
            self,
            TodoCommand::Pick
                | TodoCommand::Reword
                | TodoCommand::Edit
                | TodoCommand::Merge
                | TodoCommand::MergeReword
        )
    }

    /// [`TodoItem::message`] can be set.
    pub fn takes_message(self) -> bool {
        self.is_follower() || (self.is_head() && self != TodoCommand::Edit)
    }
}

/// One step of the todo list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoItem {
    /// What it does.
    pub command: TodoCommand,
    /// The commit, for the steps that use one.
    pub commit: Option<ObjectId>,
    /// The rest of `exec`, `label`, `reset`, `merge` (the labels) and `update-ref`.
    pub argument: String,
    /// Subject of the commit; only informational, git ignores it.
    pub subject: String,
    /// The message of the resulting commit, see the [interactive rebase](TodoList). Only where
    /// [`TodoCommand::takes_message`].
    pub message: Option<String>,
}

impl TodoItem {
    /// A step without commit and argument.
    pub fn new(command: TodoCommand) -> Self {
        TodoItem {
            command,
            commit: None,
            argument: String::new(),
            subject: String::new(),
            message: None,
        }
    }

    fn line(&self, command: TodoCommand) -> Result<Vec<u8>> {
        use TodoCommand as C;
        let argument = self.argument.as_str();
        if argument.contains(['\n', '\r']) {
            return Err(invalid(format!(
                "a line break in the '{}' step",
                command.words()
            )));
        }
        let commit = || {
            self.commit
                .map(|c| c.to_hex())
                .ok_or_else(|| invalid(format!("'{}' needs a commit", command.words())))
        };
        let needed = || {
            if argument.trim().is_empty() {
                Err(invalid(format!("'{}' needs an argument", command.words())))
            } else {
                Ok(argument)
            }
        };
        let subject = self.subject.replace(['\n', '\r'], " ");
        let words = command.words();
        let line = match command {
            C::Break | C::Noop => words.to_owned(),
            C::Exec | C::Label | C::UpdateRef => format!("{words} {}", needed()?),
            C::Reset => format!("{words} {} # {subject}", needed()?),
            C::Merge | C::MergeReword => match self.commit {
                Some(_) => format!("{words} {} {} # {subject}", commit()?, needed()?),
                None if command == C::Merge => format!("merge {} # {subject}", needed()?),
                None => return Err(invalid("'merge -c' needs a commit")),
            },
            _ => format!("{words} {} {subject}", commit()?),
        };
        Ok(line.into_bytes())
    }
}

/// The steps of an interactive rebase.
///
/// # Interactive rebase
///
/// 1. [`rebase_todo`] returns the list git would open in an editor, without changing anything.
/// 2. The UI reorders and edits [`TodoList::items`]: change [`TodoItem::command`], remove items
///    (the commit is dropped), and set [`TodoItem::message`] for new messages.
/// 3. [`rebase`] with the same options and the edited list runs it. If the commits changed in
///    between, git stops before doing anything.
///
/// While it is stopped, [`remaining_todo`] and [`edit_todo`] do the same for the steps left
/// (`rebase --edit-todo`).
///
/// # Messages
///
/// No editor can be opened, so every message is given up front in [`TodoItem::message`]:
///
/// * `reword` without a message keeps the old one;
/// * `squash` without a message keeps git's combination of both messages;
/// * a message on any step of a group (a `pick`/`reword` and the `squash`/`fixup` steps after
///   it) is the message of the resulting commit, the last one wins; same for a `merge` step.
///
/// Such a group is followed by `exec` lines that amend the commit with a message saved in the
/// git directory, so it survives conflicts and stops, whoever continues the rebase. The amend is
/// left out if the group made no commit (skipped or empty). The lines are folded back into
/// [`TodoItem::message`] when the list is read again; only an amend whose group is already under
/// way stays visible, as an `exec` item: keep it.
///
/// A message on a `squash` or `fixup` whose conflict is resolved to "no change" is applied when
/// the rebase is continued with [`continue_operation`](crate::continue_operation), and not when
/// the step is skipped. git moves HEAD in neither case, so a rebase continued elsewhere (a
/// terminal) takes both as a skip.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TodoList {
    /// In the order they run: the oldest commit first.
    pub items: Vec<TodoItem>,
    /// The file git wrote, to notice that the commits changed.
    original: Vec<u8>,
}

/// The quoted path of a file in `dir`, without the closing quote and the file name.
pub(crate) fn quoted_prefix(dir: &Path) -> Vec<u8> {
    let mut path = dir.as_os_str().as_bytes().to_vec();
    path.push(b'/');
    let mut quoted = sh_quote(&path);
    quoted.pop();
    quoted
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// The number in `<prefix><n><suffix>'` of a line.
pub(crate) fn marker(line: &[u8], prefix: &[u8], suffix: &str) -> Option<u32> {
    let mut rest = line;
    while let Some(at) = find(rest, prefix) {
        rest = &rest[at + prefix.len()..];
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        if rest[digits..].starts_with(suffix.as_bytes()) {
            return std::str::from_utf8(&rest[..digits]).ok()?.parse().ok();
        }
    }
    None
}

pub(crate) const BEFORE: &[u8] = b"exec git rev-parse -q --verify HEAD";
pub(crate) const CHECK: &[u8] = b"exec test \"$(git rev-parse -q --verify HEAD)\" != \"$(cat -- ";
pub(crate) const AMEND: &[u8] = b"exec test \"$(git rev-parse -q --verify HEAD^)\" != \"$(cat -- ";

pub(crate) fn parse_line(line: &str) -> Result<TodoItem> {
    use TodoCommand as C;
    let bad = || GitError::Parse(format!("todo line: {line}"));
    let (word, mut rest) = line.split_once(' ').unwrap_or((line, ""));
    let take = |rest: &mut &str| {
        let (word, tail) = rest.split_once(' ').unwrap_or((rest, ""));
        *rest = tail;
        word.to_owned()
    };
    let mut command = match word {
        "pick" | "p" => C::Pick,
        "reword" | "r" => C::Reword,
        "edit" | "e" => C::Edit,
        "squash" | "s" => C::Squash,
        "fixup" | "f" => C::Fixup,
        "drop" | "d" => C::Drop,
        "exec" | "x" => C::Exec,
        "break" | "b" => C::Break,
        "label" | "l" => C::Label,
        "reset" | "t" => C::Reset,
        "merge" | "m" => C::Merge,
        "update-ref" | "u" => C::UpdateRef,
        "noop" => C::Noop,
        _ => return Err(bad()),
    };
    let mut item = TodoItem::new(command);
    let comment = |text: &str| text.strip_prefix("# ").unwrap_or(text).to_owned();
    match command {
        C::Break | C::Noop => {}
        C::Exec | C::Label | C::UpdateRef => item.argument = rest.to_owned(),
        C::Reset => {
            let (label, subject) = rest.split_once(" # ").unwrap_or((rest, ""));
            item.argument = label.to_owned();
            item.subject = subject.to_owned();
        }
        C::Merge => {
            let mut id = None;
            if let Some(tail) = rest.strip_prefix("-C ") {
                rest = tail;
                id = Some(take(&mut rest));
            } else if let Some(tail) = rest.strip_prefix("-c ") {
                command = C::MergeReword;
                rest = tail;
                id = Some(take(&mut rest));
            }
            item.command = command;
            item.commit = id.map(|id| id.parse().map_err(|_| bad())).transpose()?;
            let (labels, subject) = rest.split_once(" # ").unwrap_or((rest, ""));
            item.argument = labels.to_owned();
            item.subject = subject.to_owned();
        }
        _ => {
            if command == C::Fixup {
                if let Some(tail) = rest.strip_prefix("-C ") {
                    item.command = C::FixupMessage;
                    rest = tail;
                } else if let Some(tail) = rest.strip_prefix("-c ") {
                    item.command = C::FixupEditMessage;
                    rest = tail;
                }
            }
            let id = take(&mut rest);
            item.commit = Some(id.parse().map_err(|_| bad())?);
            item.subject = comment(rest);
        }
    }
    Ok(item)
}

/// The lines of a todo file that are steps.
pub(crate) fn steps(file: &[u8]) -> impl Iterator<Item = &[u8]> {
    file.split(|&b| b == b'\n')
        .map(|line| line.trim_ascii())
        // Every command is a lower case word; whatever else is a comment, and what begins one
        // is the user's to choose (`core.commentString`).
        .filter(|line| line.first().is_some_and(u8::is_ascii_lowercase))
}

/// Reads a todo file, turning the message steps below `dir` back into messages.
fn parse(file: &[u8], dir: &Path) -> Result<TodoList> {
    let prefix = quoted_prefix(dir);
    let mut items: Vec<TodoItem> = Vec::new();
    let mut open = Vec::new();
    // The messages that are on their step already.
    let mut placed = Vec::new();
    let message = |n: u32| {
        let bytes = std::fs::read(dir.join(format!("{n}.msg"))).ok()?;
        Some(String::from_utf8_lossy(&bytes).trim_end().to_owned())
    };
    for line in steps(file) {
        if line.starts_with(BEFORE) {
            if let Some(n) = marker(line, &prefix, ".before'") {
                open.push(n);
                continue;
            }
            if marker(line, &prefix, ".head'").is_some_and(|n| open.contains(&n)) {
                continue;
            }
        }
        // Follows the `squash` or `fixup` that has the message.
        if line.starts_with(CHECK)
            && let Some(n) = marker(line, &prefix, ".head'")
            && open.contains(&n)
            && let Some(text) = message(n)
            && let Some(item) = items.last_mut()
        {
            item.message = Some(text);
            placed.push(n);
            continue;
        }
        if line.starts_with(AMEND)
            && let Some(n) = marker(line, &prefix, ".msg'")
            && open.contains(&n)
        {
            if placed.contains(&n) {
                continue;
            }
            if let Some(text) = message(n)
                && let Some(item) = items
                    .iter_mut()
                    .rev()
                    .find(|i| i.command.takes_message() || i.command == TodoCommand::Edit)
            {
                item.message = Some(text);
                continue;
            }
        }
        items.push(parse_line(&String::from_utf8_lossy(line))?);
    }
    Ok(TodoList {
        items,
        original: file.to_vec(),
    })
}

/// The next free number of a message below `dir`.
fn next_number(dir: &Path) -> u32 {
    let used = std::fs::read_dir(dir).ok().and_then(|entries| {
        entries
            .filter_map(|e| {
                let name = e.ok()?.file_name();
                name.to_str()?.split_once('.')?.0.parse::<u32>().ok()
            })
            .max()
    });
    used.map_or(1, |n| n + 1)
}

/// The todo file for `items`; the messages are written below `dir`.
fn render(items: &[TodoItem], dir: &Path, committer_date_is_author_date: bool) -> Result<Vec<u8>> {
    use TodoCommand as C;
    if let Some(item) = items
        .iter()
        .find(|i| i.message.is_some() && !i.command.takes_message())
    {
        return Err(invalid(format!(
            "'{}' takes no message",
            item.command.words()
        )));
    }
    if items
        .iter()
        .any(|i| i.message.as_ref().is_some_and(|m| m.trim().is_empty()))
    {
        return Err(invalid("a message is empty"));
    }
    let mut out = Vec::new();
    let mut add = |line: &[u8]| {
        out.extend_from_slice(line);
        out.push(b'\n');
    };
    let mut number = next_number(dir);
    let mut i = 0;
    while i < items.len() {
        let command = items[i].command;
        if !command.is_head() && !command.is_follower() {
            add(&items[i].line(command)?);
            i += 1;
            continue;
        }
        // The group: this step and what melds into it, with dropped commits in between.
        let mut end = i + 1;
        for (j, item) in items.iter().enumerate().skip(i + 1) {
            if item.command.is_follower() {
                end = j + 1;
            } else if !matches!(item.command, C::Drop | C::Noop) {
                break;
            }
        }
        let group = &items[i..end];
        let message = group.iter().rev().find_map(|i| i.message.as_deref());
        let before = dir.join(format!("{number}.before"));
        let file = dir.join(format!("{number}.msg"));
        // A `squash` or `fixup` with the message may be skipped, and then the commit before it
        // must keep its own: HEAD is looked at around that step.
        let head = dir.join(format!("{number}.head"));
        let skipped = dir.join(format!("{number}.skip"));
        let carrier = group
            .iter()
            .rposition(|i| i.message.is_some())
            .filter(|&at| group[at].command.is_follower());
        if message.is_some() {
            let paths = [dir, &before, &file];
            if paths
                .iter()
                .any(|p| p.as_os_str().as_bytes().contains(&b'\n'))
            {
                return Err(invalid("a line break in the path of the git directory"));
            }
            // Before a group that only melds, the commit it melds into is there already: the
            // result has its parent.
            let parent_of = if command.is_follower() { "^" } else { "" };
            let mut line = [BEFORE, parent_of.as_bytes(), b" >"].concat();
            line.extend(sh_quote(before.as_os_str().as_bytes()));
            add(&line);
        }
        for (at, item) in group.iter().enumerate() {
            let command = match item.command {
                C::Reword if message.is_some() => C::Pick,
                C::MergeReword if message.is_some() => C::Merge,
                other => other,
            };
            let carries = carrier == Some(at);
            if carries {
                let mut line = [BEFORE, b" >"].concat();
                line.extend(sh_quote(head.as_os_str().as_bytes()));
                add(&line);
            }
            add(&item.line(command)?);
            if carries {
                let mut line = CHECK.to_vec();
                line.extend(sh_quote(head.as_os_str().as_bytes()));
                line.extend_from_slice(b")\" || : >");
                line.extend(sh_quote(skipped.as_os_str().as_bytes()));
                add(&line);
            }
        }
        if let Some(message) = message {
            std::fs::create_dir_all(dir)?;
            std::fs::write(&file, format!("{}\n", message.trim_end()))?;
            // Amend only if the group made a commit: its parent is where HEAD was before.
            let mut line = AMEND.to_vec();
            line.extend(sh_quote(before.as_os_str().as_bytes()));
            line.extend_from_slice(b")\" || ");
            if carrier.is_some() {
                line.extend_from_slice(b"test -e ");
                line.extend(sh_quote(skipped.as_os_str().as_bytes()));
                line.extend_from_slice(b" || ");
            }
            // Says when the amend is through: one that was cut off is run again.
            let ran = sh_quote(dir.join(format!("{number}.ran")).as_os_str().as_bytes());
            line.extend_from_slice(b"{ rm -f -- ");
            line.extend_from_slice(&ran);
            line.extend_from_slice(b"; ");
            if committer_date_is_author_date {
                line.extend_from_slice(
                    b"GIT_COMMITTER_DATE=\"$(git log -1 --no-show-signature --format=%aD)\" ",
                );
            }
            line.extend_from_slice(
                b"git -c i18n.commitEncoding=UTF-8 commit --amend --allow-empty \
                  --cleanup=whitespace -F ",
            );
            line.extend(sh_quote(file.as_os_str().as_bytes()));
            line.extend_from_slice(b"; s=$?; : >");
            line.extend_from_slice(&ran);
            line.extend_from_slice(b"; exit $s; }");
            add(&line);
            number += 1;
        }
        i = end;
    }
    Ok(out)
}

/// The progress of the rebase in `dir` (`rebase-merge`), without the message steps.
pub(crate) fn progress(runner: &GitRunner, dir: &Path) -> Result<RebaseProgress> {
    let prefix = quoted_prefix(&message_dir(runner)?);
    let count = |name| {
        let file = std::fs::read(dir.join(name)).unwrap_or_default();
        steps(&file)
            .filter(|line| find(line, &prefix).is_none())
            .count()
    };
    let line = |name: &str| {
        let text = std::fs::read(dir.join(name)).ok()?;
        Some(String::from_utf8_lossy(text.trim_ascii()).into_owned())
    };
    let done = count("done");
    Ok(RebaseProgress {
        done,
        total: done + count("git-rebase-todo"),
        head_name: rebase_head_name(line("head-name")),
        onto: line("onto").and_then(|s| s.parse().ok()),
    })
}

/// What [`settle_message`] changed.
pub(crate) struct Settled(Option<Change>);

struct Change {
    todo: PathBuf,
    /// The step that looks at HEAD, next to run.
    step: Vec<u8>,
    file: PathBuf,
    /// Its content; `None` if it was not there.
    before: Option<Vec<u8>>,
}

impl Settled {
    /// Puts things back if git did not get past the step: it is still to be continued or
    /// skipped.
    pub(crate) fn undo_unless_done(self) -> Result<()> {
        let Some(change) = self.0 else {
            return Ok(());
        };
        let todo = std::fs::read(&change.todo).unwrap_or_default();
        if steps(&todo).next() != Some(change.step.as_slice()) {
            return Ok(());
        }
        match change.before {
            Some(before) => std::fs::write(&change.file, before)?,
            None => std::fs::remove_file(&change.file)?,
        }
        Ok(())
    }
}

/// Before `--continue` or `--skip` at a `squash` or `fixup` that has a message of its own: the
/// step after it takes it as skipped if HEAD did not move. That is also so for one whose
/// conflict was resolved to nothing, and need not be for a skipped one. So it is said here:
/// continued, the message is applied; skipped, it is not. (A rebase continued elsewhere goes by
/// HEAD.)
pub(crate) fn settle_message(runner: &GitRunner, skipped: bool) -> Result<Settled> {
    let dir = git_paths(runner, &["rebase-merge"])?
        .pop()
        .unwrap_or_default();
    let todo = dir.join("git-rebase-todo");
    let file = std::fs::read(&todo).unwrap_or_default();
    let messages = std::path::absolute(message_dir(runner)?)?;
    let Some(step) = steps(&file).next().filter(|line| line.starts_with(CHECK)) else {
        return Ok(Settled(None));
    };
    let Some(n) = marker(step, &quoted_prefix(&messages), ".head'") else {
        return Ok(Settled(None));
    };
    let file = messages.join(format!("{n}.{}", if skipped { "skip" } else { "head" }));
    let before = std::fs::read(&file).ok();
    if skipped {
        std::fs::write(&file, b"")?;
    } else if before.is_some() {
        std::fs::remove_file(&file)?;
    } else {
        return Ok(Settled(None));
    }
    Ok(Settled(Some(Change {
        todo,
        step: step.to_vec(),
        file,
        before,
    })))
}

/// Deletes the saved messages; only when no rebase needs them.
pub(crate) fn remove_messages(runner: &GitRunner) -> Result<()> {
    match std::fs::remove_dir_all(message_dir(runner)?) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Whether git is new enough for [`RebaseOptions::update_refs`] (2.38).
pub fn supports_update_refs(runner: &GitRunner) -> Result<bool> {
    let text = runner.run_ok(["version"])?.stdout_lossy();
    let mut numbers = text
        .split_ascii_whitespace()
        .nth(2)
        .unwrap_or_default()
        .split('.')
        .map(|n| n.parse::<u32>().unwrap_or(0));
    let version = (numbers.next().unwrap_or(0), numbers.next().unwrap_or(0));
    Ok(version >= (2, 38))
}

/// Settings that make the todo file readable and the same every time.
const INTERACTIVE_CONFIG: [&str; 8] = [
    "-c",
    "core.abbrev=no",
    "-c",
    "rebase.abbreviateCommands=false",
    "-c",
    "rebase.instructionFormat=%s",
    "-c",
    // Removing a line is how the UI drops a commit.
    "rebase.missingCommitsCheck=ignore",
];

/// `Commands.Rebase`, with the names checked.
fn rebase_args(
    runner: &GitRunner,
    options: &RebaseOptions,
    interactive: bool,
    preview: bool,
) -> Result<Vec<String>> {
    commit_id(runner, &options.onto)?;
    // With `rebase.backend=apply` a rebase that is cancelled cannot be told from one that never
    // started, and aborting it would leave HEAD detached halfway.
    let mut args: Vec<String> = vec!["-c".into(), "rebase.backend=merge".into()];
    if interactive {
        args.extend(INTERACTIVE_CONFIG.map(str::to_owned));
    }
    args.push("rebase".into());
    if preview {
        args.extend(["--no-verify".into(), "--no-autostash".into()]);
    }
    if options.ignore_date {
        args.push("--ignore-date".into());
    } else if options.committer_date_is_author_date {
        args.push("--committer-date-is-author-date".into());
    }
    if interactive {
        args.push("-i".into());
        args.push(
            if options.autosquash {
                "--autosquash"
            } else {
                "--no-autosquash"
            }
            .into(),
        );
    }
    if options.rebase_merges {
        args.push("--rebase-merges".into());
    }
    match options.update_refs {
        Some(true) => args.push("--update-refs".into()),
        Some(false) => args.push("--no-update-refs".into()),
        None => {}
    }
    if options.autostash && !preview {
        args.push("--autostash".into());
    }
    let mut positional = Vec::new();
    match &options.from {
        Some(from) => {
            commit_id(runner, from)?;
            args.push(format!("--onto={}", options.onto));
            positional.push(from.clone());
        }
        None => positional.push(options.onto.clone()),
    }
    if let Some(branch) = &options.branch {
        commit_id(runner, branch)?;
        // git checks out a short branch name; a full one, or `heads/x`, detaches HEAD.
        let is_branch = |name: &str| -> Result<bool> {
            let full = format!("refs/heads/{name}");
            let args = ["show-ref", "--verify", "--quiet", &full];
            Ok(runner.run(args)?.success())
        };
        let mut name = branch.as_str();
        if let Some(short) = branch
            .strip_prefix("refs/heads/")
            .or_else(|| branch.strip_prefix("heads/"))
            && !is_branch(name)?
            && is_branch(short)?
        {
            name = short;
        }
        // A ref may be called `--exec=...`, which git would run.
        if name.starts_with('-') {
            return Err(invalid(format!(
                "rename the branch '{name}' first: git would take its name for an option"
            )));
        }
        positional.push(name.to_owned());
    }
    args.push("--end-of-options".into());
    args.append(&mut positional);
    Ok(args)
}

/// The todo list an interactive rebase with `options` would start with, autosquash,
/// `--rebase-merges` and `--update-refs` applied. Nothing changes: git runs against a
/// throw-away index and is stopped before it does anything. Blocks; run it off the UI thread.
///
/// Fails with git's message if git refuses the rebase.
pub fn rebase_todo(runner: &GitRunner, options: &RebaseOptions) -> Result<TodoList> {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    if operation_state(runner)?.is_some() {
        return Err(invalid("another operation is in progress"));
    }
    let name = format!(
        "gitextrust-preview-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    let dir = git_paths(runner, &[&name])?.pop().unwrap_or_default();
    let dir = std::path::absolute(dir)?;
    std::fs::create_dir(&dir)?;
    let result = preview(runner, options, &dir);
    let _ = std::fs::remove_dir_all(&dir);
    result
}

/// The file in `rebase-merge` that tells a list being read from a rebase.
pub(crate) const PREVIEW_MARK: &str = "gitextrust-preview";

fn preview(runner: &GitRunner, options: &RebaseOptions, dir: &Path) -> Result<TodoList> {
    // Plain comments, so that the subjects are read right. Nothing is committed here.
    let mut args: Vec<String> = ["-c", "core.commentChar=#", "-c", "core.commentString=#"]
        .map(str::to_owned)
        .into();
    args.extend(rebase_args(runner, options, true, true)?);
    let writer = no_editor(runner)
        .with_read_only(false)
        .with_env("GIT_INDEX_FILE", dir.join("index"));
    // A copy of HEAD whose files git does not look at: the work tree counts as clean, whatever
    // is in it.
    writer.run_ok(["read-tree", "HEAD"])?;
    let files = writer.run_ok(["ls-files", "-z"])?.stdout;
    writer.run_ok_with_input(["update-index", "--skip-worktree", "-z", "--stdin"], &files)?;
    let todo = dir.join("todo");
    // Failing makes git give up right after writing the list. If git or this program is killed
    // first, the mark says that the directory git leaves behind is not a rebase.
    let editor = editor_command(&[
        b": >\"${1%/*}/",
        PREVIEW_MARK.as_bytes(),
        b"\"; cp -- \"$1\" ",
        &sh_quote(todo.as_os_str().as_bytes()),
        b"; false",
    ]);
    let out = writer.with_env("GIT_SEQUENCE_EDITOR", editor).run(&args)?;
    match std::fs::read(&todo) {
        Ok(file) => parse(&file, &message_dir(runner)?),
        Err(_) => Err(GitError::Failed {
            args: args.join(" "),
            code: out.code,
            stderr: out.stderr_lossy(),
        }),
    }
}

/// A `GIT_SEQUENCE_EDITOR` that replaces git's list with the file `new`, after checking that
/// git's list is still the one in `original` (comments aside).
fn replace_todo(new: &Path, original: Option<&Path>) -> OsString {
    let mut body = Vec::new();
    if let Some(original) = original {
        let steps = b"sed -n '/^[a-z]/p' -- ";
        body.extend_from_slice(b"test \"$(");
        body.extend_from_slice(steps);
        body.extend(sh_quote(original.as_os_str().as_bytes()));
        body.extend_from_slice(b")\" = \"$(");
        body.extend_from_slice(steps);
        body.extend_from_slice(
            b"\"$1\")\" || { echo 'The commits to rebase changed since the list was read.' >&2; \
              exit 1; }; ",
        );
    }
    body.extend_from_slice(b"cp -- ");
    body.extend(sh_quote(new.as_os_str().as_bytes()));
    body.extend_from_slice(b" \"$1\"");
    editor_command(&[&body])
}

/// Rebases (`git rebase`), blocking like [`pull`](crate::pull), see
/// [`OperationResult`](crate::OperationResult) for the result.
///
/// `todo` is the edited list of an interactive rebase, see the [interactive rebase](TodoList);
/// `None` runs git's own list (with autosquash applied).
pub fn rebase(
    runner: &GitRunner,
    options: &RebaseOptions,
    todo: Option<&TodoList>,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<OperationResult> {
    if todo.is_some() && !options.interactive {
        return Err(invalid("a todo list needs an interactive rebase"));
    }
    let args = rebase_args(runner, options, options.interactive, false)?;
    if operation_state(runner)?.is_some_and(|s| s.operation == Operation::Rebase) {
        return Err(invalid("a rebase is already in progress"));
    }
    let before = Before::start(runner)?;
    remove_messages(runner)?;
    let mut quiet = no_editor(runner);
    if let Some(todo) = todo {
        let dir = std::path::absolute(message_dir(runner)?)?;
        std::fs::create_dir_all(&dir)?;
        let new = dir.join("todo.new");
        let date = !options.ignore_date && options.committer_date_is_author_date;
        std::fs::write(&new, render(&todo.items, &dir, date)?)?;
        let original = dir.join("todo.original");
        std::fs::write(&original, &todo.original)?;
        let original = (!todo.original.is_empty()).then_some(original.as_path());
        quiet = quiet.with_env("GIT_SEQUENCE_EDITOR", replace_todo(&new, original));
    }
    let result = run_shown(&quiet, &args, context, &mut on_event);
    before.finish(runner, result)
}

/// `rebase-merge` of the rebase in progress.
fn rebase_dir(runner: &GitRunner) -> Result<PathBuf> {
    let dir = git_paths(runner, &["rebase-merge"])?
        .pop()
        .unwrap_or_default();
    if dir.is_dir() {
        Ok(dir)
    } else {
        Err(invalid("no rebase with a todo list is in progress"))
    }
}

/// The steps a stopped rebase still has to do, the next one first.
pub fn remaining_todo(runner: &GitRunner) -> Result<TodoList> {
    let file = std::fs::read(rebase_dir(runner)?.join("git-rebase-todo"))?;
    parse(&file, &std::path::absolute(message_dir(runner)?)?)
}

/// Drops the message steps of a group that is under way once one of its steps has a new
/// message: the old one would be applied last and win.
fn without_replaced_messages(items: &[TodoItem], dir: &Path) -> Vec<TodoItem> {
    let prefix = quoted_prefix(dir);
    let number = |item: &TodoItem, suffix| {
        (item.command == TodoCommand::Exec)
            .then(|| marker(item.argument.as_bytes(), &prefix, suffix))
            .flatten()
    };
    let amend = AMEND.strip_prefix(b"exec ").unwrap_or(AMEND);
    let mut replaced = Vec::new();
    for (at, item) in items.iter().enumerate() {
        if !item.argument.as_bytes().starts_with(amend) {
            continue;
        }
        let Some(n) = number(item, ".msg'") else {
            continue;
        };
        for earlier in items[..at].iter().rev() {
            if earlier.message.is_some() {
                replaced.push(n);
                break;
            }
            if earlier.command.is_head() {
                break;
            }
        }
    }
    items
        .iter()
        .filter(|item| {
            ![".before'", ".head'", ".msg'"]
                .iter()
                .any(|suffix| number(item, suffix).is_some_and(|n| replaced.contains(&n)))
        })
        .cloned()
        .collect()
}

/// Replaces the steps a stopped rebase still has to do (`rebase --edit-todo`). Start from
/// [`remaining_todo`]. Nothing runs until the rebase is continued.
///
/// If the steps left changed since `todo` was read (the rebase went on elsewhere), nothing is
/// replaced and the outcome is [`Outcome::Failed`](crate::Outcome::Failed): read the list again.
pub fn edit_todo(
    runner: &GitRunner,
    todo: &TodoList,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<OperationResult> {
    let rebase = rebase_dir(runner)?;
    if operation_state(runner)?.is_some_and(|s| s.unstarted) {
        return Err(invalid("the rebase never started, abort it"));
    }
    let date = rebase.join("cdate_is_adate").exists();
    let before = Before::start(runner)?;
    let dir = std::path::absolute(message_dir(runner)?)?;
    std::fs::create_dir_all(&dir)?;
    let new = dir.join("todo.new");
    let items = without_replaced_messages(&todo.items, &dir);
    std::fs::write(&new, render(&items, &dir, date)?)?;
    let original = dir.join("todo.original");
    std::fs::write(&original, &todo.original)?;
    let original = (!todo.original.is_empty()).then_some(original.as_path());
    let editor = replace_todo(&new, original);
    let quiet = no_editor(runner).with_env("GIT_SEQUENCE_EDITOR", editor);
    let mut args: Vec<OsString> = INTERACTIVE_CONFIG.map(OsString::from).to_vec();
    args.extend([OsStr::new("rebase").to_owned(), "--edit-todo".into()]);
    let result = run_shown(&quiet, &args, context, &mut on_event);
    before.finish(runner, result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(bytes: &[u8]) -> PathBuf {
        PathBuf::from(OsStr::from_bytes(bytes))
    }

    #[test]
    fn lines_round_trip() {
        let a = "a".repeat(40);
        let file = format!(
            "label onto\nreset onto # base\npick {a} one two\nfixup -C {a} amend! one\n\
             merge -C {a} side # Merge side\nmerge other # new\nexec make -j4 test\nbreak\n\
             update-ref refs/heads/x\nnoop\n\n# comment\n"
        );
        let dir = path(b"/nowhere");
        let list = parse(file.as_bytes(), &dir).unwrap();
        let commands: Vec<TodoCommand> = list.items.iter().map(|i| i.command).collect();
        use TodoCommand as C;
        assert_eq!(
            commands,
            [
                C::Label,
                C::Reset,
                C::Pick,
                C::FixupMessage,
                C::Merge,
                C::Merge,
                C::Exec,
                C::Break,
                C::UpdateRef,
                C::Noop
            ]
        );
        assert_eq!(list.items[2].subject, "one two");
        assert_eq!(list.items[4].argument, "side");
        assert_eq!(list.items[5].commit, None);
        let rendered = render(&list.items, &dir, false).unwrap();
        let again = parse(&rendered, &dir).unwrap();
        assert_eq!(again.items, list.items);
    }

    #[test]
    fn newer_git_marks_the_subject_as_a_comment() {
        let line = format!("pick {} # subject", "b".repeat(40));
        assert_eq!(parse_line(&line).unwrap().subject, "subject");
    }

    #[test]
    fn messages_become_exec_steps_and_back() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().join("it's here");
        let pick = |command, message: Option<&str>| TodoItem {
            commit: Some(ObjectId::from_bytes([1; 20])),
            message: message.map(str::to_owned),
            ..TodoItem::new(command)
        };
        use TodoCommand as C;
        let items = [
            pick(C::Reword, Some("first\n\n# kept")),
            pick(C::Drop, None),
            pick(C::Fixup, None),
            pick(C::Pick, None),
        ];
        let file = render(&items, &dir, true).unwrap();
        let text = String::from_utf8(file.clone()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 6, "{text}");
        assert!(lines[0].starts_with("exec git rev-parse -q --verify HEAD >"));
        assert!(lines[1].starts_with("pick "), "{text}");
        assert!(lines[4].starts_with("exec test "), "{text}");
        assert!(lines[4].contains("GIT_COMMITTER_DATE="), "{text}");
        let list = parse(&file, &dir).unwrap();
        assert_eq!(list.items.len(), 4);
        // The message ends up on the last step of the group.
        assert_eq!(list.items[2].message.as_deref(), Some("first\n\n# kept"));
        // The amend of a group that is under way stays.
        let rest = lines[3..].join("\n");
        let list = parse(rest.as_bytes(), &dir).unwrap();
        assert_eq!(list.items[1].command, C::Exec);
    }

    #[test]
    fn invalid_steps_are_refused() {
        let dir = path(b"/nowhere");
        let exec = |argument: &str| TodoItem {
            argument: argument.into(),
            ..TodoItem::new(TodoCommand::Exec)
        };
        for item in [
            TodoItem::new(TodoCommand::Pick),
            exec(""),
            exec("a\nb"),
            TodoItem {
                message: Some("m".into()),
                ..exec("true")
            },
        ] {
            assert!(
                render(std::slice::from_ref(&item), &dir, false).is_err(),
                "{item:?}"
            );
        }
    }
}
