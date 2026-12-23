//! A step of a rebase that was cut off.
//!
//! git moves a step from `git-rebase-todo` to `done` **before** it runs it. After a cancel, a
//! kill or a crash, `rebase --continue` so goes on with the next step, and the commit is gone
//! from the branch. Nothing records the cut; it is told from git's files, also for a rebase
//! another program started:
//!
//! * git stopped by itself (conflict, `edit`, empty commit, rejected commit) if `stopped-sha`,
//!   `message` or `amend` is there; git removes all three before each step. A step git refused
//!   (files in the way, a lock) is back at the top of the todo list.
//! * Else the last line of `done` ran to its end, was made into a commit (`rewritten-list`,
//!   `rewritten-pending`, or HEAD shows it), or was cut off.
//!
//! In doubt a step counts as not done: running a commit a second time changes nothing, while
//! leaving it out loses it. Where running it could do harm, continuing is refused.
//!
//! A step whose whole result is staged is committed by this crate, as git commits a step that
//! ran through: `git rebase --continue` would take the comment lines out of the message, and
//! would forget the group a `squash` or `fixup` is in. Only the last step of a group with a
//! `squash` is left to git, which tidies up the message of the group.
//!
//! Not told apart: a user's `exec` that was cut off from one that failed (git goes on after
//! both, and so does this crate).

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::conflicts::list_conflicts;
use crate::error::Result;
use crate::head_log::Place;
use crate::object_id::ObjectId;
use crate::rebase::{self, TodoCommand, TodoItem};
use crate::remote::git_paths;
use crate::runner::GitRunner;
use crate::sequencer::{comment_string, head_id, index_is_clean, invalid, rev_id, state_line};

/// The last step of `done`, where git did not see it through.
pub(crate) struct Cut {
    pub(crate) kind: Kind,
    step: TodoItem,
    /// Its line, as git wrote it.
    line: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Nothing of it has to be kept: run it again.
    Rerun,
    /// Its whole result is staged: commit it.
    Staged,
    /// It made its commit, only git did not record that.
    Committed,
    /// It must not be run; the text says why.
    Blocked { why: String, partly_changed: bool },
}

/// Whether a step made its commit.
enum Made {
    Yes,
    No,
    Unsure,
}

fn read(path: PathBuf) -> Vec<u8> {
    std::fs::read(path).unwrap_or_default()
}

/// Writes through a new file: git's files are never left half written.
fn write(path: &Path, content: &[u8]) -> Result<()> {
    let mut new = path.as_os_str().to_owned();
    new.push(".gitextrust");
    std::fs::write(&new, content)?;
    std::fs::rename(&new, path)?;
    Ok(())
}

