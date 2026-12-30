//! Refs: branches, remote branches, tags, stash, HEAD.
//!
//! Port of `Commands.GetRefs` (`for-each-ref`, `GitCommands/Git/Commands.Arguments.cs:358`) and
//! `GitModule.GetRefs`/`ParseRefs` (`GitModule.cs:3343-3425`), plus the `HEAD` handling of the
//! revision grid (`RevisionGridControl.PerformRefreshRevisionsCore`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::error::{GitError, Result};
use crate::object_id::ObjectId;
use crate::runner::GitRunner;

/// What kind of ref this is, derived from its full name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefKind {
    /// `refs/heads/*`
    LocalBranch,
    /// `refs/remotes/*`
    RemoteBranch,
    /// `refs/tags/*`
    Tag,
    /// `refs/stash`
    Stash,
    /// Anything else (`refs/notes/*`, `refs/pull/*`, `refs/bisect/*`, ...).
    Other,
}

/// One ref pointing at a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRef {
    /// Full name, e.g. `refs/heads/main`.
    pub full_name: String,
    /// What the ref points at. For an annotated tag this is the **peeled commit**, so it matches
    /// a revision id.
    pub target: ObjectId,
    /// For an annotated tag, the id of the tag object itself.
    pub tag_object: Option<ObjectId>,
    /// Classification by prefix.
    pub kind: RefKind,
    /// `true` for the local branch that HEAD points to.
    pub is_checked_out: bool,
    /// The short name is not enough to mean this ref, see [`git_name`](Self::git_name).
    pub qualified: bool,
}

impl GitRef {
    /// Name without the `refs/heads/`, `refs/remotes/` or `refs/tags/` prefix.
    pub fn short_name(&self) -> &str {
        let prefix = match self.kind {
            RefKind::LocalBranch => "refs/heads/",
            RefKind::RemoteBranch => "refs/remotes/",
            RefKind::Tag => "refs/tags/",
            _ => "refs/",
        };
        self.full_name
            .strip_prefix(prefix)
            .unwrap_or(&self.full_name)
    }

    /// The name to hand git where it takes a revision, and to show beside refs of other kinds:
    /// the [short one](Self::short_name), or `heads/x`, `tags/x`, `remotes/x` where that would
    /// mean another ref, see the function [`git_name`]. Commands that take the name of one kind
    /// of ref (`git branch -d`, `git checkout <branch>`, `git tag -d`, refspecs) want the short
    /// name, or the full one.
    pub fn git_name(&self) -> &str {
        if self.qualified {
            self.full_name
                .strip_prefix("refs/")
                .unwrap_or(&self.full_name)
        } else {
            self.short_name()
        }
    }

    /// The remote name of a remote branch (`origin` for `refs/remotes/origin/main`). Assumes the
    /// remote name has no `/`; the C# resolves remotes with slashes by looking at the configured
    /// remotes (`GitRefName.GetRemoteName(refName, remotes)`).
    pub fn remote(&self) -> Option<&str> {
        if self.kind != RefKind::RemoteBranch {
            return None;
        }
        self.short_name().split('/').next()
    }

    /// `true` for `refs/remotes/<remote>/HEAD` (`GitRefName.IsRemoteHead`).
    pub fn is_remote_head(&self) -> bool {
        self.kind == RefKind::RemoteBranch
            && {
                let mut parts = self.short_name().split('/');
                matches!((parts.next(), parts.next(), parts.next()), (Some(r), Some("HEAD"), None) if !r.is_empty())
            }
    }

    /// `true` for an annotated tag.
    pub fn is_annotated_tag(&self) -> bool {
        self.tag_object.is_some()
    }
}

/// The name to hand git for the ref `full`, where it takes a revision (`merge`, `rebase`, `log`,
/// `reset`), in a repository whose refs `exists` knows.
///
/// git reads a short name `x` as the first there is of `x`, `refs/x`, `refs/tags/x`,
/// `refs/heads/x` and `refs/remotes/x`. Where that is not `full`, this is `heads/x`, `tags/x` or
/// `remotes/x`, which git reads as `refs/<that>` before anything else and still names nicely in a
/// merge message. A local branch keeps its short name beside a remote branch of that name, which
/// it wins over; a tag beside a branch is told apart though it would win, so that a list with
/// both never reads the same twice.
pub fn git_name(full: &str, exists: impl Fn(&str) -> bool) -> &str {
    let kinds: [(&str, &[&str]); 3] = [
        ("refs/heads/", &["refs/tags/"]),
        ("refs/tags/", &["refs/heads/", "refs/remotes/"]),
        ("refs/remotes/", &["refs/tags/", "refs/heads/"]),
    ];
    let Some((short, others)) = kinds
        .iter()
        .find_map(|&(prefix, others)| Some((full.strip_prefix(prefix)?, others)))
    else {
        return full;
    };
    // `HEAD`, `ORIG_HEAD` and the like are files of the git directory, and a full object id is
    // read as that object: both come before any ref.
    let reserved = short.ends_with("HEAD")
        && short.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
        || ObjectId::from_hex(short.as_bytes()).is_some();
    let taken = reserved
        || (short.starts_with("refs/") && exists(short))
        || exists(&format!("refs/{short}"))
        || others
            .iter()
            .any(|prefix| exists(&format!("{prefix}{short}")));
    match full.strip_prefix("refs/") {
        Some(longer) if taken => longer,
        _ => short,
    }
}

