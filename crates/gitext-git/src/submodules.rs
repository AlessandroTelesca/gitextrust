//! Submodules: the list and its state, the tree with its superproject, add, update,
//! synchronise, remove, and what changed in one.
//!
//! Port of `FormSubmodules`, `FormAddSubmodule`, `FormMergeSubmodule`,
//! `GitModule.GetSubmodulesInfo`, `SubmoduleStatusProvider`, `SubmoduleHelpers` and
//! `Commands.AddSubmodule/SubmoduleUpdate/SubmoduleSync`.
//!
//! All functions take a runner rooted at the work tree of the superproject. The functions that
//! run git for long ([`add_submodule`], [`update_submodules`], [`sync_submodules`]) work like
//! [`fetch`](fn@crate::fetch): [`ProgressEvent`]s on the calling thread, password questions and
//! cancelling through [`RemoteContext`], and a git that fails is not an `Err`.
//!
//! URLs are shown with their passwords replaced by `***`.
//!
//! git does not clone a submodule from a local path or `file://` URL unless the user allows it
//! (`protocol.file.allow`); this crate does not change that.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};

use crate::error::Result;
use crate::object_id::ObjectId;
use crate::path;
use crate::progress::ProgressEvent;
use crate::remote::{RemoteContext, RemoteResult, Secrets, redact_passwords, run};
use crate::runner::GitRunner;
use crate::sequencer::{invalid, rev_id};
use crate::status::parse_status;

/// Nesting deeper than this is not followed.
const MAX_DEPTH: usize = 32;

/// The state of a submodule, the most urgent first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmoduleStatus {
    /// The index has merge conflicts for it.
    Conflicted,
    /// Not initialised or not cloned: [`update_submodules`] does both.
    NotInitialised,
    /// Another commit is checked out than the index records.
    NewCommits,
    /// The recorded commit is checked out, with changed or untracked files.
    Modified,
    /// The recorded commit, nothing changed.
    UpToDate,
}

/// One submodule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submodule {
    /// Its name in `.gitmodules`.
    pub name: String,
    /// Relative to the work tree of the superproject.
    pub path: PathBuf,
    /// `url` of `.gitmodules`, passwords masked.
    pub url: Option<String>,
    /// `branch` of `.gitmodules`.
    pub branch: Option<String>,
    /// The commit the index records; `None` if it is conflicted.
    pub commit: Option<ObjectId>,
    /// The commit that is checked out; `None` if not initialised or conflicted.
    pub head: Option<ObjectId>,
    /// git's description of the checked out commit, `heads/main` (GE's "Branch" field).
    pub describe: Option<String>,
    /// The summary of the flags below.
    pub status: SubmoduleStatus,
    /// Another commit than recorded is checked out.
    pub new_commits: bool,
    /// Tracked files are changed in it.
    pub modified: bool,
    /// It has untracked files.
    pub untracked: bool,
}

/// One section of `.gitmodules`.
#[derive(Debug, Default)]
struct Mapping {
    name: String,
    path: PathBuf,
    url: Option<String>,
    branch: Option<String>,
}

/// The `.gitmodules` of the work tree at `dir`, sorted by path. Empty if there is none.
fn gitmodules(runner: &GitRunner, dir: &Path) -> Result<Vec<Mapping>> {
    let file = dir.join(".gitmodules");
    if !file.exists() {
        return Ok(Vec::new());
    }
    let args: [&OsStr; 5] = [
        "config".as_ref(),
        "--file".as_ref(),
        file.as_os_str(),
        "-z".as_ref(),
        "--list".as_ref(),
    ];
    let out = runner.run_ok(args)?;
    Ok(parse_gitmodules(&out.stdout))
}