fn remove(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

fn parse(line: &[u8]) -> Option<TodoItem> {
    rebase::parse_line(&String::from_utf8_lossy(line)).ok()
}

fn same_step(a: &TodoItem, b: &TodoItem) -> bool {
    a.command == b.command && a.commit == b.commit && a.argument == b.argument
}

fn melds(command: TodoCommand) -> bool {
    matches!(
        command,
        TodoCommand::Squash
            | TodoCommand::Fixup
            | TodoCommand::FixupMessage
            | TodoCommand::FixupEditMessage
    )
}

fn is_merge(command: TodoCommand) -> bool {
    matches!(command, TodoCommand::Merge | TodoCommand::MergeReword)
}

impl Cut {
    /// A step that makes a commit; only such a step can be skipped.
    fn commits(&self) -> bool {
        let command = self.step.command;
        melds(command)
            || is_merge(command)
            || matches!(
                command,
                TodoCommand::Pick | TodoCommand::Reword | TodoCommand::Edit
            )
    }

    /// An `edit` step that made its commit: the rebase stops here.
    pub(crate) fn edit_made(&self) -> bool {
        self.kind == Kind::Committed && self.step.command == TodoCommand::Edit
    }

    /// The step makes a commit and is not done: it needs HEAD where the rebase left it.
    pub(crate) fn builds_on_head(&self) -> bool {
        self.kind != Kind::Committed && self.commits()
    }

    /// The commit of a step that was cut off.
    pub(crate) fn current(&self) -> Option<ObjectId> {
        self.step.commit.filter(|_| self.commits())
    }

    /// Continuing is refused: why.
    pub(crate) fn refusal(&self) -> Option<&str> {
        match &self.kind {
            Kind::Blocked { why, .. } => Some(why),
            _ => None,
        }
    }
}

/// The step of the rebase in `dir` (`rebase-merge`) that was cut off, or that made a commit git
/// did not record. `None` in every state git leaves by itself.
pub(crate) fn find(runner: &GitRunner, dir: &Path) -> Result<Option<Cut>> {
    let stopped = ["stopped-sha", "message", "amend"];
    if stopped.iter().any(|name| dir.join(name).exists()) {
        return Ok(None);
    }
    let done = read(dir.join("done"));
    let Some(line) = rebase::steps(&done).last() else {
        return Ok(None);
    };
    let Some(step) = parse(line) else {
        return Ok(None);
    };
    let todo = read(dir.join("git-rebase-todo"));
    let next = rebase::steps(&todo).next().and_then(parse);
    // git put it back itself: it runs anyway.
    if next.is_some_and(|next| same_step(&next, &step)) {
        return Ok(None);
    }
    if !list_conflicts(runner)?.is_empty() {
        return Ok(None);
    }
    let mut cut = Cut {
        kind: Kind::Rerun,
        step,
        line: line.to_vec(),
    };
    use TodoCommand as C;
    match cut.step.command {
        C::Drop | C::Noop | C::Break => return Ok(None),
        C::Exec => {
            if !own_exec_unfinished(runner, line)? {
                return Ok(None);
            }
        }
        C::Label | C::UpdateRef => {}
        C::Reset => cut.kind = reset_kind(runner, dir, &cut.step)?,
        _ => {
            let Some(kind) = commit_kind(runner, dir, &cut.step, &done)? else {
                return Ok(None);
            };
            cut.kind = kind;
        }
    }
    Ok(Some(cut))
}

/// One of the `exec` lines that set messages, which did not get to its end.
fn own_exec_unfinished(runner: &GitRunner, line: &[u8]) -> Result<bool> {
    let dir = std::path::absolute(crate::sequencer::message_dir(runner)?)?;
    let prefix = rebase::quoted_prefix(&dir);
    let number = |suffix| rebase::marker(line, &prefix, suffix);
    Ok(if line.starts_with(rebase::AMEND) {
        // The amend says when it is through, also when it failed.
        number(".ran'").is_some_and(|n| !dir.join(format!("{n}.ran")).exists())
    } else {
        // The others cannot fail, and doing them again changes nothing.
        (line.starts_with(rebase::BEFORE)
            && (number(".before'").is_some() || number(".head'").is_some()))
            || (line.starts_with(rebase::CHECK) && number(".head'").is_some())
    })
}

fn short(id: &ObjectId) -> String {
    id.to_hex().to_string().chars().take(10).collect()
}

/// `commit 0123456789 (subject)`.
fn named(runner: &GitRunner, step: &TodoItem) -> Result<String> {
    let Some(id) = step.commit else {
        return Ok(format!("the merge of {}", step.argument));
    };
    let subject = meta(runner, &id.to_hex().to_string())?
        .map(|m| m.subject)
        .unwrap_or_default();
    Ok(format!("commit {} ({subject})", short(&id)))
}

struct Meta {
    name: String,
    email: String,
    date: String,
    subject: String,
    parents: Vec<String>,
}

fn meta(runner: &GitRunner, rev: &str) -> Result<Option<Meta>> {
    let out = runner.run([
        "log",
        "-1",
        "--no-show-signature",
        "--encoding=UTF-8",
        "--format=%an%x00%ae%x00%at%x00%s%x00%P",
        rev,
        "--",
    ])?;
    let text = out.stdout_lossy();
    let mut fields = text.trim_end_matches('\n').split('\0').map(str::to_owned);
    let mut next = || fields.next();
    Ok(match (next(), next(), next(), next(), next()) {
        (Some(name), Some(email), Some(date), Some(subject), Some(parents)) if out.success() => {
            Some(Meta {
                name,
                email,
                date,
                subject,
                parents: parents.split_whitespace().map(str::to_owned).collect(),
            })
        }
        _ => None,
    })
}

fn message_of(runner: &GitRunner, rev: &str) -> Result<String> {
    let out = runner.run_ok([
        "log",
        "-1",
        "--no-show-signature",
        "--encoding=UTF-8",
        "--format=%B",
        rev,
        "--",
    ])?;
    Ok(out.stdout_lossy())
}

/// The message without comments and superfluous blank lines, as git cleans it up.
fn stripped(runner: &GitRunner, message: &str) -> Result<String> {
    let out = runner.run_ok_with_input(["stripspace", "--strip-comments"], message.as_bytes())?;
    Ok(out.stdout_lossy().trim_end().to_owned())
}

/// What `merge-tree` makes of its arguments: the tree, or nothing where it conflicts. `None`
/// where git cannot tell (older than 2.40).
fn merge_tree(runner: &GitRunner, args: &[&str]) -> Result<Option<Option<String>>> {
    let mut all = vec!["merge-tree", "--write-tree", "--no-messages"];
    all.extend(args);
    let out = runner.run(all)?;
    Ok(match out.code {
        Some(0) => Some(out.stdout_lossy().lines().next().map(str::to_owned)),
        Some(1) => Some(None),
        _ => None,
    })
}

/// What the result of a change applied onto HEAD is compared with.
#[derive(Debug, Clone, Copy)]
enum Against {
    Head,
    Index,
}

/// Whether applying `commit` onto HEAD, as a pick does it, gives `against`; `None` where git
/// cannot tell.
fn pick_gives(runner: &GitRunner, commit: &ObjectId, against: Against) -> Result<Option<bool>> {
    let commit = commit.to_hex().to_string();
    let base = format!("--merge-base={commit}^");
    if let Some(tree) = merge_tree(runner, &[&base, "HEAD", &commit])? {
        return is_tree(runner, tree, against).map(Some);
    }
    // git before 2.40, or a commit without a parent.
    let base = match rev_id(runner, &format!("{commit}^"))? {
        Some(parent) => parent.to_hex().to_string(),
        None => {
            let args = ["hash-object", "-t", "tree", "--stdin"];
            let empty = runner.run_ok_with_input(args, b"")?.stdout_lossy();
            empty.trim_end().to_owned()
        }
    };
    merged_files(runner, &base, &commit, against)
}

/// Whether merging `other` into HEAD gives `against`; `None` where git cannot tell.
fn merge_gives(runner: &GitRunner, other: &str, against: Against) -> Result<Option<bool>> {
    if let Some(tree) = merge_tree(runner, &["HEAD", other])? {
        return is_tree(runner, tree, against).map(Some);
    }
    // git before 2.38. With several merge bases, git merges those first.
    let bases = runner.run(["merge-base", "--all", "HEAD", other])?;
    match bases
        .stdout_lossy()
        .split_whitespace()
        .collect::<Vec<_>>()
        .as_slice()
    {
        [base] => merged_files(runner, base, other, against),
        _ => Ok(None),
    }
}

/// HEAD or the index is `tree`; a merge that conflicts has none.
fn is_tree(runner: &GitRunner, tree: Option<String>, against: Against) -> Result<bool> {
    let Some(tree) = tree else {
        return Ok(false);
    };
    Ok(match against {
        Against::Head => {
            let head = runner.run_ok(["rev-parse", "HEAD^{tree}"])?.stdout_lossy();
            tree == head.trim_end()
        }
        // Unlike `write-tree`, this leaves the index alone.
        Against::Index => runner
            .run(["diff-index", "--cached", "--quiet", &tree, "--"])?
            .success(),
    })
}

/// Mode and object id of a file; `None` where there is none.
type Entry = Option<(String, String)>;

/// A file that differs, from a raw diff.
struct Changed {
    /// Where it was.
    from: Vec<u8>,
    path: Vec<u8>,
    old: Entry,
    new: Entry,
}

/// The files of a `diff-tree` or `diff-index` with `--raw -z`.
fn raw_diff(runner: &GitRunner, args: &[&str]) -> Result<Vec<Changed>> {
    let out = runner.run_ok(args)?.stdout;
    let mut fields = out.split(|&b| b == 0);
    let mut changed = Vec::new();
    while let Some(head) = fields.next().filter(|f| f.starts_with(b":")) {
        let head = String::from_utf8_lossy(&head[1..]);
        let words: Vec<&str> = head.split(' ').collect();
        let [old_mode, new_mode, old, new, status] = words[..] else {
            return Err(invalid("unexpected output of git diff"));
        };
        let entry =
            |mode: &str, id: &str| (mode != "000000").then(|| (mode.to_owned(), id.to_owned()));
        let from = fields.next().unwrap_or_default().to_vec();
        let path = if status.starts_with(['R', 'C']) {
            fields.next().unwrap_or_default().to_vec()
        } else {
            from.clone()
        };
        changed.push(Changed {
            from,
            path,
            old: entry(old_mode, old),
            new: entry(new_mode, new),
        });
    }
    Ok(changed)
}

/// What `theirs` made of `base`, merged with what `ours` made of it. `None` if only one with
/// more knowledge than three values can tell.
fn pick_of<T: PartialEq>(base: T, ours: T, theirs: T) -> Option<T> {
    if ours == base {
        Some(theirs)
    } else if theirs == base || theirs == ours {
        Some(ours)
    } else {
        None
    }
}

/// The content of the blobs merged: its id, `None` if it conflicts.
fn merge_blobs(runner: &GitRunner, ids: [&str; 3]) -> Result<Option<String>> {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let name = format!(
        "gitextrust-merge-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    let dir = git_paths(runner, &[&name])?.pop().unwrap_or_default();
    let dir = std::path::absolute(dir)?;
    std::fs::create_dir_all(&dir)?;
    let merged = (|| {
        let files = ["ours", "base", "theirs"].map(|name| dir.join(name));
        for (file, id) in files.iter().zip(ids) {
            std::fs::write(file, runner.run_ok(["cat-file", "blob", id])?.stdout)?;
        }
        let mut args: Vec<OsString> = vec!["merge-file".into(), "-p".into(), "-q".into()];
        args.extend(files.map(OsString::from));
        let out = runner.run(args)?;
        if !out.success() {
            return Ok(None);
        }
        let args = ["hash-object", "--no-filters", "--stdin"];
        let id = runner.run_ok_with_input(args, &out.stdout)?.stdout_lossy();
        Ok(Some(id.trim_end().to_owned()))
    })();
    let _ = std::fs::remove_dir_all(&dir);
    merged
}

/// What [`merge_tree`] tells, for a git that cannot: the files `theirs` changed against `base`
/// are merged one by one, renames in HEAD followed. Neither index nor work tree is used. `None`
/// for whatever takes more than that (a conflict here, a merge driver, a moved directory).
fn merged_files(
    runner: &GitRunner,
    base: &str,
    theirs: &str,
    against: Against,
) -> Result<Option<bool>> {
    let diff = ["diff-tree", "-r", "-z", "--no-abbrev"];
    let their = raw_diff(
        runner,
        &[&diff[..], &["--no-renames", base, theirs]].concat(),
    )?;
    let ours = raw_diff(runner, &[&diff[..], &["-M", base, "HEAD"]].concat())?;
    let mut moved = HashMap::new();
    let mut added = HashMap::new();
    for file in &ours {
        match file.old {
            Some(_) => moved.insert(&file.from, file),
            None => None,
        };
        added.insert(&file.path, &file.new);
    }
    // The files the change touches: where they are in HEAD, and what they become.
    let mut expected: HashMap<Vec<u8>, (Entry, Entry)> = HashMap::new();
    for file in their {
        let (path, head) = match (&file.old, moved.get(&file.from)) {
            (Some(_), Some(ours)) => (ours.path.clone(), ours.new.clone()),
            (Some(old), None) => (file.path.clone(), Some(old.clone())),
            (None, _) => {
                let head = added.get(&file.path).and_then(|&new| new.clone());
                (file.path.clone(), head)
            }
        };
        // Renamed here and deleted there.
        if path != file.path && file.new.is_none() {
            return Ok(None);
        }
        let merged = match pick_of(file.old.clone(), head.clone(), file.new.clone()) {
            Some(merged) => merged,
            None => {
                let (Some(old), Some(head), Some(new)) = (&file.old, &head, &file.new) else {
                    return Ok(None);
                };
                if [old, head, new].iter().any(|e| !e.0.starts_with("100")) {
                    return Ok(None);
                }
                let Some(mode) = pick_of(&old.0, &head.0, &new.0) else {
                    return Ok(None);
                };
                let id = match pick_of(&old.1, &head.1, &new.1) {
                    Some(id) => id.clone(),
                    None => match merge_blobs(runner, [&head.1, &old.1, &new.1])? {
                        Some(id) => id,
                        None => return Ok(None),
                    },
                };
                Some((mode.clone(), id))
            }
        };
        expected.insert(path, (head, merged));
    }
    Ok(Some(match against {
        Against::Head => expected.values().all(|(head, merged)| head == merged),
        Against::Index => {
            let args = [
                "diff-index",
                "--cached",
                "-z",
                "--no-renames",
                "--no-abbrev",
                "HEAD",
                "--",
            ];
            let mut staged: HashMap<Vec<u8>, Entry> = raw_diff(runner, &args)?
                .into_iter()
                .map(|file| (file.path, file.new))
                .collect();
            let all = expected
                .into_iter()
                .all(|(path, (head, merged))| staged.remove(&path).unwrap_or(head) == merged);
            all && staged.is_empty()
        }
    }))
}

/// HEAD has the whole change of `commit` already; `None` where git cannot tell.
fn contained(runner: &GitRunner, commit: &ObjectId) -> Result<Option<bool>> {
    pick_gives(runner, commit, Against::Head)
}

/// What a label of a `--rebase-merges` list names.
fn label(runner: &GitRunner, name: &str) -> Result<Option<ObjectId>> {
    Ok(
        match rev_id(runner, &format!("refs/rewritten/{name}^{{commit}}"))? {
            Some(id) => Some(id),
            None if !name.starts_with('-') => rev_id(runner, &format!("{name}^{{commit}}"))?,
            None => None,
        },
    )
}

fn merged_labels(runner: &GitRunner, step: &TodoItem) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    for name in step.argument.split_whitespace() {
        if let Some(id) = label(runner, name)? {
            ids.push(id.to_hex().to_string());
        }
    }
    Ok(ids)
}

/// Tracked files differ from the index.
fn tracked_changes(runner: &GitRunner) -> Result<bool> {
    let out = runner.run_ok([
        "status",
        "--porcelain",
        "-z",
        "--no-renames",
        "--untracked-files=no",
        "--ignore-submodules=all",
    ])?;
    Ok(out
        .stdout
        .split(|&b| b == 0)
        .any(|r| r.len() > 3 && r[2] == b' ' && r[1] != b' '))
}

/// Untracked files where `from..to` adds one: what half a checkout leaves.
fn in_the_way(runner: &GitRunner, from: Option<&str>, to: &str) -> Result<Vec<String>> {
    let mut args = vec![
        "diff-tree",
        "-r",
        "-z",
        "--no-commit-id",
        "--name-only",
        "--no-renames",
        "--diff-filter=A",
    ];
    match from {
        Some(from) => args.extend([from, to]),
        None => args.extend(["--root", to]),
    }
    let added = runner.run_ok(args)?.stdout;
    let others = runner
        .run_ok([
            "ls-files",
            "-z",
            "--others",
            "--exclude-standard",
            "--full-name",
            ":/",
        ])?
        .stdout;
    let added: HashSet<&[u8]> = added.split(|&b| b == 0).collect();
    Ok(others
        .split(|&b| b == 0)
        .filter(|path| !path.is_empty() && added.contains(path))
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect())
}

fn partly(runner: &GitRunner, step: &TodoItem, files: &[String]) -> Result<Kind> {
    let mut why = format!(
        "git was stopped while it checked out the files of {}: the work tree is partly changed. \
         Nothing was discarded. Look at the changes, restore the files (or move them away) and \
         continue, or abort",
        if step.command == TodoCommand::Reset {
            format!("'reset {}'", step.argument)
        } else {
            named(runner, step)?
        }
    );
    if !files.is_empty() {
        why.push_str(&format!(
            "; untracked files in the way: {}",
            files.join(", ")
        ));
    }
    Ok(Kind::Blocked {
        why,
        partly_changed: true,
    })
}

/// The new ids of `rewritten-list`, and how often `commit` was recorded as old one.
fn rewritten(dir: &Path, commit: Option<ObjectId>) -> (Vec<String>, usize) {
    let commit = commit.map(|id| id.to_hex().to_string());
    let list = String::from_utf8_lossy(&read(dir.join("rewritten-list"))).into_owned();
    let pending = String::from_utf8_lossy(&read(dir.join("rewritten-pending"))).into_owned();
    let mut new = Vec::new();
    let mut count = 0;
    for line in list.lines().chain(pending.lines()) {
        let mut words = line.split_whitespace();
        if words.next() == commit.as_deref() && commit.is_some() {
            count += 1;
        }
        new.extend(words.next().map(str::to_owned));
    }
    (new, count)
}

/// Commits that were HEAD before the last step: the new base, what earlier steps made, and what
/// they fast-forwarded to.
fn earlier_heads(dir: &Path, done: &[u8]) -> Vec<String> {
    let mut heads = rewritten(dir, None).0;
    heads.extend(state_line(dir.join("onto")));
    let steps: Vec<&[u8]> = rebase::steps(done).collect();
    for line in steps.iter().take(steps.len().saturating_sub(1)) {
        if let Some(id) = parse(line).and_then(|s| s.commit) {
            heads.push(id.to_hex().to_string());
        }
    }
    heads
}

fn reset_kind(runner: &GitRunner, dir: &Path, step: &TodoItem) -> Result<Kind> {
    let name = step.argument.split_whitespace().next().unwrap_or_default();
    let files = match label(runner, name)? {
        Some(to) => in_the_way(runner, Some("HEAD"), &to.to_hex().to_string())?,
        None => Vec::new(),
    };
    if !index_is_clean(runner)? || tracked_changes(runner)? || !files.is_empty() {
        return partly(runner, step, &files);
    }
    let head = head_id(runner)?.map(|id| id.to_hex().to_string());
    if let Some(head) = head
        && !earlier_heads(dir, &read(dir.join("done"))).contains(&head)
    {
        let contains = format!("--contains={head}");
        let refs = runner.run_ok(["for-each-ref", "--count=1", &contains])?;
        if refs.stdout.is_empty() {
            return Ok(Kind::Blocked {
                why: format!(
                    "'reset {name}' was cut off, and HEAD is at a commit no branch has: put a \
                     branch there before you continue with git on the command line, or abort"
                ),
                partly_changed: false,
            });
        }
    }
    Ok(Kind::Rerun)
}

/// The kind of a commit-making step, `None` if it is done and recorded.
fn commit_kind(
    runner: &GitRunner,
    dir: &Path,
    step: &TodoItem,
    done: &[u8],
) -> Result<Option<Kind>> {
    if let Some(commit) = step.commit {
        // git appends the line again when it runs a step it had refused: that is one step.
        let mut lines: Vec<&[u8]> = rebase::steps(done).collect();
        lines.dedup();
        let in_done = lines
            .iter()
            .filter(|l| parse(l).is_some_and(|s| s.commit == Some(commit)))
            .count();
        if rewritten(dir, Some(commit)).1 >= in_done {
            return Ok(None);
        }
    }
    let clean = index_is_clean(runner)?;
    let mut unknown = false;
    if !clean && !tracked_changes(runner)? {
        match staged_result(runner, dir, step)? {
            Some(true) => return Ok(Some(Kind::Staged)),
            Some(false) => {}
            None => unknown = true,
        }
    }
    match made(runner, dir, step, done)? {
        Made::Yes => return Ok(Some(Kind::Committed)),
        Made::Unsure => {
            return Ok(Some(Kind::Blocked {
                why: format!(
                    "cannot tell whether {} is already squashed into the last commit: look at \
                     that commit, then skip (which leaves it as it is) or abort",
                    named(runner, step)?
                ),
                partly_changed: false,
            }));
        }
        Made::No => {}
    }
    let files = match step.commit {
        Some(commit) if !is_merge(step.command) => {
            let commit = commit.to_hex().to_string();
            let parent = rev_id(runner, &format!("{commit}^"))?.map(|id| id.to_hex().to_string());
            in_the_way(runner, parent.as_deref(), &commit)?
        }
        _ => match merged_labels(runner, step)?.first() {
            Some(other) => in_the_way(runner, Some("HEAD"), other)?,
            None => Vec::new(),
        },
    };
    if tracked_changes(runner)? || !files.is_empty() {
        return Ok(Some(partly(runner, step, &files)?));
    }
    if !clean {
        let named = named(runner, step)?;
        let why = if unknown {
            let commit = step.commit.map(|id| id.to_hex().to_string());
            let keep = match commit {
                _ if melds(step.command) => "git commit --amend".to_owned(),
                Some(commit) => format!("git commit -C {commit}"),
                None => "git commit".to_owned(),
            };
            format!(
                "{named} was cut off, and this git cannot tell whether what is staged is what \
                 it makes. If it is, commit it with `{keep}`, which keeps its author and \
                 message, then skip; else commit or unstage your changes first, or skip it \
                 (which discards them) or abort"
            )
        } else {
            format!(
                "{named} was cut off, and what is staged is not what it makes: commit or unstage \
                 your changes first, or skip it (which discards them) or abort"
            )
        };
        return Ok(Some(Kind::Blocked {
            why,
            partly_changed: false,
        }));
    }
    Ok(Some(Kind::Rerun))
}

/// The index records exactly what the step makes; `None` where git cannot tell.
fn staged_result(runner: &GitRunner, dir: &Path, step: &TodoItem) -> Result<Option<bool>> {
    if !dir.join("author-script").exists() {
        return Ok(Some(false));
    }
    match step.commit {
        Some(commit) if !is_merge(step.command) => pick_gives(runner, &commit, Against::Index),
        _ => {
            let file = git_paths(runner, &["MERGE_HEAD"])?
                .pop()
                .unwrap_or_default();
            let text = String::from_utf8_lossy(&read(file)).into_owned();
            let heads: Vec<&str> = text.split_whitespace().collect();
            match heads.as_slice() {
                [other] if merged_labels(runner, step)? == [*other] => {
                    merge_gives(runner, other, Against::Index)
                }
                _ => Ok(Some(false)),
            }
        }
    }
}

/// Whether the step made its commit, although git did not record it.
fn made(runner: &GitRunner, dir: &Path, step: &TodoItem, done: &[u8]) -> Result<Made> {
    use TodoCommand as C;
    match step.command {
        C::Fixup | C::FixupMessage | C::FixupEditMessage => fixed_up(runner, dir, step),
        C::Squash => squashed(runner, dir, step),
        _ => {
            let Some(head) = head_id(runner)? else {
                return Ok(Made::No);
            };
            // Fast-forwarded to the commit.
            if step.commit == Some(head) {
                return Ok(Made::Yes);
            }
            let head = head.to_hex().to_string();
            if earlier_heads(dir, done).contains(&head) {
                return Ok(Made::No);
            }
            let Some(there) = meta(runner, &head)? else {
                return Ok(Made::No);
            };
            // A merge of the same heads, which was not there before the step.
            if is_merge(step.command) {
                let merged = merged_labels(runner, step)?;
                let same = there.parents.len() > 1 && there.parents[1..] == merged[..];
                return Ok(if same { Made::Yes } else { Made::No });
            }
            let Some(commit) = step.commit else {
                return Ok(Made::No);
            };
            let Some(original) = meta(runner, &commit.to_hex().to_string())? else {
                return Ok(Made::No);
            };
            let made = there.name == original.name
                && there.email == original.email
                && (there.date == original.date || dir.join("ignore_date").exists())
                && (there.subject == original.subject || step.command == C::Reword)
                // Another commit with the same author, date and subject is not this one. In doubt
                // it runs again: a commit that is there already only makes an empty stop.
                && contained(runner, &commit)?.unwrap_or(false);
            Ok(if made { Made::Yes } else { Made::No })
        }
    }
}

/// The `squash` and `fixup` steps of the group under way, from `current-fixups`, and whether the
/// last of them is `commit`.
fn fixups(dir: &Path, commit: Option<ObjectId>) -> (Vec<String>, bool) {
    let text = String::from_utf8_lossy(&read(dir.join("current-fixups"))).into_owned();
    let mut lines: Vec<String> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_owned)
        .collect();
    let commit = commit.map(|id| id.to_hex().to_string());
    let includes = lines.last().is_some_and(|l| {
        l.split_whitespace().nth(1).map(str::to_owned) == commit && commit.is_some()
    });
    if includes {
        lines.pop();
    }
    (lines, includes)
}

