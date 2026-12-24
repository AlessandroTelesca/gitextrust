//! Repository maintenance: compress the database, recover lost objects, remove a stale
//! `index.lock`, and where the local configuration is.
//!
//! Port of the maintenance menu of `FormBrowse`, `FormVerify`, `LostObject` and
//! `IndexLockManager`.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::atomic_write::replace_file;
use crate::error::Result;
use crate::object_id::ObjectId;
use crate::progress::ProgressEvent;
use crate::remote::{RemoteContext, RemoteResult, git_paths};
use crate::runner::GitRunner;
use crate::sequencer::{invalid, run_shown};
use crate::submodules::populated_work_trees;
use crate::tag::delete_tags;

/// "Compress git database" (`git gc`). Git's own rules say how old unreachable objects must be
/// to be dropped.
pub fn gc(
    runner: &GitRunner,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<RemoteResult> {
    run_shown(runner, &["gc"], context, &mut on_event)
}

/// The check boxes of `FormVerify`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LostOptions {
    /// `--unreachable`: all unreachable objects, not only the ends of them.
    pub unreachable: bool,
    /// `--full`.
    pub full: bool,
    /// `--no-reflogs`: what only a reflog holds counts as lost. On by default.
    pub no_reflogs: bool,
}

impl Default for LostOptions {
    fn default() -> Self {
        LostOptions {
            unreachable: false,
            full: false,
            no_reflogs: true,
        }
    }
}

/// The type of a lost object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LostKind {
    /// A commit.
    Commit,
    /// An annotated tag.
    Tag,
    /// A directory.
    Tree,
    /// A file.
    Blob,
}

/// What fsck says about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LostState {
    /// Nothing points to it.
    Dangling,
    /// Only unreachable objects point to it.
    Unreachable,
    /// It is referred to and not there.
    Missing,
}

/// A row of "Recover lost objects". To put a tag or branch of one's own on a commit use
/// [`create_tag`](crate::create_tag) or [`create_branch`](crate::create_branch) with its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LostObject {
    /// Its id.
    pub id: ObjectId,
    /// Commit, blob, ...
    pub kind: LostKind,
    /// Dangling, unreachable or missing.
    pub state: LostState,
    /// Author of a commit, tagger of a tag.
    pub author: String,
    /// Subject of a commit; `name: subject` of a tag.
    pub subject: String,
    /// Seconds since 1970: commit date, tag date, or when the file of a loose blob was
    /// written.
    pub date: Option<i64>,
    /// First parent of a commit; the tagged object of a tag.
    pub parent: Option<ObjectId>,
    /// Name of a tag.
    pub tag_name: Option<String>,
}

/// What [`lost_objects`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LostObjects {
    /// Newest first, those without a date last.
    pub objects: Vec<LostObject>,
    /// Exit code and output of fsck: errors in the database are there.
    pub result: RemoteResult,
}

/// `<state> <type> <id>`.
fn parse_fsck(output: &[u8]) -> Vec<LostObject> {
    output
        .split(|&b| b == b'\n')
        .filter_map(|line| {
            let mut words = line.split(|&b| b == b' ');
            let state = match words.next()? {
                b"dangling" => LostState::Dangling,
                b"unreachable" => LostState::Unreachable,
                b"missing" => LostState::Missing,
                _ => return None,
            };
            let kind = match words.next()? {
                b"commit" => LostKind::Commit,
                b"tag" => LostKind::Tag,
                b"tree" => LostKind::Tree,
                b"blob" => LostKind::Blob,
                _ => return None,
            };
            Some(LostObject {
                id: ObjectId::from_hex(words.next()?.trim_ascii())?,
                kind,
                state,
                author: String::new(),
                subject: String::new(),
                date: None,
                parent: None,
                tag_name: None,
            })
        })
        .collect()
}

const COMMIT_FORMAT: &str = "--format=%H%x00%aN%x00%s%x00%ct%x00%P";