fn parse_gitmodules(output: &[u8]) -> Vec<Mapping> {
    let mut sections: Vec<Mapping> = Vec::new();
    for record in output.split(|&b| b == 0) {
        let at = record.iter().position(|&b| b == b'\n');
        let (key, value) = match at {
            Some(at) => (&record[..at], &record[at + 1..]),
            None => (record, &b""[..]),
        };
        // `submodule.<name>.<variable>`; the name may have dots.
        let Some(rest) = key.strip_prefix(b"submodule.") else {
            continue;
        };
        let Some(dot) = rest.iter().rposition(|&b| b == b'.') else {
            continue;
        };
        let name = String::from_utf8_lossy(&rest[..dot]).into_owned();
        let index = match sections.iter().position(|s| s.name == name) {
            Some(index) => index,
            None => {
                sections.push(Mapping {
                    name,
                    ..Mapping::default()
                });
                sections.len() - 1
            }
        };
        let text = || String::from_utf8_lossy(value).into_owned();
        let section = &mut sections[index];
        match &rest[dot + 1..] {
            b"path" => section.path = path::from_bytes(value),
            b"url" => section.url = Some(text()),
            b"branch" => section.branch = Some(text()),
            _ => {}
        }
    }
    // The file is the repository's word: no path that leads elsewhere or reads as an option.
    sections.retain(|s| inside(&s.path));
    sections.sort_by(|a, b| a.path.cmp(&b.path));
    sections
}

/// `runner` for commands that are given paths, not patterns.
fn literal(runner: &GitRunner) -> GitRunner {
    runner.clone().with_env("GIT_LITERAL_PATHSPECS", "1")
}

fn with_paths<'a>(args: &[&str], paths: impl IntoIterator<Item = &'a Path>) -> Vec<OsString> {
    let mut all: Vec<OsString> = args.iter().map(OsString::from).collect();
    all.push("--".into());
    all.extend(paths.into_iter().map(|p| p.as_os_str().to_owned()));
    all
}

fn populated(dir: &Path) -> bool {
    dir.join(".git").symlink_metadata().is_ok()
}

/// The gitlinks of the index among `paths`: path, commit (`None` if conflicted).
fn gitlinks(runner: &GitRunner, paths: &[Mapping]) -> Result<HashMap<PathBuf, Option<ObjectId>>> {
    let args = with_paths(
        &["ls-files", "-z", "--stage"],
        paths.iter().map(|m| m.path.as_path()),
    );
    let out = literal(runner).run_ok(&args)?;
    let mut links = HashMap::new();
    for record in out.stdout.split(|&b| b == 0) {
        // `<mode> <id> <stage>\t<path>`
        let Some(tab) = record.iter().position(|&b| b == b'\t') else {
            continue;
        };
        let mut fields = record[..tab].split(|&b| b == b' ');
        let (mode, id, stage) = (fields.next(), fields.next(), fields.next());
        if mode != Some(b"160000") {
            continue;
        }
        let id = (stage == Some(b"0"))
            .then(|| id.and_then(ObjectId::from_hex))
            .flatten();
        links.insert(path::from_bytes(&record[tab + 1..]), id);
    }
    Ok(links)
}

/// A line of `git submodule status`: state, commit, path, ` (description)`.
fn status_line<'a>(output: &'a [u8], path: &Path) -> Option<(u8, &'a [u8], Option<String>)> {
    output.split(|&b| b == b'\n').find_map(|line| {
        let (&code, rest) = line.split_first()?;
        let space = rest.iter().position(|&b| b == b' ')?;
        let after = rest[space + 1..].strip_prefix(path.as_os_str().as_bytes())?;
        let describe = if after.is_empty() {
            None
        } else {
            let inner = after.strip_prefix(b" (")?.strip_suffix(b")")?;
            Some(String::from_utf8_lossy(inner).into_owned())
        };
        Some((code, &rest[..space], describe))
    })
}