/// git's combined message without the part of commit number `number` and what follows it. The
/// part begins with a comment naming `#number` between two blank lines.
fn without_part<'a>(message: &'a str, comment: &str, number: usize) -> &'a str {
    let tag = format!("#{number}");
    let lines: Vec<&str> = message.split_inclusive('\n').collect();
    let blank = |line: Option<&&str>| line.is_none_or(|l| l.trim_end().is_empty());
    let mut at = message.len();
    let mut offset = 0;
    for (i, line) in lines.iter().enumerate() {
        let names = line.starts_with(comment)
            && line.find(&tag).is_some_and(|found| {
                !line[found + tag.len()..].starts_with(|c: char| c.is_ascii_digit())
            });
        if i > 0 && names && blank(lines.get(i - 1)) && blank(lines.get(i + 1)) {
            at = offset;
        }
        offset += line.len();
    }
    &message[..at]
}

/// Whether a `squash` made its commit: doing it again would add its message twice.
fn squashed(runner: &GitRunner, dir: &Path, step: &TodoItem) -> Result<Made> {
    let Some(commit) = step.commit else {
        return Ok(Made::No);
    };
    let (earlier, includes) = fixups(dir, step.commit);
    if !includes || !contained(runner, &commit)?.unwrap_or(true) {
        return Ok(Made::No);
    }
    let comment = comment_string(runner)?;
    let full = String::from_utf8_lossy(&read(dir.join("message-squash"))).into_owned();
    let cut = without_part(&full, &comment, earlier.len() + 2);
    let (with, without) = (stripped(runner, &full)?, stripped(runner, cut)?);
    let head = message_of(runner, "HEAD")?;
    let clean_head = stripped(runner, &head)?;
    Ok(if with == without {
        Made::No
    } else if head.trim_end() == full.trim_end() || clean_head == with {
        Made::Yes
    } else if clean_head == without {
        Made::No
    } else {
        // A hook may have changed the message.
        let message = message_of(runner, &commit.to_hex().to_string())?;
        let message = stripped(runner, &message)?;
        let body = match message.split_once('\n') {
            Some((first, rest)) if first.starts_with("squash!") => rest.trim(),
            None if message.starts_with("squash!") => "",
            _ => message.as_str(),
        };
        if !body.is_empty() && clean_head.contains(body) {
            Made::Unsure
        } else {
            Made::No
        }
    })
}