/// The names of all refs of a repository, to tell what git reads a short name as.
#[derive(Debug, Clone, Default)]
pub struct RefNames(HashSet<String>);

impl RefNames {
    /// Blocks; run it off the UI thread.
    pub fn load(runner: &GitRunner) -> Result<Self> {
        let out = runner.run_ok(["for-each-ref", "--format=%(refname)"])?;
        Ok(Self(
            out.stdout_lossy().lines().map(str::to_owned).collect(),
        ))
    }

    /// [`git_name`] of the ref `full` among these.
    pub fn git_name<'a>(&self, full: &'a str) -> &'a str {
        git_name(full, |name| self.0.contains(name))
    }
}

/// The branch HEAD is on, without `refs/heads/`; `None` on a detached HEAD. Not
/// `symbolic-ref --short`, which says `heads/x` where a tag or remote branch is called `x` too,
/// and `heads/x` is no branch name to `checkout`, `rebase` or the configuration.
pub fn head_branch(runner: &GitRunner) -> Result<Option<String>> {
    let out = runner.run(["symbolic-ref", "--quiet", "HEAD"])?;
    Ok(out.success().then(|| {
        let text = out.stdout_lossy();
        let full = text.trim_end();
        full.strip_prefix("refs/heads/").unwrap_or(full).to_owned()
    }))
}

/// The state of `HEAD`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Head {
    /// The commit HEAD points to; `None` in a repository without commits.
    pub id: Option<ObjectId>,
    /// Full name of the checked-out branch (`refs/heads/main`); `None` if HEAD is detached.
    /// For an unborn branch (no commits yet) this is set while `id` is `None`.
    pub branch: Option<String>,
}

impl Head {
    /// `true` if HEAD points at a commit directly instead of a branch.
    pub fn is_detached(&self) -> bool {
        self.id.is_some() && self.branch.is_none()
    }

    /// Short name of the checked-out branch.
    pub fn branch_short_name(&self) -> Option<&str> {
        self.branch
            .as_deref()
            .map(|b| b.strip_prefix("refs/heads/").unwrap_or(b))
    }
}

/// Which refs to keep. The defaults match the C# defaults (`ShowStashes = true` is the one
/// difference: stashes are off here because the stash commits need the special handling of
/// `RevisionGridControl`, which is not ported yet).
#[derive(Debug, Clone)]
pub struct RefFilter {
    /// Keep `refs/stash` (and let `git log --all` walk it). Default `false`.
    pub include_stash: bool,
    /// Keep `refs/notes/*`. Default `false` (`AppSettings.ShowGitNotes`).
    pub include_notes: bool,
    /// Keep the "session refs" matched by [`session_ref_patterns`](Self::session_ref_patterns).
    /// Default `false` (`AppSettings.ShowSessionRefs`).
    pub include_session_refs: bool,
    /// Wildcard patterns (`*` and `**` match any characters, `/` included) of refs written by
    /// coding agents; default is `AppSettings.SessionRefsFilters`.
    pub session_ref_patterns: Vec<String>,
}

impl Default for RefFilter {
    fn default() -> Self {
        RefFilter {
            include_stash: false,
            include_notes: false,
            include_session_refs: false,
            session_ref_patterns: [
                "refs/agents/**",
                "refs/sessions/**",
                "refs/*/checkpoints/**",
                "refs/copilot/**",
                "refs/jj/keep/**",
            ]
            .map(String::from)
            .to_vec(),
        }
    }
}

impl RefFilter {
    /// `true` if `full_name` is to be hidden.
    pub fn excludes(&self, full_name: &str) -> bool {
        (!self.include_stash && full_name == "refs/stash")
            || (!self.include_notes && full_name.starts_with("refs/notes/"))
            || (!self.include_session_refs
                && self
                    .session_ref_patterns
                    .iter()
                    .any(|p| wildcard_match(p.as_bytes(), full_name.as_bytes())))
    }

    /// The `--exclude=` arguments for `git log --all`, equivalent to
    /// `Commands.AddOptionalRefsFilters`.
    pub(crate) fn log_excludes(&self) -> Vec<String> {
        let mut v = Vec::new();
        if !self.include_notes {
            v.push("--exclude=refs/notes/*".to_owned());
        }
        if !self.include_stash {
            v.push("--exclude=refs/stash".to_owned());
        }
        if !self.include_session_refs {
            v.extend(
                self.session_ref_patterns
                    .iter()
                    .map(|p| format!("--exclude={p}")),
            );
        }
        v
    }
}