/// The submodules of the index that `.gitmodules` maps, sorted by path (not those inside
/// them: run it again in their directory). Blocks for three git commands.
pub fn list_submodules(runner: &GitRunner) -> Result<Vec<Submodule>> {
    let mappings = gitmodules(runner, runner.cwd())?;
    if mappings.is_empty() {
        return Ok(Vec::new());
    }
    let links = gitlinks(runner, &mappings)?;
    let mappings: Vec<Mapping> = mappings
        .into_iter()
        .filter(|m| links.contains_key(&m.path))
        .collect();
    if mappings.is_empty() {
        return Ok(Vec::new());
    }
    let paths = || mappings.iter().map(|m| m.path.as_path());
    let args = with_paths(
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--ignore-submodules=none",
            "--untracked-files=normal",
            "--no-renames",
        ],
        paths(),
    );
    let changes = parse_status(&literal(runner).run_ok(&args)?.stdout);
    // It stops at a submodule it cannot handle; the others are still listed.
    let args = with_paths(&["submodule", "status"], paths());
    let lines = literal(runner).run(&args)?.stdout;

    Ok(mappings
        .into_iter()
        .map(|mapping| {
            let commit = links.get(&mapping.path).copied().flatten();
            let line = status_line(&lines, &mapping.path);
            let conflicted = commit.is_none();
            let code = line.as_ref().map(|l| l.0);
            let cloned = populated(&runner.cwd().join(&mapping.path));
            let initialised = cloned && code != Some(b'-');
            let head = if conflicted || !initialised {
                None
            } else {
                match &line {
                    Some((b' ' | b'+', id, _)) => ObjectId::from_hex(id),
                    _ => None,
                }
            };
            let state = changes.entry(&mapping.path).and_then(|e| e.submodule);
            let new_commits = !conflicted
                && initialised
                && (code == Some(b'+') || state.is_some_and(|s| s.commit_changed));
            let modified = state.is_some_and(|s| s.modified);
            let untracked = state.is_some_and(|s| s.untracked);
            let status = if conflicted {
                SubmoduleStatus::Conflicted
            } else if !initialised {
                SubmoduleStatus::NotInitialised
            } else if new_commits {
                SubmoduleStatus::NewCommits
            } else if modified || untracked {
                SubmoduleStatus::Modified
            } else {
                SubmoduleStatus::UpToDate
            };
            Submodule {
                url: mapping.url.map(|u| redact_passwords(&u).into_owned()),
                name: mapping.name,
                path: mapping.path,
                branch: mapping.branch,
                commit,
                head,
                describe: line.and_then(|l| l.2).filter(|_| initialised),
                status,
                new_commits,
                modified,
                untracked,
            }
        })
        .collect())
}

/// The commit checked out in the submodule at `path`, `None` if it is not cloned. For the
/// merge dialog of a conflicted submodule (`FormMergeSubmodule`), whose stages
/// [`list_conflicts`](crate::list_conflicts) gives; [`stage_paths`](crate::stage_paths) stages
/// the checked out one.
pub fn submodule_head(runner: &GitRunner, path: &Path) -> Result<Option<ObjectId>> {
    let dir = runner.cwd().join(path);
    if !populated(&dir) {
        return Ok(None);
    }
    rev_id(&runner.in_dir(dir), "HEAD")
}

/// The repository a repository is a submodule of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Superproject {
    /// Root of its work tree.
    pub work_tree: PathBuf,
    /// Where in it the submodule is.
    pub path: PathBuf,
}

/// The superproject of the repository at the runner's directory, `None` if it is not a
/// submodule: what GE's toolbar button "Go to superproject" opens.
pub fn superproject(runner: &GitRunner) -> Result<Option<Superproject>> {
    let out = runner.run(["rev-parse", "--show-superproject-working-tree"])?;
    let line = out.stdout.strip_suffix(b"\n").unwrap_or(&out.stdout);
    if !out.success() || line.is_empty() {
        return Ok(None);
    }
    let work_tree = PathBuf::from(OsString::from_vec(line.to_vec()));
    let own = runner.cwd().canonicalize()?;
    let real = work_tree.canonicalize()?;
    Ok(own.strip_prefix(&real).ok().map(|path| Superproject {
        path: path.to_owned(),
        work_tree,
    }))
}

/// A submodule in the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmoduleNode {
    /// Its name in the `.gitmodules` of its superproject.
    pub name: String,
    /// Relative to the work tree of the superproject it is directly in.
    pub path: PathBuf,
    /// Its work tree, to open it.
    pub work_tree: PathBuf,
    /// It is cloned (has a `.git`).
    pub initialised: bool,
    /// The branch checked out in it; `None` if detached or not cloned.
    pub branch: Option<String>,
    /// It is the repository the runner is in.
    pub current: bool,
    /// Its own submodules.
    pub children: Vec<SubmoduleNode>,
}

/// The whole tree of submodules the repository belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmoduleTree {
    /// Work tree of the top project, the repository itself if it is no submodule.
    pub top: PathBuf,
    /// The branch checked out there.
    pub top_branch: Option<String>,
    /// The repository is the top project.
    pub top_is_current: bool,
    /// The direct superproject of the repository.
    pub superproject: Option<Superproject>,
    /// The submodules of the top project.
    pub submodules: Vec<SubmoduleNode>,
}

fn branch_of(runner: &GitRunner) -> Result<Option<String>> {
    let out = runner.run(["symbolic-ref", "--quiet", "--short", "HEAD"])?;
    Ok(out
        .success()
        .then(|| out.stdout_lossy().trim_end().to_owned()))
}