/// The group of HEAD goes on: the next step melds into it. As in git, an `exec` ends a group.
fn melds_next(dir: &Path) -> bool {
    let todo = read(dir.join("git-rebase-todo"));
    rebase::steps(&todo)
        .filter_map(parse)
        .find(|s| !matches!(s.command, TodoCommand::Drop | TodoCommand::Noop))
        .is_some_and(|s| melds(s.command))
}

/// Whether a `fixup` made its commit. Doing it again changes neither files nor message, so only
/// a certain `Yes` is given; it keeps a later skip from claiming to drop what HEAD has.
fn fixed_up(runner: &GitRunner, dir: &Path, step: &TodoItem) -> Result<Made> {
    let (earlier, includes) = fixups(dir, step.commit);
    let Some(commit) = step.commit.filter(|_| includes) else {
        return Ok(Made::No);
    };
    let commit_hex = commit.to_hex().to_string();
    let parent = format!("{commit_hex}^");
    let empty = runner
        .run(["diff-tree", "--quiet", &parent, &commit_hex])?
        .success();
    if empty || contained(runner, &commit)? != Some(true) {
        return Ok(Made::No);
    }
    // git heads the message of a group under way with the number of its commits, in a comment.
    let head = message_of(runner, "HEAD")?;
    let first = head.lines().next().unwrap_or_default();
    let count = first
        .starts_with(&comment_string(runner)?)
        .then(|| {
            first
                .split(|c: char| !c.is_ascii_digit())
                .find_map(|word| word.parse::<usize>().ok())
        })
        .flatten();
    // git commits `message-fixup` as it is, which may begin like that comment; after a `squash`
    // there is none, and the combination of the messages is committed without its comments.
    let fixup = String::from_utf8_lossy(&read(dir.join("message-fixup"))).into_owned();
    let made = if melds_next(dir) {
        count == Some(earlier.len() + 2)
    } else if !fixup.is_empty() && head.trim_end() == fixup.trim_end() {
        true
    } else if step.command == TodoCommand::Fixup {
        count.is_none()
    } else {
        let squash = String::from_utf8_lossy(&read(dir.join("message-squash"))).into_owned();
        let message = if fixup.is_empty() { squash } else { fixup };
        count.is_none() && stripped(runner, &head)? == stripped(runner, &message)?
    };
    Ok(if made { Made::Yes } else { Made::No })
}