/// Fills in author, subject, date and parent of the commits: one git run, one per commit if
/// one of them is broken.
fn commit_data(runner: &GitRunner, objects: &mut [LostObject]) -> Result<()> {
    let is_commit = |o: &LostObject| o.kind == LostKind::Commit && o.state != LostState::Missing;
    let ids: String = objects
        .iter()
        .filter(|o| is_commit(o))
        .map(|o| format!("{}\n", o.id))
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    let args = [
        "log",
        "--no-walk=unsorted",
        "-z",
        "--no-show-signature",
        "--encoding=UTF-8",
        COMMIT_FORMAT,
        "--stdin",
    ];
    let mut records = Vec::new();
    let all = runner.run_with_input(args, ids.as_bytes())?;
    if all.success() {
        records = all.stdout;
    } else {
        for id in ids.lines() {
            let out = runner.run_with_input(args, id.as_bytes())?;
            if out.success() {
                records.extend(out.stdout);
                if records.last() != Some(&0) {
                    records.push(0);
                }
            }
        }
    }
    let fields: Vec<String> = records
        .split(|&b| b == 0)
        .map(|f| String::from_utf8_lossy(f).into_owned())
        .collect();
    let data: std::collections::HashMap<&str, &[String]> = fields
        .as_chunks::<5>()
        .0
        .iter()
        .map(|chunk| (chunk[0].as_str(), chunk.as_slice()))
        .collect();
    for object in objects.iter_mut().filter(|o| is_commit(o)) {
        if let Some(chunk) = data.get(object.id.to_hex().as_str()) {
            object.author.clone_from(&chunk[1]);
            object.subject.clone_from(&chunk[2]);
            object.date = chunk[3].parse().ok();
            object.parent = chunk[4].split(' ').next().and_then(|p| p.parse().ok());
        }
    }
    Ok(())
}

/// The header lines and the first line of the message of a tag object.
fn parse_tag(raw: &[u8], object: &mut LostObject) {
    let text = String::from_utf8_lossy(raw);
    let (header, message) = text.split_once("\n\n").unwrap_or((&text, ""));
    for line in header.lines() {
        if let Some(id) = line.strip_prefix("object ") {
            object.parent = id.parse().ok();
        } else if let Some(name) = line.strip_prefix("tag ") {
            object.tag_name = Some(name.to_owned());
        } else if let Some(tagger) = line.strip_prefix("tagger ")
            && let Some((name, rest)) = tagger.split_once(" <")
        {
            object.author = name.to_owned();
            object.date = rest
                .split_once("> ")
                .and_then(|(_, when)| when.split(' ').next()?.parse().ok());
        }
    }
    let subject = message.lines().next().unwrap_or_default();
    object.subject = match &object.tag_name {
        Some(name) => format!("{name}: {subject}"),
        None => subject.to_owned(),
    };
}

/// When the file of a loose object was written; packed objects have none.
fn loose_time(objects: &Path, id: ObjectId) -> Option<i64> {
    let hex = id.to_hex();
    let (dir, file) = hex.split_at(2);
    let modified = fs::metadata(objects.join(dir).join(file))
        .and_then(|m| m.modified())
        .ok()?;
    let since = modified.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(since.as_secs()).ok()
}

/// What the database holds that nothing refers to (`git fsck`). Blocks, long on a big
/// repository; cancel through `context`.
pub fn lost_objects(
    runner: &GitRunner,
    options: LostOptions,
    context: &RemoteContext,
    on_event: impl FnMut(ProgressEvent),
) -> Result<LostObjects> {
    let mut args = vec!["fsck", "--no-progress"];
    if options.unreachable {
        args.push("--unreachable");
    }
    if options.full {
        args.push("--full");
    }
    if options.no_reflogs {
        args.push("--no-reflogs");
    }
    let secrets = crate::remote::Secrets::default();
    let (result, stdout) = crate::remote::run(runner, &args, context, &secrets, on_event)?;
    let mut objects = parse_fsck(&stdout);
    commit_data(runner, &mut objects)?;
    let database = git_paths(runner, &["objects"])?.pop().unwrap_or_default();
    for object in &mut objects {
        if object.state == LostState::Missing {
            continue;
        }
        match object.kind {
            LostKind::Blob => object.date = loose_time(&database, object.id),
            LostKind::Tag => {
                let out = runner.run(["cat-file", "tag", &object.id.to_hex()])?;
                parse_tag(&out.stdout, object);
            }
            LostKind::Commit | LostKind::Tree => {}
        }
    }
    objects.sort_by_key(|o| std::cmp::Reverse(o.date));
    Ok(LostObjects { objects, result })
}