fn nodes(
    runner: &GitRunner,
    dir: &Path,
    current: &Path,
    depth: usize,
) -> Result<Vec<SubmoduleNode>> {
    let mut list = Vec::new();
    if depth >= MAX_DEPTH {
        return Ok(list);
    }
    for mapping in gitmodules(runner, dir)? {
        let work_tree = dir.join(&mapping.path);
        let link = work_tree.is_symlink();
        let initialised = !link && populated(&work_tree);
        let (branch, children) = if initialised {
            let own = runner.in_dir(&work_tree);
            (
                branch_of(&own)?,
                nodes(runner, &work_tree, current, depth + 1)?,
            )
        } else {
            (None, Vec::new())
        };
        list.push(SubmoduleNode {
            current: work_tree.canonicalize().is_ok_and(|p| p == current),
            name: mapping.name,
            path: mapping.path,
            work_tree,
            initialised,
            branch,
            children,
        });
    }
    Ok(list)
}

/// The work trees of the cloned submodules of the repository, all levels.
pub(crate) fn populated_work_trees(runner: &GitRunner) -> Result<Vec<PathBuf>> {
    fn collect(nodes: Vec<SubmoduleNode>, into: &mut Vec<PathBuf>) {
        for node in nodes {
            if node.initialised {
                into.push(node.work_tree);
                collect(node.children, into);
            }
        }
    }
    let mut found = Vec::new();
    collect(nodes(runner, runner.cwd(), runner.cwd(), 0)?, &mut found);
    Ok(found)
}

/// The tree of submodules of the top project the repository is in (GE's submodule menu and
/// left panel). Runs a few git commands per submodule; for their state call
/// [`list_submodules`] in the superproject of interest.
pub fn submodule_tree(runner: &GitRunner) -> Result<SubmoduleTree> {
    let parent = superproject(runner)?;
    let current = runner.cwd().canonicalize()?;
    let mut top = runner.cwd().to_owned();
    let mut above = parent.clone();
    for _ in 0..MAX_DEPTH {
        let Some(found) = above else {
            break;
        };
        top = found.work_tree;
        above = superproject(&runner.in_dir(&top))?;
    }
    let own = runner.in_dir(&top);
    Ok(SubmoduleTree {
        top_branch: branch_of(&own)?,
        top_is_current: parent.is_none(),
        submodules: nodes(runner, &top, &current, 0)?,
        superproject: parent,
        top,
    })
}

/// A relative path that stays below where it starts and cannot be read as an option.
fn inside(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && !path.as_os_str().as_bytes().starts_with(b"-")
        && path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// What the output of a submodule command must not show: the URLs of the remotes and of the
/// submodules.
fn secrets(runner: &GitRunner, more: Option<&str>) -> Secrets {
    let mut urls: Vec<String> = more.map(str::to_owned).into_iter().collect();
    if let Ok(mappings) = gitmodules(runner, runner.cwd()) {
        urls.extend(mappings.into_iter().filter_map(|m| m.url));
    }
    let args = ["config", "-z", "--get-regexp", r"^submodule\..*\.url$"];
    if let Ok(out) = runner.run(args) {
        for record in out.stdout.split(|&b| b == 0) {
            let record = String::from_utf8_lossy(record);
            if let Some((_, url)) = record.split_once('\n') {
                urls.push(url.to_owned());
            }
        }
    }
    Secrets::of_repository(runner, None).with_urls(urls.iter().map(String::as_str))
}

/// Options of [`add_submodule`] (`FormAddSubmodule`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AddSubmodule {
    /// URL or path to clone. git takes a relative one (`../x`) as relative to the
    /// superproject's remote.
    pub url: OsString,
    /// Where in the work tree, relative to its root.
    pub path: PathBuf,
    /// `-b`: the branch to check out and to record.
    pub branch: Option<String>,
    /// `-f`: add it although the path is ignored, or reuse the repository a removed submodule
    /// of that name left in the git directory.
    pub force: bool,
}