/// Records the commit of a step as git does, where git was cut off before that.
fn record(runner: &GitRunner, dir: &Path, step: &TodoItem) -> Result<()> {
    let meld_next = melds_next(dir);
    let pending = dir.join("rewritten-pending");
    let mut text = read(pending.clone());
    if let Some(commit) = step.commit {
        text.extend_from_slice(format!("{}\n", commit.to_hex()).as_bytes());
    }
    if meld_next {
        return write(&pending, &text);
    }
    if let Some(head) = head_id(runner)? {
        let head = head.to_hex().to_string();
        let mut list = read(dir.join("rewritten-list"));
        for old in String::from_utf8_lossy(&text).split_whitespace() {
            list.extend_from_slice(format!("{old} {head}\n").as_bytes());
        }
        write(&dir.join("rewritten-list"), &list)?;
        remove(&pending)?;
    }
    // The group is over.
    if melds(step.command) {
        for name in ["current-fixups", "message-squash", "message-fixup"] {
            remove(&dir.join(name))?;
        }
    }
    Ok(())
}

/// The last step of `done` is a `squash` or `fixup`, and more of them follow.
pub(crate) fn melding_on(dir: &Path) -> bool {
    let done = read(dir.join("done"));
    let last = rebase::steps(&done).last().and_then(parse);
    last.is_some_and(|step| melds(step.command)) && melds_next(dir)
}