/// What to show for a lost object: a commit or tag as `git show` prints it (a patch), a file's
/// bytes, the listing of a tree.
pub fn lost_object_content(runner: &GitRunner, id: ObjectId, kind: LostKind) -> Result<Vec<u8>> {
    let hex = id.to_hex();
    let out = match kind {
        LostKind::Commit | LostKind::Tag => runner.run_ok([
            "show",
            "--no-show-signature",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            &hex,
            "--",
        ])?,
        LostKind::Blob => runner.run_ok(["cat-file", "blob", &hex])?,
        LostKind::Tree => runner.run_ok(["cat-file", "-p", &hex])?,
    };
    Ok(out.stdout)
}

/// How files of a type begin (`FormVerify`); the first match counts.
const SIGNATURES: [(&[u8], &str); 45] = [
    (br"{\rtf", "rtf"),
    (b"{", "json"),
    (b"#include", "cpp"),
    (b"import {", "js"),
    (b"import * as", "js"),
    (b"import \"", "js"),
    (b"export ", "js"),
    (b"import ", "java"),
    (b"from", "py"),
    (b"package", "go"),
    (b"namespace ", "fs"),
    (b"#!", "sh"),
    (b"[", "ini"),
    (b"using ", "cs"),
    (b"# ", "md"),
    (b"##", "md"),
    (b"<!doctype html", "html"),
    (b"<html", "html"),
    (b"<?xml", "xml"),
    (b"use ", "rs"),
    (b"%PDF", "pdf"),
    (b"PK", "zip"),
    (b"MZ", "exe"),
    (br"\document", "tex"),
    (b"\x89PNG", "png"),
    (b"\xff\xd8\xffQ", "jp2"),
    (b"\xff\xd8\xff", "jpg"),
    (b"\xff\x0a", "jxl"),
    (b"RIFF", "webp"),
    (b"<svg", "svg"),
    (b"BM", "bmp"),
    (b"7z", "7z"),
    (b"GIF", "gif"),
    (b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1", "doc"),
    (b"qoif", "qoi"),
    (b"Rar!", "rar"),
    (b"%!PS", "ps"),
    (b"OggS", "ogg"),
    (b"8BPS", "psf"),
    (b"ID3", "mp3"),
    (b"CD001", "iso"),
    (b"fLaC", "flac"),
    (b"FLIF", "flif"),
    (b"\x1aE\xdf\xa3", "mkv"),
    (b"<", "xml"),
];

/// The extension to propose for a blob, from how it begins; `txt` if nothing is known.
pub fn guess_extension(content: &[u8]) -> &'static str {
    SIGNATURES
        .iter()
        .find(|(start, _)| {
            content
                .get(..start.len())
                .is_some_and(|c| c.eq_ignore_ascii_case(start))
        })
        .map_or("txt", |s| s.1)
}

/// The file name GE proposes for a lost blob.
pub fn lost_file_name(id: ObjectId, content: &[u8]) -> String {
    format!("LOST_FOUND_{id}.{}", guess_extension(content))
}

/// Writes the blob to `path` (atomically; an existing file is replaced).
pub fn save_blob(runner: &GitRunner, id: ObjectId, path: &Path) -> Result<()> {
    let content = lost_object_content(runner, id, LostKind::Blob)?;
    replace_file(&runner.cwd().join(path), &content)?;
    Ok(())
}