/// Clones a repository into the work tree and records it as a submodule; both are staged.
///
/// A password in the URL is stored by git in `.gitmodules`, **which gets committed**: warn
/// before. A cancelled or failed add may leave the directory or the repository in the git
/// directory behind.
pub fn add_submodule(
    runner: &GitRunner,
    options: &AddSubmodule,
    context: &RemoteContext,
    on_event: impl FnMut(ProgressEvent),
) -> Result<RemoteResult> {
    let url = options.url.as_bytes();
    if url.is_empty() || url.starts_with(b"-") || url.contains(&0) {
        return Err(invalid("a URL or path to clone is needed"));
    }
    if !inside(&options.path) {
        return Err(invalid(
            "the local path must be relative and inside the work tree",
        ));
    }
    let mut args: Vec<OsString> = vec!["submodule".into(), "add".into(), "--progress".into()];
    if options.force {
        args.push("-f".into());
    }
    if let Some(branch) = options.branch.as_deref().map(str::trim)
        && !branch.is_empty()
    {
        if branch.starts_with('-') {
            return Err(invalid(format!("'{branch}' is not a valid branch name")));
        }
        args.push("-b".into());
        args.push(branch.into());
    }
    args.push("--".into());
    args.push(options.url.clone());
    args.push(options.path.clone().into_os_string());
    let secrets = secrets(runner, Some(&options.url.to_string_lossy()));
    Ok(run(runner, &args, context, &secrets, on_event)?.0)
}

/// Options of [`update_submodules`]. The default is what GE runs: `--init --recursive` for all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmoduleUpdate {
    /// Which ones; all if empty.
    pub paths: Vec<PathBuf>,
    /// `--init`.
    pub init: bool,
    /// `--recursive`.
    pub recursive: bool,
}

impl Default for SubmoduleUpdate {
    fn default() -> Self {
        SubmoduleUpdate {
            paths: Vec::new(),
            init: true,
            recursive: true,
        }
    }
}

/// Checks out the recorded commits (`git submodule update`), cloning what is missing.
///
/// It leaves a submodule detached at the recorded commit. git refuses where local changes would
/// be overwritten.
pub fn update_submodules(
    runner: &GitRunner,
    options: &SubmoduleUpdate,
    context: &RemoteContext,
    on_event: impl FnMut(ProgressEvent),
) -> Result<RemoteResult> {
    let mut args = vec!["submodule", "update", "--progress"];
    if options.init {
        args.push("--init");
    }
    if options.recursive {
        args.push("--recursive");
    }
    let args = with_paths(&args, options.paths.iter().map(PathBuf::as_path));
    let secrets = secrets(runner, None);
    Ok(run(&literal(runner), &args, context, &secrets, on_event)?.0)
}

/// Copies the URLs of `.gitmodules` into the configuration (`git submodule sync`); all
/// submodules if `paths` is empty. GE does not pass `recursive`.
pub fn sync_submodules(
    runner: &GitRunner,
    paths: &[PathBuf],
    recursive: bool,
    context: &RemoteContext,
    on_event: impl FnMut(ProgressEvent),
) -> Result<RemoteResult> {
    let mut args = vec!["submodule", "sync"];
    if recursive {
        args.push("--recursive");
    }
    let args = with_paths(&args, paths.iter().map(PathBuf::as_path));
    let secrets = secrets(runner, None);
    Ok(run(&literal(runner), &args, context, &secrets, on_event)?.0)
}

/// Removes the submodule at `path` from the superproject as `FormSubmodules` does: it leaves
/// the index, its section leaves `.gitmodules` (which is staged) and the configuration.
/// **Ask before.** The result is to be committed.
///
/// Nothing of the submodule itself is deleted: its directory stays as an untracked one, its
/// repository stays in the git directory. git refuses, and nothing is changed, if `.gitmodules`
/// has unstaged changes or the recorded commit has a staged change that would be lost.
pub fn remove_submodule(runner: &GitRunner, path: &Path) -> Result<()> {
    // Fails for a file git cannot parse, before anything is changed.
    let mappings = gitmodules(runner, runner.cwd())?;
    let Some(mapping) = mappings.iter().find(|m| m.path == path) else {
        return Err(invalid(format!(
            "no submodule at {} in .gitmodules",
            path.display()
        )));
    };
    let writer = literal(runner).with_read_only(false);
    writer.run_ok(with_paths(&["rm", "--cached", "-q"], [path]))?;
    let section = format!("submodule.{}", mapping.name);
    writer.run_ok([
        "config",
        "--file",
        ".gitmodules",
        "--remove-section",
        &section,
    ])?;
    let file = runner.cwd().join(".gitmodules");
    if mappings.len() > 1 {
        writer.run_ok(["update-index", "--add", "--", ".gitmodules"])?;
    } else {
        writer.run_ok([
            "rm",
            "--cached",
            "-q",
            "-f",
            "--ignore-unmatch",
            "--",
            ".gitmodules",
        ])?;
        if std::fs::read(&file).is_ok_and(|text| text.trim_ascii().is_empty()) {
            std::fs::remove_file(&file)?;
        }
    }
    // Not there for a submodule that was never initialised.
    writer.run(["config", "--local", "--remove-section", &section])?;
    Ok(())
}