/// Every line of the message of `rev` is in `combined`, where git may have commented it out.
fn message_in(runner: &GitRunner, rev: &str, combined: &str) -> Result<bool> {
    let comment = comment_string(runner)?;
    let lines: HashSet<&str> = combined
        .lines()
        .flat_map(|line| {
            let plain = line.strip_prefix(&comment).map(str::trim);
            [Some(line.trim()), plain]
        })
        .flatten()
        .collect();
    let message = message_of(runner, rev)?;
    let mut said = message.lines().map(str::trim).filter(|l| !l.is_empty());
    let Some(first) = said.next() else {
        return Ok(false);
    };
    Ok(lines.contains(first) && said.all(|line| lines.contains(line)))
}

/// A `squash` or `fixup` changes the commit before it: why the cut off one must not, if HEAD is
/// not that commit. git notes no id of it; it is HEAD if only the rebase wrote HEAD since, or if
/// HEAD has the message git noted for it.
pub(crate) fn foreign_target(
    runner: &GitRunner,
    dir: &Path,
    cut: &Cut,
    place: Option<&Place>,
) -> Result<Option<String>> {
    if !melds(cut.step.command) || cut.kind == Kind::Committed {
        return Ok(None);
    }
    if place.is_some_and(|p| p.untouched) {
        return Ok(None);
    }
    let comment = comment_string(runner)?;
    let (earlier, _) = fixups(dir, cut.step.commit);
    let full = String::from_utf8_lossy(&read(dir.join("message-squash"))).into_owned();
    let combined = without_part(&full, &comment, earlier.len() + 2);
    if message_in(runner, "HEAD", combined)? {
        return Ok(None);
    }
    let mut back = None;
    for id in place.map_or(&[][..], |p| &p.since) {
        if message_in(runner, id, combined)? {
            back = Some(id);
            break;
        }
    }
    let head = meta(runner, "HEAD")?.map(|m| m.subject).unwrap_or_default();
    // Aborting takes the branch back: a commit of the user's would be left with no name.
    let keep = "abort the rebase, after `git branch <name>` if the commit at HEAD is to be kept";
    let way = match back {
        Some(id) => format!(
            "To go on, run `git reset --soft {id}`, which leaves the changes staged, and \
             continue; or {keep}"
        ),
        None => format!("To get out, {keep}"),
    };
    Ok(Some(format!(
        "{} is to be melded into the commit before it, but it cannot be told that HEAD \
         ('{head}') is that commit: going on could rewrite a commit of your own. {way}",
        named(runner, &cut.step)?
    )))
}

/// Takes back what git noted for a `squash` or `fixup` before it ran it.
fn unnote(runner: &GitRunner, dir: &Path, step: &TodoItem) -> Result<()> {
    let (earlier, includes) = fixups(dir, step.commit);
    if earlier.is_empty() {
        // git starts the group again from HEAD.
        if includes {
            for name in ["current-fixups", "message-squash", "message-fixup"] {
                remove(&dir.join(name))?;
            }
        }
        return Ok(());
    }
    let comment = comment_string(runner)?;
    let message = dir.join("message-squash");
    let full = String::from_utf8_lossy(&read(message.clone())).into_owned();
    let cut = without_part(&full, &comment, earlier.len() + 2);
    if cut.len() < full.len() {
        write(&message, format!("{}\n", cut.trim_end()).as_bytes())?;
    }
    write(&dir.join("current-fixups"), earlier.join("\n").as_bytes())
}