/// "Save objects": writes the dangling objects into `lost-found` of the git directory
/// (`fsck --lost-found`), whose path is returned.
pub fn save_lost_objects(
    runner: &GitRunner,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<(RemoteResult, PathBuf)> {
    let args = ["fsck", "--lost-found", "--no-progress"];
    let writer = runner.clone().with_read_only(false);
    let result = run_shown(&writer, &args, context, &mut on_event)?;
    let dir = git_paths(runner, &["lost-found"])?
        .pop()
        .unwrap_or_default();
    Ok((result, dir))
}

/// "Remove": deletes the loose objects nothing refers to, reflogs included (`git prune`).
/// **They are gone for good: ask before.**
pub fn prune_lost_objects(
    runner: &GitRunner,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<RemoteResult> {
    run_shown(runner, &["prune"], context, &mut on_event)
}

/// The prefix of the tags "Restore selected" makes.
const RESTORED: &str = "LOST_FOUND_";

fn restored_tags(runner: &GitRunner) -> Result<Vec<String>> {
    let pattern = format!("refs/tags/{RESTORED}*");
    let out = runner.run_ok(["for-each-ref", "--format=%(refname)", &pattern])?;
    Ok(out
        .stdout_lossy()
        .lines()
        .filter_map(|name| name.strip_prefix("refs/tags/"))
        .map(str::to_owned)
        .collect())
}

/// Tags the objects `LOST_FOUND_<number>` (`LOST_FOUND_<name>` for a lost tag), so they are not
/// lost any more, and returns the names. Existing tags are never moved; GE deletes all of its
/// earlier ones first, which [`delete_lost_found_tags`] does when asked.
pub fn tag_lost_objects(runner: &GitRunner, objects: &[&LostObject]) -> Result<Vec<String>> {
    let mut taken: HashSet<String> = restored_tags(runner)?.into_iter().collect();
    let writer = runner.clone().with_read_only(false);
    let mut made = Vec::new();
    let mut number = 0;
    for object in objects {
        let mut name = object
            .tag_name
            .as_ref()
            .map(|tag| format!("{RESTORED}{tag}"))
            .filter(|name| !taken.contains(name));
        let name = loop {
            let name = name.take().unwrap_or_else(|| {
                number += 1;
                format!("{RESTORED}{number}")
            });
            if !taken.contains(&name) {
                break name;
            }
        };
        let full = format!("refs/tags/{name}");
        // The empty old value: only if there is no such ref.
        writer.run_ok(["update-ref", &full, &object.id.to_hex(), ""])?;
        taken.insert(name.clone());
        made.push(name);
    }
    Ok(made)
}

/// Deletes all `LOST_FOUND_` tags and returns their names.
pub fn delete_lost_found_tags(runner: &GitRunner) -> Result<Vec<String>> {
    let names = restored_tags(runner)?;
    if names.is_empty() {
        return Ok(names);
    }
    Ok(delete_tags(runner, &names)?.deleted)
}

/// Where the local configuration (`.git/config`) is, to edit it. A mistake in it stops git from
/// working in the repository: warn.
pub fn repository_config_path(runner: &GitRunner) -> Result<PathBuf> {
    Ok(git_paths(runner, &["config"])?.pop().unwrap_or_default())
}

/// A running git that may be holding a lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitProcess {
    /// Process id.
    pub pid: u32,
    /// Its command line, without secrets.
    pub command: String,
}

/// An `index.lock` that exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexLock {
    /// The file.
    pub path: PathBuf,
    /// The work tree it locks.
    pub work_tree: PathBuf,
    /// Since when it has not been written; `None` if that is in the future.
    pub age: Option<Duration>,
    /// git processes that seem to work in this repository. Empty does not prove the lock
    /// stale: only processes of this user are seen, and only by their directory and open
    /// files.
    pub users: Vec<GitProcess>,
    /// Tells a new lock from this one.
    identity: (u64, i64, i64),
}

fn identity(meta: &fs::Metadata) -> (u64, i64, i64) {
    (meta.ino(), meta.mtime(), meta.mtime_nsec())
}

/// Subcommands that never take the index lock, the ones this application keeps running.
const HARMLESS: [&str; 10] = [
    "log",
    "rev-list",
    "for-each-ref",
    "cat-file",
    "ls-tree",
    "config",
    "rev-parse",
    "show",
    "blame",
    "diff-tree",
];