/// `*` (and `**`) match any run of characters including `/`; everything else is literal.
fn wildcard_match(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while t < text.len() {
        if p < pattern.len() && pattern[p] == b'*' {
            star = Some(p);
            mark = t;
            p += 1;
        } else if p < pattern.len() && pattern[p] == text[t] {
            p += 1;
            t += 1;
        } else if let Some(s) = star {
            p = s + 1;
            mark += 1;
            t = mark;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&c| c == b'*')
}

/// All refs of a repository at one moment, indexed by the commit they point at.
#[derive(Debug, Clone, Default)]
pub struct RefsSnapshot {
    /// All refs in `for-each-ref` order (by full name).
    pub refs: Vec<Arc<GitRef>>,
    /// Where HEAD points.
    pub head: Head,
    by_commit: HashMap<ObjectId, Vec<Arc<GitRef>>>,
}

impl RefsSnapshot {
    /// Loads the refs with `git for-each-ref` and HEAD with `git rev-parse`.
    ///
    /// The `for-each-ref` format `%(objectname) %(*objectname) %(refname)` yields the tag object
    /// and, in the second column, the commit an annotated tag points to; this replaces the
    /// `%(if)%(authordate)...` trick of the C# (`Commands.cs GitRefsFormat`) with the same effect.
    /// Only one level of tag peeling is done (a tag of a tag, or a tag of a tree/blob, will not
    /// decorate any commit).
    pub fn load(runner: &GitRunner, filter: &RefFilter) -> Result<RefsSnapshot> {
        let out = runner.run_ok([
            "for-each-ref",
            "--format=%(objectname) %(*objectname) %(refname)",
        ])?;
        let head = load_head(runner)?;
        Self::parse(&out.stdout, head, filter)
    }

    /// Parses `for-each-ref` output (see [`load`](Self::load) for the format).
    pub fn parse(stdout: &[u8], head: Head, filter: &RefFilter) -> Result<RefsSnapshot> {
        let mut refs: Vec<GitRef> = Vec::new();
        for line in stdout.split(|&b| b == b'\n') {
            if line.is_empty() {
                continue;
            }
            let bad = || {
                GitError::Parse(format!(
                    "for-each-ref line: {}",
                    String::from_utf8_lossy(line)
                ))
            };
            // "<object> <peeled or nothing> <name>"; the ids are 40 or 64 digits long.
            let len = line.iter().position(|&b| b == b' ').ok_or_else(bad)?;
            let object = ObjectId::from_hex(&line[..len]).ok_or_else(bad)?;
            let rest = &line[len + 1..];
            let (peeled, name) = match rest.strip_prefix(b" ") {
                Some(name) => (None, name),
                None if rest.get(len) == Some(&b' ') => (
                    Some(ObjectId::from_hex(&rest[..len]).ok_or_else(bad)?),
                    &rest[len + 1..],
                ),
                None => return Err(bad()),
            };
            let full_name = String::from_utf8_lossy(name).into_owned();
            let kind = if full_name.starts_with("refs/heads/") {
                RefKind::LocalBranch
            } else if full_name.starts_with("refs/remotes/") {
                RefKind::RemoteBranch
            } else if full_name.starts_with("refs/tags/") {
                RefKind::Tag
            } else if full_name == "refs/stash" {
                RefKind::Stash
            } else {
                RefKind::Other
            };
            let is_checked_out =
                kind == RefKind::LocalBranch && head.branch.as_deref() == Some(full_name.as_str());
            refs.push(GitRef {
                full_name,
                target: peeled.unwrap_or(object),
                tag_object: peeled.map(|_| object),
                kind,
                is_checked_out,
                qualified: false,
            });
        }

        // The refs that are filtered out take names too (`refs/stash`).
        let names: HashSet<&str> = refs.iter().map(|r| r.full_name.as_str()).collect();
        let qualified: Vec<bool> = refs
            .iter()
            .map(|r| {
                git_name(&r.full_name, |name| names.contains(name)).len() > r.short_name().len()
            })
            .collect();
        for (r, qualified) in refs.iter_mut().zip(qualified) {
            r.qualified = qualified;
        }
        refs.retain(|r| !filter.excludes(&r.full_name));

        // `GitModule.ParseRefs`: hide `<remote>/HEAD` when the remote has another branch on the
        // same commit (a local branch has no remote, so it does not count).
        let hidden: Vec<bool> = refs
            .iter()
            .map(|r| {
                r.is_remote_head()
                    && refs.iter().any(|o| {
                        !o.is_remote_head()
                            && o.kind == RefKind::RemoteBranch
                            && o.remote() == r.remote()
                            && o.target == r.target
                    })
            })
            .collect();
        let refs: Vec<Arc<GitRef>> = refs
            .into_iter()
            .zip(hidden)
            .filter(|(_, h)| !h)
            .map(|(r, _)| Arc::new(r))
            .collect();

        let mut by_commit: HashMap<ObjectId, Vec<Arc<GitRef>>> = HashMap::new();
        for r in &refs {
            by_commit.entry(r.target).or_default().push(Arc::clone(r));
        }
        Ok(RefsSnapshot {
            refs,
            head,
            by_commit,
        })
    }

    /// The refs pointing at `commit` (annotated tags peeled), in ref-name order.
    pub fn refs_at(&self, commit: &ObjectId) -> &[Arc<GitRef>] {
        self.by_commit.get(commit).map_or(&[], Vec::as_slice)
    }

    /// Number of refs.
    pub fn len(&self) -> usize {
        self.refs.len()
    }

    /// `true` if there are no refs.
    pub fn is_empty(&self) -> bool {
        self.refs.is_empty()
    }
}

/// Reads HEAD: `git rev-parse HEAD --symbolic-full-name HEAD` prints the commit and the branch
/// ref (or the word `HEAD` when detached). In a repository without commits it fails, then
/// `git symbolic-ref -q HEAD` gives the unborn branch.
fn load_head(runner: &GitRunner) -> Result<Head> {
    let out = runner.run(["rev-parse", "HEAD", "--symbolic-full-name", "HEAD"])?;
    if out.success() {
        let text = out.stdout_lossy();
        let mut lines = text.lines();
        let id = lines.next().and_then(|l| l.parse::<ObjectId>().ok());
        let branch = lines
            .next()
            .filter(|b| b.starts_with("refs/"))
            .map(str::to_owned);
        return Ok(Head { id, branch });
    }
    let sym = runner.run(["symbolic-ref", "-q", "HEAD"])?;
    let branch = sym
        .success()
        .then(|| sym.stdout_lossy().trim().to_owned())
        .filter(|b| !b.is_empty());
    Ok(Head { id: None, branch })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard() {
        assert!(wildcard_match(b"refs/agents/**", b"refs/agents/x/y"));
        assert!(wildcard_match(
            b"refs/*/checkpoints/**",
            b"refs/foo/checkpoints/1"
        ));
        assert!(!wildcard_match(b"refs/agents/**", b"refs/heads/agents"));
        assert!(wildcard_match(b"refs/stash", b"refs/stash"));
        assert!(!wildcard_match(b"refs/stash", b"refs/stash2"));
    }

    #[test]
    fn parses_peeled_and_hides_redundant_remote_head() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let text = format!(
            "{a}  refs/heads/main\n{a}  refs/remotes/origin/HEAD\n{a}  refs/remotes/origin/main\n{b} {a} refs/tags/v1\n{a}  refs/remotes/up/HEAD\n{a}  refs/notes/commits\n"
        );
        let head = Head {
            id: Some(a.parse().unwrap()),
            branch: Some("refs/heads/main".into()),
        };
        let s = RefsSnapshot::parse(text.as_bytes(), head, &RefFilter::default()).unwrap();
        let names: Vec<_> = s.refs.iter().map(|r| r.full_name.as_str()).collect();
        // origin/HEAD hidden (origin/main on the same commit), up/HEAD kept (no sibling), notes dropped.
        assert_eq!(
            names,
            [
                "refs/heads/main",
                "refs/remotes/origin/main",
                "refs/tags/v1",
                "refs/remotes/up/HEAD"
            ]
        );
        let tag = &s.refs[2];
        assert!(tag.is_annotated_tag());
        assert_eq!(tag.target, a.parse().unwrap());
        assert_eq!(tag.tag_object, Some(b.parse().unwrap()));
        assert!(s.refs[0].is_checked_out);
        assert_eq!(s.refs_at(&a.parse().unwrap()).len(), 4);
    }

    #[test]
    fn sha256_lines() {
        let (a, b) = ("a".repeat(64), "b".repeat(64));
        let lines = format!("{a}  refs/heads/x\n{b} {a} refs/tags/v1\n");
        let s =
            RefsSnapshot::parse(lines.as_bytes(), Head::default(), &RefFilter::default()).unwrap();
        assert_eq!(s.refs[0].target, a.parse().unwrap());
        assert_eq!(s.refs[1].target, a.parse().unwrap());
        assert_eq!(s.refs[1].tag_object, Some(b.parse().unwrap()));
        let cut = format!("{a} {} refs/tags/v1\n", "b".repeat(40));
        assert!(
            RefsSnapshot::parse(cut.as_bytes(), Head::default(), &RefFilter::default()).is_err()
        );
    }
}