/// Puts the step back to the top of the todo list, as git does with one it refused.
fn put_back(dir: &Path, cut: &Cut) -> Result<()> {
    let todo = dir.join("git-rebase-todo");
    let mut text = cut.line.clone();
    text.push(b'\n');
    text.extend(read(todo.clone()));
    // Written first: should this program die now, git takes it as a step it put back.
    write(&todo, &text)?;
    let done = read(dir.join("done"));
    let mut lines: Vec<&[u8]> = done.split_inclusive(|&b| b == b'\n').collect();
    if let Some(at) = lines
        .iter()
        .rposition(|l| l.trim_ascii() == cut.line.as_slice())
    {
        lines.remove(at);
    }
    write(&dir.join("done"), &lines.concat())
}

/// Writes the files git leaves when it stops at a resolved step at the end of a group with a
/// `squash`, so that `--continue` commits what is staged and tidies up the message.
fn stop_at(runner: &GitRunner, dir: &Path, step: &TodoItem) -> Result<()> {
    let paths = git_paths(runner, &["MERGE_MSG"])?;
    let merge_msg = paths.first().cloned().unwrap_or_default();
    let message = read(dir.join("message-squash"));
    std::fs::write(merge_msg, &message)?;
    if let Some(head) = head_id(runner)? {
        write(
            &dir.join("amend"),
            format!("{}\n", head.to_hex()).as_bytes(),
        )?;
    }
    if let Some(commit) = step.commit {
        let id = format!("{}\n", commit.to_hex());
        write(&dir.join("stopped-sha"), id.as_bytes())?;
    }
    write(&dir.join("message"), &message)
}

/// The variables of `author-script`, which git writes as a shell script.
fn author_script(dir: &Path) -> Result<Vec<(&'static str, OsString)>> {
    let script = read(dir.join("author-script"));
    let bad = || invalid("git's author-script cannot be read");
    let mut variables = Vec::new();
    for name in ["GIT_AUTHOR_NAME", "GIT_AUTHOR_EMAIL", "GIT_AUTHOR_DATE"] {
        let value = script
            .split(|&b| b == b'\n')
            .find_map(|line| line.strip_prefix(name.as_bytes())?.strip_prefix(b"='"))
            .and_then(|value| value.strip_suffix(b"'"))
            .ok_or_else(bad)?;
        // A quote or `!` stands between two quoted parts: `'\''`.
        let mut plain = Vec::new();
        let mut rest = value;
        while let [first, tail @ ..] = rest {
            match rest {
                [b'\'', b'\\', escaped, b'\'', tail @ ..] => {
                    plain.push(*escaped);
                    rest = tail;
                }
                _ => {
                    plain.push(*first);
                    rest = tail;
                }
            }
        }
        variables.push((name, OsString::from_vec(plain)));
    }
    Ok(variables)
}

/// What `git rebase --continue` calls itself in the reflog.
pub(crate) const CONTINUE_ACTION: &str = "rebase (continue)";