/// The git processes that may hold `lock`: it is open in them, or they run in one of `roots`.
fn processes_using(lock: &Path, roots: &[PathBuf]) -> Vec<GitProcess> {
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
    let lock = real(lock);
    let roots: Vec<PathBuf> = roots.iter().map(|r| real(r)).collect();
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return found;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        let dir = entry.path();
        let Ok(name) = fs::read_to_string(dir.join("comm")) else {
            continue;
        };
        if name.trim_end() != "git" && !name.starts_with("git-") {
            continue;
        }
        let Ok(command_line) = fs::read(dir.join("cmdline")) else {
            continue;
        };
        let args: Vec<OsString> = command_line
            .split(|&b| b == 0)
            .filter(|a| !a.is_empty())
            .map(|a| OsString::from_vec(a.to_vec()))
            .collect();
        let mut rest = args.iter().skip(1);
        let mut subcommand = None;
        while let Some(arg) = rest.next() {
            if arg == "-c" || arg == "-C" {
                rest.next();
            } else if !arg.as_encoded_bytes().starts_with(b"-") {
                subcommand = arg.to_str();
                break;
            }
        }
        if subcommand.is_some_and(|s| HARMLESS.contains(&s)) {
            continue;
        }
        let holds = fs::read_dir(dir.join("fd")).is_ok_and(|fds| {
            fds.flatten()
                .any(|fd| fs::read_link(fd.path()).is_ok_and(|target| target == lock))
        });
        let works_there = fs::read_link(dir.join("cwd"))
            .is_ok_and(|cwd| roots.iter().any(|root| cwd.starts_with(root)));
        if holds || works_there {
            found.push(GitProcess {
                pid,
                command: crate::command_log::masked_line(args.iter().map(OsString::as_os_str)),
            });
        }
    }
    found.sort_by_key(|p| p.pid);
    found
}

fn lock_of(runner: &GitRunner) -> Result<Option<IndexLock>> {
    let out = runner.run_ok(["rev-parse", "--absolute-git-dir"])?;
    let line = out.stdout.strip_suffix(b"\n").unwrap_or(&out.stdout);
    let git_dir = PathBuf::from(OsString::from_vec(line.to_vec()));
    let path = git_paths(runner, &["index.lock"])?
        .pop()
        .unwrap_or_default();
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let work_tree = runner.cwd().to_owned();
    let users = processes_using(&path, &[work_tree.clone(), git_dir]);
    Ok(Some(IndexLock {
        age: meta
            .modified()
            .ok()
            .and_then(|at| SystemTime::now().duration_since(at).ok()),
        identity: identity(&meta),
        path,
        work_tree,
        users,
    }))
}

/// The `index.lock` files there are ("Delete index.lock"), with `submodules` also those of all
/// cloned submodules, as GE looks.
pub fn index_locks(runner: &GitRunner, submodules: bool) -> Result<Vec<IndexLock>> {
    let mut locks: Vec<IndexLock> = lock_of(runner)?.into_iter().collect();
    if submodules {
        for work_tree in populated_work_trees(runner)? {
            locks.extend(lock_of(&runner.in_dir(work_tree))?);
        }
    }
    Ok(locks)
}

/// Deletes a lock [`index_locks`] found. `false` if it is gone already. **Ask first**, showing
/// its age.
///
/// Refused if it is another lock by now, and, without `even_if_in_use`, while a git process
/// seems to work there: deleting the lock of a running git can corrupt the index.
pub fn delete_index_lock(lock: &IndexLock, even_if_in_use: bool) -> Result<bool> {
    let meta = match fs::symlink_metadata(&lock.path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    if identity(&meta) != lock.identity {
        return Err(invalid(
            "the lock is a new one, another git made it just now",
        ));
    }
    if !even_if_in_use {
        let git_dir = lock.path.parent().unwrap_or(&lock.path).to_owned();
        let users = processes_using(&lock.path, &[lock.work_tree.clone(), git_dir]);
        if let Some(user) = users.first() {
            return Err(invalid(format!(
                "git seems to be running here (process {}: git {})",
                user.pid, user.command
            )));
        }
    }
    fs::remove_file(&lock.path)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_from_the_first_bytes() {
        for (content, extension) in [
            (&br"{\rtf1"[..], "rtf"),
            (b"{\"a\":1}", "json"),
            (b"<!DOCTYPE HTML>", "html"),
            (b"<a/>", "xml"),
            (b"\x89PNG\r\n", "png"),
            (b"hello", "txt"),
            (b"", "txt"),
        ] {
            assert_eq!(guess_extension(content), extension);
        }
    }
}