/// How the new commit of a submodule relates to the old one (`SubmoduleStatus` of GE).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmoduleRelation {
    /// There was none before.
    NewSubmodule,
    /// There is none any more.
    Removed,
    /// Only the work tree of the submodule is changed.
    SameCommit,
    /// Only commits were added.
    FastForward,
    /// Only commits were taken away.
    Rewind,
    /// Commits both ways, the new one is younger.
    NewerTime,
    /// Commits both ways, the new one is older.
    OlderTime,
    /// Anything else, also when the commits are not there to tell.
    Modified,
}

/// A commit of a submodule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmoduleCommit {
    /// Its id.
    pub id: ObjectId,
    /// Subject.
    pub subject: String,
    /// Author's name.
    pub author: String,
    /// Committer date, seconds since 1970.
    pub time: i64,
}

/// What changed in a submodule, as GE's diff view sums it up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmoduleChange {
    /// The submodule.
    pub path: PathBuf,
    /// The commit before.
    pub old: Option<ObjectId>,
    /// The commit after.
    pub new: Option<ObjectId>,
    /// Its work tree has changes (unstaged side only).
    pub dirty: bool,
    /// Commits in `new` and not in `old`; `None` if the submodule cannot tell.
    pub added: Option<u32>,
    /// Commits in `old` and not in `new`.
    pub removed: Option<u32>,
    /// What that amounts to.
    pub relation: SubmoduleRelation,
    /// `old`, where the submodule has it.
    pub old_commit: Option<SubmoduleCommit>,
    /// `new`, where the submodule has it.
    pub new_commit: Option<SubmoduleCommit>,
}

fn commit_of(runner: &GitRunner, id: ObjectId) -> Result<Option<SubmoduleCommit>> {
    let out = runner.run([
        "log",
        "-1",
        "--no-show-signature",
        "--encoding=UTF-8",
        "--format=%ct%x00%an%x00%s",
        &id.to_hex(),
        "--",
    ])?;
    let text = out.stdout_lossy();
    let mut fields = text.trim_end_matches('\n').splitn(3, '\0');
    let time = fields.next().and_then(|t| t.parse().ok());
    Ok(match (out.success(), time, fields.next(), fields.next()) {
        (true, Some(time), Some(author), Some(subject)) => Some(SubmoduleCommit {
            id,
            time,
            author: author.to_owned(),
            subject: subject.to_owned(),
        }),
        _ => None,
    })
}

fn left_right(runner: &GitRunner, left: ObjectId, right: ObjectId) -> Result<Option<(u32, u32)>> {
    let range = format!("{left}...{right}");
    let out = runner.run(["rev-list", "--count", "--left-right", &range, "--"])?;
    let text = out.stdout_lossy();
    let mut counts = text.split_whitespace().map(|n| n.parse().ok());
    Ok(match (out.success(), counts.next(), counts.next()) {
        (true, Some(Some(left)), Some(Some(right))) => Some((left, right)),
        _ => None,
    })
}

/// The change of the submodule at `path`: of the index against HEAD if `staged`, else of its
/// checkout against the index. `None` if there is none (or it is conflicted).
pub fn submodule_change(
    runner: &GitRunner,
    path: &Path,
    staged: bool,
) -> Result<Option<SubmoduleChange>> {
    let mapping = [Mapping {
        path: path.to_owned(),
        ..Mapping::default()
    }];
    let index = gitlinks(runner, &mapping)?.get(path).copied();
    if index == Some(None) {
        return Ok(None);
    }
    let index = index.flatten();
    let dir = runner.cwd().join(path);
    let own = populated(&dir).then(|| runner.in_dir(&dir));
    let (old, new, dirty) = if staged {
        let args = with_paths(&["ls-tree", "-z", "HEAD"], [path]);
        let out = literal(runner).run(&args)?;
        let head = crate::tree::parse_tree(&out.stdout)
            .first()
            .filter(|e| e.kind == crate::tree::EntryKind::Commit)
            .map(|e| e.id);
        (head, index, false)
    } else {
        match &own {
            Some(own) => {
                let head = rev_id(own, "HEAD")?;
                let status = own.run_ok(["status", "--porcelain", "-z"])?;
                (index, head, !status.stdout.is_empty())
            }
            // Not cloned: nothing to compare with.
            None => return Ok(None),
        }
    };
    if old == new && !dirty {
        return Ok(None);
    }
    Ok(Some(describe(own.as_ref(), path, old, new, dirty)?))
}