/// A `git commit` of what a step left staged.
pub(crate) struct Commit {
    pub(crate) env: Vec<(&'static str, OsString)>,
    pub(crate) args: Vec<OsString>,
}

/// The commit git makes of a step that runs through: with its message as it is, the hooks of
/// that step and the author, dates and signature the rebase asks for. `message` replaces the
/// step's own.
fn commit_of(
    runner: &GitRunner,
    dir: &Path,
    step: &TodoItem,
    message: Option<&Path>,
) -> Result<Commit> {
    use TodoCommand as C;
    // A `squash` or `fixup` goes into the commit before it.
    let amend = melds(step.command);
    let ignore_date = dir.join("ignore_date").exists();
    let author_date = dir.join("cdate_is_adate").exists();
    // In HEAD's reflog the commit is one of the rebase.
    let mut env = vec![("GIT_REFLOG_ACTION", OsString::from(CONTINUE_ACTION))];
    let mut config: Vec<OsString> = Vec::new();
    let mut args: Vec<OsString> = vec!["commit".into()];
    let mut add = |arg: &str| args.push(arg.into());
    add("--allow-empty");
    add("--allow-empty-message");
    if amend {
        // git calls the hook once, when the rebase is done.
        add("--amend");
        add("--no-post-rewrite");
        if ignore_date {
            add("--date=now");
        }
        if author_date {
            let out = runner.run_ok(["log", "-1", "--format=%ad", "--date=raw", "HEAD", "--"])?;
            let date = format!("@{}", out.stdout_lossy().trim_end());
            env.push(("GIT_COMMITTER_DATE", date.into()));
        }
    } else {
        env.extend(author_script(dir)?);
        if author_date && let Some((_, date)) = env.last() {
            env.push(("GIT_COMMITTER_DATE", date.clone()));
        }
    }
    if ignore_date {
        // Empty is now.
        for (name, value) in &mut env {
            if name.ends_with("_DATE") {
                value.clear();
            }
        }
    }
    // git runs `pre-commit` and `commit-msg` for a `reword` only.
    if !matches!(step.command, C::Reword | C::MergeReword) {
        add("--no-verify");
    }
    let cleanup = runner.run(["config", "--get", "commit.cleanup"])?;
    if message.is_some() {
        add("--cleanup=whitespace");
    } else if matches!(cleanup.stdout.trim_ascii(), b"" | b"default") {
        add("--cleanup=verbatim");
    }
    let signing = read(dir.join("gpg_sign_opt"));
    let signing = signing.split(|&b| b == b'\n').next().unwrap_or_default();
    if signing.starts_with(b"-S") {
        args.push(OsString::from_vec(signing.to_vec()));
    }
    let file = match message {
        Some(file) => file.to_owned(),
        // Where a group of `fixup` steps ends, git takes the message from the other file.
        None if amend && !melds_next(dir) && dir.join("message-fixup").exists() => {
            dir.join("message-fixup")
        }
        None if amend => dir.join("message-squash"),
        None => {
            let merge_msg = git_paths(runner, &["MERGE_MSG"])?.pop().unwrap_or_default();
            match step.commit {
                Some(commit) if !merge_msg.exists() => {
                    let file = dir.join("gitextrust-message");
                    let message = message_of(runner, &commit.to_hex().to_string())?;
                    write(&file, message.as_bytes())?;
                    config = vec!["-c".into(), "i18n.commitEncoding=UTF-8".into()];
                    file
                }
                _ => merge_msg,
            }
        }
    };
    args.push("-F".into());
    args.push(std::path::absolute(file)?.into());
    config.append(&mut args);
    Ok(Commit { env, args: config })
}

/// Removes `CHERRY_PICK_HEAD`.
fn forget_pick(runner: &GitRunner) -> Result<()> {
    let args = ["update-ref", "--no-deref", "-d", "CHERRY_PICK_HEAD"];
    runner.clone().with_read_only(false).run_ok(args)?;
    Ok(())
}

/// Makes git's files those of the stop of an `edit` step whose commit is made.
fn stop_to_edit(runner: &GitRunner, dir: &Path, step: &TodoItem) -> Result<()> {
    let (Some(commit), Some(head)) = (step.commit, head_id(runner)?) else {
        return Ok(());
    };
    // git has neither of these at the stop; with the first it refuses to amend.
    if rev_id(runner, "CHERRY_PICK_HEAD")? == Some(commit) {
        forget_pick(runner)?;
        for path in git_paths(runner, &["MERGE_MSG"])? {
            remove(&path)?;
        }
    }
    // git takes it for the commit that changes staged at the stop go into.
    let message = message_of(runner, "HEAD")?;
    write(&dir.join("message"), message.as_bytes())?;
    let id = format!("{}\n", commit.to_hex());
    write(&dir.join("stopped-sha"), id.as_bytes())?;
    write(
        &dir.join("amend"),
        format!("{}\n", head.to_hex()).as_bytes(),
    )
}

/// [`stop_to_edit`] for an `edit` step that was cancelled after it made its commit.
pub(crate) fn keep_edit_stop(runner: &GitRunner, dir: &Path) -> Result<()> {
    match find(runner, dir)? {
        Some(cut) if cut.edit_made() => stop_to_edit(runner, dir, &cut.step),
        _ => Ok(()),
    }
}

/// What to do after [`before_continue`].
pub(crate) enum Next {
    /// `rebase --continue` does what is left of the step.
    Continue,
    /// Run this first, then [`committed`].
    Commit(Commit),
}

/// Makes git's files such that `rebase --continue` does what is left of the step. Call
/// [`Cut::refusal`] first. `message` is the file with the message the user gave.
pub(crate) fn before_continue(
    runner: &GitRunner,
    dir: &Path,
    cut: &Cut,
    message: Option<&Path>,
) -> Result<Next> {
    match &cut.kind {
        Kind::Rerun => {
            if melds(cut.step.command) {
                unnote(runner, dir, &cut.step)?;
            }
            put_back(dir, cut)?;
        }
        // The end of a group with a `squash`.
        Kind::Staged
            if melds(cut.step.command)
                && !melds_next(dir)
                && !dir.join("message-fixup").exists() =>
        {
            stop_at(runner, dir, &cut.step)?;
        }
        Kind::Staged => {
            // git would take the author from it, or refuse to amend.
            if rev_id(runner, "CHERRY_PICK_HEAD")?.is_some() {
                forget_pick(runner)?;
            }
            return commit_of(runner, dir, &cut.step, message).map(Next::Commit);
        }
        Kind::Committed if cut.edit_made() => stop_to_edit(runner, dir, &cut.step)?,
        Kind::Committed => record(runner, dir, &cut.step)?,
        Kind::Blocked { why, .. } => return Err(invalid(why.clone())),
    }
    Ok(Next::Continue)
}

/// Notes the commit of [`Next::Commit`]. `true` if the rebase stops here (`edit`): it must not
/// be continued now.
pub(crate) fn committed(runner: &GitRunner, dir: &Path, cut: &Cut) -> Result<bool> {
    remove(&dir.join("gitextrust-message"))?;
    let edit = cut.step.command == TodoCommand::Edit;
    if edit {
        stop_to_edit(runner, dir, &cut.step)?;
    } else {
        record(runner, dir, &cut.step)?;
    }
    Ok(edit)
}

/// What [`before_skip`] wrote and git has to use.
pub(crate) struct Skip {
    dir: PathBuf,
    head: Option<ObjectId>,
    done: Vec<u8>,
}

impl Skip {
    /// Takes the files back if git did not get to them: left there, they would make a later
    /// `--continue` drop the step although the skip did not happen.
    pub(crate) fn undo_unless_done(self, runner: &GitRunner) -> Result<()> {
        if read(self.dir.join("done")) == self.done && head_id(runner)? == self.head {
            for name in ["amend", "stopped-sha"] {
                remove(&self.dir.join(name))?;
            }
        }
        Ok(())
    }
}

impl Cut {
    /// Skipping is refused: why.
    pub(crate) fn skip_refusal(&self) -> Option<String> {
        (self.kind != Kind::Committed && !self.commits()).then(|| {
            format!(
                "there is no commit to skip: '{}' was cut off, continue to run it again",
                String::from_utf8_lossy(&self.line)
            )
        })
    }
}

/// Makes git's files such that `rebase --skip` gives the step up. Call
/// [`Cut::skip_refusal`] first.
pub(crate) fn before_skip(runner: &GitRunner, dir: &Path, cut: &Cut) -> Result<Option<Skip>> {
    if cut.kind == Kind::Committed {
        record(runner, dir, &cut.step)?;
        return Ok(None);
    }
    if !melds(cut.step.command) {
        return Ok(None);
    }
    // As after a conflict: git then takes the step out of the group and cleans up the message.
    let (mut lines, includes) = fixups(dir, cut.step.commit);
    let (Some(commit), Some(head)) = (cut.step.commit, head_id(runner)?) else {
        return Ok(None);
    };
    if lines.is_empty() && !includes {
        return Ok(None);
    }
    let command = if cut.step.command == TodoCommand::Squash {
        "squash"
    } else {
        "fixup"
    };
    lines.push(format!("{command} {}", commit.to_hex()));
    write(&dir.join("current-fixups"), lines.join("\n").as_bytes())?;
    write(
        &dir.join("amend"),
        format!("{}\n", head.to_hex()).as_bytes(),
    )?;
    write(
        &dir.join("stopped-sha"),
        format!("{}\n", commit.to_hex()).as_bytes(),
    )?;
    Ok(Some(Skip {
        dir: dir.to_owned(),
        head: Some(head),
        done: read(dir.join("done")),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn author_script_is_read_back() {
        let dir = tempfile::tempdir().unwrap();
        // As git quotes a name with both characters its shell quoting treats apart.
        std::fs::write(
            dir.path().join("author-script"),
            "GIT_AUTHOR_NAME='O'\\''Brien'\\!''\nGIT_AUTHOR_EMAIL='a@b'\n\
             GIT_AUTHOR_DATE='@1 +0000'\n",
        )
        .unwrap();
        let values: Vec<OsString> = author_script(dir.path())
            .unwrap()
            .into_iter()
            .map(|(_, value)| value)
            .collect();
        assert_eq!(values, ["O'Brien!", "a@b", "@1 +0000"]);
    }
}