/// What a step from `old` to `new` amounts to; `own` is a runner in the submodule, if it is
/// cloned.
fn describe(
    own: Option<&GitRunner>,
    path: &Path,
    old: Option<ObjectId>,
    new: Option<ObjectId>,
    dirty: bool,
) -> Result<SubmoduleChange> {
    let mut change = SubmoduleChange {
        path: path.to_owned(),
        old,
        new,
        dirty,
        added: None,
        removed: None,
        relation: SubmoduleRelation::Modified,
        old_commit: None,
        new_commit: None,
    };
    if let Some(own) = own {
        if let Some(old) = old {
            change.old_commit = commit_of(own, old)?;
        }
        if let Some(new) = new {
            change.new_commit = commit_of(own, new)?;
        }
    }
    change.relation = match (old, new) {
        (None, _) => SubmoduleRelation::NewSubmodule,
        (_, None) => SubmoduleRelation::Removed,
        (Some(old), Some(new)) if old == new => {
            (change.added, change.removed) = (Some(0), Some(0));
            SubmoduleRelation::SameCommit
        }
        (Some(old), Some(new)) => {
            if let Some(own) = own
                && let Some((added, removed)) = left_right(own, new, old)?
            {
                (change.added, change.removed) = (Some(added), Some(removed));
            }
            let times = match (&change.old_commit, &change.new_commit) {
                (Some(old), Some(new)) => Some(new.time.cmp(&old.time)),
                _ => None,
            };
            match (change.added, change.removed, times) {
                (Some(added), Some(0), _) if added > 0 => SubmoduleRelation::FastForward,
                (Some(0), Some(removed), _) if removed > 0 => SubmoduleRelation::Rewind,
                (Some(_), Some(_), Some(std::cmp::Ordering::Greater)) => {
                    SubmoduleRelation::NewerTime
                }
                (Some(_), Some(_), Some(std::cmp::Ordering::Less)) => SubmoduleRelation::OlderTime,
                _ => SubmoduleRelation::Modified,
            }
        }
    };
    Ok(change)
}

/// Most commits [`submodule_details`] lists.
const LISTED_COMMITS: usize = 100;

/// A [`SubmoduleChange`] with what GE's diff view shows besides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmoduleDetails {
    /// The two ends and their relation.
    pub change: SubmoduleChange,
    /// The commits between them, newest first: `true` for one that only `new` has. At most a
    /// hundred.
    pub commits: Vec<(bool, SubmoduleCommit)>,
    /// There are more than listed.
    pub more: bool,
    /// `git status --short` of the submodule, if it is `dirty`.
    pub status: Option<String>,
}

/// Describe the step from `old` to `new` of the submodule at `path`, as the lines of a patch
/// give them (`Subproject commit <id>`): of a commit, the index or the work tree. A submodule
/// that is not cloned leaves the commits unknown.
pub fn submodule_details(
    runner: &GitRunner,
    path: &Path,
    old: Option<ObjectId>,
    new: Option<ObjectId>,
    dirty: bool,
) -> Result<SubmoduleDetails> {
    let dir = runner.cwd().join(path);
    let own = (inside(path) && populated(&dir)).then(|| runner.in_dir(&dir));
    let change = describe(own.as_ref(), path, old, new, dirty)?;
    let mut details = SubmoduleDetails {
        change,
        commits: Vec::new(),
        more: false,
        status: None,
    };
    let Some(own) = own else {
        return Ok(details);
    };
    if let (Some(old), Some(new)) = (old, new)
        && old != new
    {
        let range = format!("{old}...{new}");
        let limit = format!("-{}", LISTED_COMMITS + 1);
        // Fails where one of the commits is not there: then there is nothing to list.
        let out = own.run([
            "log",
            "--left-right",
            "--no-show-signature",
            "--encoding=UTF-8",
            "--format=%m%x00%H%x00%ct%x00%an%x00%s",
            &limit,
            &range,
            "--",
        ])?;
        if out.success() {
            details.commits = listed_commits(&out.stdout_lossy());
            details.more = details.commits.len() > LISTED_COMMITS;
            details.commits.truncate(LISTED_COMMITS);
        }
    }
    if dirty {
        details.status = Some(own.run_ok(["status", "--short"])?.stdout_lossy());
    }
    Ok(details)
}

fn listed_commits(log: &str) -> Vec<(bool, SubmoduleCommit)> {
    log.lines()
        .filter_map(|line| {
            let mut fields = line.splitn(5, '\0');
            let added = fields.next()? == ">";
            let id = ObjectId::from_hex(fields.next()?.as_bytes())?;
            let time = fields.next()?.parse().ok()?;
            let author = fields.next()?.to_owned();
            let subject = fields.next()?.to_owned();
            let commit = SubmoduleCommit {
                id,
                subject,
                author,
                time,
            };
            Some((added, commit))
        })
        .collect()
}

/// The branches (local and remote-tracking) of the submodule at `path` that contain all of
/// `commits`: where a conflict of the two can be solved (GE's checkout dialog of
/// `FormMergeSubmodule`). Empty if it is not cloned or has none of them.
pub fn submodule_branches_containing(
    runner: &GitRunner,
    path: &Path,
    commits: &[ObjectId],
) -> Result<Vec<String>> {
    let dir = runner.cwd().join(path);
    if !inside(path) || !populated(&dir) || commits.is_empty() {
        return Ok(Vec::new());
    }
    let own = runner.in_dir(dir);
    let mut branches: Option<Vec<String>> = None;
    for commit in commits {
        let commit = commit.to_hex();
        let out = own.run([
            "for-each-ref",
            "--format=%(refname:short)",
            "--contains",
            &commit,
            "refs/heads",
            "refs/remotes",
        ])?;
        if !out.success() {
            return Ok(Vec::new());
        }
        let found: Vec<String> = out
            .stdout_lossy()
            .lines()
            .filter(|name| !name.ends_with("/HEAD"))
            .map(str::to_owned)
            .collect();
        branches = Some(match branches {
            None => found,
            Some(all) => all.into_iter().filter(|b| found.contains(b)).collect(),
        });
    }
    Ok(branches.unwrap_or_default())
}

/// The text of `git submodule summary` for the submodule at `path`: the commits between the one
/// HEAD records and the one checked out.
pub fn submodule_summary(runner: &GitRunner, path: &Path) -> Result<String> {
    let args = with_paths(&["submodule", "summary"], [path]);
    Ok(literal(runner).run_ok(&args)?.stdout_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gitmodules_names_may_have_dots_and_blanks() {
        let out = b"submodule.a.b c.path\nsub dir\0submodule.a.b c.url\n../x\0\
                    submodule.a.b c.branch\nmain\0core.x\ny\0submodule.nopath.url\nu\0";
        let parsed = parse_gitmodules(out);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, "a.b c");
        assert_eq!(parsed[0].path, Path::new("sub dir"));
        assert_eq!(parsed[0].url.as_deref(), Some("../x"));
        assert_eq!(parsed[0].branch.as_deref(), Some("main"));
    }

    #[test]
    fn status_lines_of_paths_that_begin_alike() {
        let out = b" 1111 lib x (heads/main)\n-2222 lib\n+3333 lib2 (v1)\n";
        let code = |p: &str| status_line(out, Path::new(p));
        assert_eq!(code("lib").map(|l| (l.0, l.2)), Some((b'-', None)));
        assert_eq!(
            code("lib x").and_then(|l| l.2).as_deref(),
            Some("heads/main")
        );
        assert_eq!(code("lib2").map(|l| l.0), Some(b'+'));
        assert!(code("li").is_none());
    }

    #[test]
    fn paths_stay_inside_the_work_tree() {
        for good in ["a", "a/b", "./a"] {
            assert!(inside(Path::new(good)), "{good}");
        }
        for bad in ["", "/a", "../a", "a/../../b", "-f"] {
            assert!(!inside(Path::new(bad)), "{bad}");
        }
    }
}
