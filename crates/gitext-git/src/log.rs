//! Streaming `git log` reader.
//!
//! Port of `GitCommands/RevisionReader.cs`: the log format (`_fullFormat`, line 15), the NUL
//! record splitting (`StreamExtensions.SplitLogOutput`), `TryParseRevision` (line ~350), the
//! `GetLog` batching (line ~255) and `GetRevisionAsync` with the command cache (line ~140).
//!
//! # Command
//!
//! ```text
//! git log -z --pretty=format:%H %T %P%n%at%n%ct%n%aN%n%aE%n%cN%n%cE%n%B
//!         [--author-date-order | --topo-order]
//!         --exclude=refs/notes/* --exclude=refs/stash <session-ref excludes> --all --
//! ```
//!
//! What [`LogOptions::filter`] adds is in the `log_filter` module; a filtered log also gets its
//! graph parents from [`Revision::graph_parents`].
//!
//! `-z` makes git separate the records with NUL instead of newline (messages contain newlines).
//! `%aN`/`%aE`/`%cN`/`%cE` honour `.mailmap`, as in the C#. The default order is git's own
//! (reverse chronological), the C# default `RevisionSortOrder.GitDefault`; the revision graph
//! expects exactly the order the C# reader produces, which is the order of this output.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::Read;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::cache::CommandCache;
use crate::error::{GitError, Result};
use crate::log_filter::{Branches, LogFilter, is_wildcard};
use crate::log_rewrite::Rewrite;
use crate::object_id::ObjectId;
use crate::refs::{GitRef, RefFilter, RefKind, RefsSnapshot};
use crate::runner::{CancelToken, GitRunner, GitStream};

/// The `--pretty=format:` string; field order is what [`Parser::parse`] expects.
pub const LOG_FORMAT: &str = "%H %T %P%n%at%n%ct%n%aN%n%aE%n%cN%n%cE%n%B";

/// Commit bodies are kept for commits younger than this unless `all_bodies` is set
/// (`_offsetDaysForOldestBody = 6 * 30`).
const OLDEST_BODY_DAYS: u64 = 6 * 30;

/// `git log` ordering (`AppSettings.RevisionSortOrder`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortOrder {
    /// No ordering option: git's default, reverse chronological by commit date. This is the C#
    /// default (`RevisionSortOrder.GitDefault`).
    #[default]
    GitDefault,
    /// `--author-date-order`.
    AuthorDate,
    /// `--topo-order`: no parent is shown before all its children.
    Topology,
}

/// What to read. `LogOptions::default()` is the C# default: all refs, git's default order.
#[derive(Debug, Clone, Default)]
pub struct LogOptions {
    /// Ordering of the commits.
    pub sort: SortOrder,
    /// Keep the full message of every commit instead of only for the last six months
    /// (`RevisionReader(module, allBodies)`).
    pub all_bodies: bool,
    /// Which refs are walked (`--all` minus the excluded ones) and shown as decorations.
    pub refs: RefFilter,
    /// Revisions to walk instead of `--all`, e.g. `["HEAD"]` for the current branch only.
    pub revisions: Vec<String>,
    /// Stop after this many commits (`--max-count`), GE's "commit limit".
    pub max_count: Option<usize>,
    /// The revision, path and branch filters. The default filters nothing.
    pub filter: LogFilter,
    /// List every stash entry as a commit of its own with one parent, the commit it was made on
    /// (GE's `ShowStashes`), labelled `stash@{n}`. Only in a log that is not filtered.
    pub stashes: bool,
}

impl LogOptions {
    /// The arguments for `git log`, in order. [`LogReader`] first adjusts the filter (see
    /// [`LogFilter`]).
    pub fn git_args(&self) -> Vec<OsString> {
        let filter = &self.filter;
        let mut a = self.global_args(true);
        a.extend(["log", "-z"].map(OsString::from));
        a.push(format!("--pretty=format:{LOG_FORMAT}").into());
        a.extend(self.sort_arg());
        if let Some(n) = self.max_count {
            a.push(format!("--max-count={n}").into());
        }
        filter.push_since(&mut a);
        filter.push_commit_filters(&mut a);
        filter.push_simplification(&mut a);
        self.push_walk(&mut a);
        a.extend(filter.paths.iter().map(OsString::from));
        a
    }

    /// What goes before `log`.
    pub(crate) fn global_args(&self, with_paths: bool) -> Vec<OsString> {
        let mut a: Vec<OsString> = Vec::new();
        if with_paths && self.filter.literal_paths && !self.filter.paths.is_empty() {
            a.push("--literal-pathspecs".into());
        }
        if self.filter.is_active() {
            a.extend(["-c", "log.showSignature=false"].map(OsString::from));
        }
        a
    }

    pub(crate) fn sort_arg(&self) -> Option<OsString> {
        match self.sort {
            SortOrder::GitDefault => None,
            SortOrder::AuthorDate => Some("--author-date-order".into()),
            SortOrder::Topology => Some("--topo-order".into()),
        }
    }

    /// Which commits are walked, up to and including `--`.
    pub(crate) fn push_walk(&self, a: &mut Vec<OsString>) {
        let filter = &self.filter;
        if filter.first_parent {
            a.push("--first-parent".into());
        }
        if filter.reflog {
            a.push("--reflog".into());
        }
        // The newest stash, which the current branch or a branch filter would leave out.
        // `refs/stash` alone would mean `refs/stash/*` to --glob.
        let stash = self
            .refs
            .include_stash
            .then(|| "--glob=refs/stas[h]".into());
        let words: Vec<&String> = match &filter.branches {
            // Never an option, whatever was typed.
            Branches::Matching(words) => words.iter().filter(|w| !w.starts_with('-')).collect(),
            _ => Vec::new(),
        };
        if !self.revisions.is_empty() {
            // A branch may be called `--output=<file>`.
            a.push("--end-of-options".into());
            a.extend(self.revisions.iter().map(OsString::from));
        } else if filter.branches == Branches::Current {
            a.extend(stash);
            a.extend(["--end-of-options", "HEAD"].map(OsString::from));
        } else if !words.is_empty() {
            a.extend(stash);
            let (patterns, revisions): (Vec<&String>, Vec<&String>) =
                words.into_iter().partition(|w| is_wildcard(w));
            a.extend(patterns.iter().map(|p| format!("--branches={p}").into()));
            a.push("--end-of-options".into());
            a.extend(revisions.into_iter().map(OsString::from));
        } else {
            a.extend(self.refs.log_excludes().into_iter().map(OsString::from));
            a.extend(
                filter
                    .exclude_refs
                    .iter()
                    .map(|p| format!("--exclude={p}").into()),
            );
            a.push("--all".into());
        }
        a.push("--".into());
    }
}

/// One commit with its decorations. Port of `GitRevision` (the fields the browse window needs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    /// Commit id (`%H`).
    pub id: ObjectId,
    /// Tree id (`%T`).
    pub tree: ObjectId,
    /// Parents in order (`%P`); first parent first. Always the real ones, also in a filtered
    /// log: to act on the commit.
    pub parents: Vec<ObjectId>,
    /// Set in a filtered log where the graph has to join this commit to others than
    /// [`parents`](Self::parents): read it through [`graph_parents`](Self::graph_parents).
    pub rewritten_parents: Option<Box<[ObjectId]>>,
    /// Author date, seconds since the Unix epoch (`%at`).
    pub author_time: i64,
    /// Commit date, seconds since the Unix epoch (`%ct`).
    pub commit_time: i64,
    /// Author name (`%aN`, mailmap applied). Shared between commits of the same author.
    pub author: Arc<str>,
    /// Author email (`%aE`).
    pub author_email: Arc<str>,
    /// Committer name (`%cN`).
    pub committer: Arc<str>,
    /// Committer email (`%cE`).
    pub committer_email: Arc<str>,
    /// First line of the message (up to the first `\n` or `\v`), trailing whitespace removed.
    pub subject: String,
    /// The **whole** message (subject included, `\v` turned into `\n`, trailing whitespace
    /// removed), only if it has more than the subject and the commit is recent (or
    /// `all_bodies`). Same as `GitRevision.Body`.
    pub body: Option<String>,
    /// `true` if the message has more than the subject, even when `body` was not kept.
    pub has_multiline_message: bool,
    /// Refs pointing at this commit (annotated tags peeled), in ref-name order. Empty for
    /// undecorated commits (no allocation).
    pub refs: Vec<Arc<GitRef>>,
    /// `true` if HEAD points at this commit.
    pub is_head: bool,
}

impl Revision {
    /// The parents to draw the graph with: in a filtered log the nearest listed ancestors
    /// (GE's and git's `--parents`), otherwise [`parents`](Self::parents).
    pub fn graph_parents(&self) -> &[ObjectId] {
        self.rewritten_parents.as_deref().unwrap_or(&self.parents)
    }

    /// The first parent, if any.
    pub fn first_parent(&self) -> Option<ObjectId> {
        self.parents.first().copied()
    }
}

/// Parses one NUL-delimited log record. Holds the string pool that de-duplicates author and
/// committer names and emails (`_stringPool` in the C#).
pub struct Parser {
    pool: HashSet<Arc<str>>,
    oldest_body: i64,
    parse_errors: usize,
}

impl Parser {
    /// A parser keeping bodies of commits newer than six months, or of all commits.
    pub fn new(all_bodies: bool) -> Self {
        let oldest_body = if all_bodies {
            0
        } else {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            now.saturating_sub(OLDEST_BODY_DAYS * 86_400) as i64
        };
        Parser {
            pool: HashSet::new(),
            oldest_body,
            parse_errors: 0,
        }
    }

    /// Number of records that could not be parsed so far (`_noOfParseError`).
    pub fn parse_errors(&self) -> usize {
        self.parse_errors
    }

    fn pooled(&mut self, bytes: &[u8]) -> Arc<str> {
        let s = String::from_utf8_lossy(bytes);
        if let Some(existing) = self.pool.get(&*s) {
            return Arc::clone(existing);
        }
        let new: Arc<str> = Arc::from(&*s);
        self.pool.insert(Arc::clone(&new));
        new
    }

    /// Parses one record (without the trailing NUL). Returns `None` and counts a parse error if
    /// it is malformed, like `TryParseRevision` returning `false`. `refs` and `is_head` are not
    /// set here.
    pub fn parse(&mut self, rec: &[u8]) -> Option<Revision> {
        let r = self.parse_inner(rec);
        if r.is_none() {
            self.parse_errors += 1;
        }
        r
    }

    fn parse_inner(&mut self, rec: &[u8]) -> Option<Revision> {
        // "%H %T %P\n". Where the first id ends says which hash the repository uses.
        let len = if rec.get(40) == Some(&b' ') { 40 } else { 64 };
        let id = ObjectId::from_hex(rec.get(..len)?)?;
        let tree = ObjectId::from_hex(rec.get(len + 1..2 * len + 1)?)?;
        if rec.get(len) != Some(&b' ') || rec.get(2 * len + 1) != Some(&b' ') {
            return None;
        }
        let mut off = 2 * len + 2;
        let mut parents = Vec::new();
        loop {
            match *rec.get(off)? {
                b'\n' => {
                    off += 1;
                    break;
                }
                _ => {
                    if !parents.is_empty() {
                        if rec[off] != b' ' {
                            return None;
                        }
                        off += 1;
                    }
                    parents.push(ObjectId::from_hex(rec.get(off..off + len)?)?);
                    off += len;
                }
            }
        }

        let author_time = parse_i64(take_line(rec, &mut off)?)?;
        let commit_time = parse_i64(take_line(rec, &mut off)?)?;
        let author = self.pooled(take_line(rec, &mut off)?);
        let author_email = self.pooled(take_line(rec, &mut off)?);
        let committer = self.pooled(take_line(rec, &mut off)?);
        let committer_email = self.pooled(take_line(rec, &mut off)?);

        // %B: the raw message, subject included.
        let message = String::from_utf8_lossy(&rec[off..]);
        let message = message.trim_end();
        let (subject, has_multiline_message, body) = match message.find(['\n', '\x0b']) {
            None => (message.to_owned(), false, None),
            Some(end) => {
                let subject = message[..end].trim_end().to_owned();
                let multi = subject.len() < message.len();
                let body = (multi && commit_time >= self.oldest_body)
                    .then(|| message.replace('\x0b', "\n"));
                (subject, multi, body)
            }
        };

        Some(Revision {
            id,
            tree,
            parents,
            rewritten_parents: None,
            author_time,
            commit_time,
            author,
            author_email,
            committer,
            committer_email,
            subject,
            body,
            has_multiline_message,
            refs: Vec::new(),
            is_head: false,
        })
    }
}

fn take_line<'a>(rec: &'a [u8], off: &mut usize) -> Option<&'a [u8]> {
    let rest = rec.get(*off..)?;
    let end = rest.iter().position(|&b| b == b'\n')?;
    *off += end + 1;
    Some(&rest[..end])
}

fn parse_i64(s: &[u8]) -> Option<i64> {
    let (neg, digits) = match s.split_first()? {
        (b'-', rest) => (true, rest),
        _ => (false, s),
    };
    if digits.is_empty() {
        return None;
    }
    let mut v: i64 = 0;
    for &d in digits {
        if !d.is_ascii_digit() {
            return None;
        }
        v = v.checked_mul(10)?.checked_add(i64::from(d - b'0'))?;
    }
    Some(if neg { -v } else { v })
}

/// Splits a byte stream at NUL bytes without copying records
/// (`StreamExtensions.SplitLogOutput`). The buffer grows for huge records.
pub(crate) struct RecordSplitter {
    buf: Vec<u8>,
    /// Start of the unconsumed data.
    start: usize,
    /// End of valid data.
    end: usize,
    /// Everything before this index is known to contain no NUL.
    scanned: usize,
    eof: bool,
}

impl RecordSplitter {
    /// The bytes of a range returned by [`next_record`](Self::next_record), valid until the next
    /// call.
    pub(crate) fn record(&self, (start, end): (usize, usize)) -> &[u8] {
        &self.buf[start..end]
    }

    pub(crate) fn new() -> Self {
        RecordSplitter {
            buf: vec![0; 64 * 1024],
            start: 0,
            end: 0,
            scanned: 0,
            eof: false,
        }
    }

    /// The next record as a range of `self.buf`, or `None` at end of input.
    pub(crate) fn next_record<R: Read>(
        &mut self,
        src: &mut R,
    ) -> std::io::Result<Option<(usize, usize)>> {
        loop {
            if let Some(i) = self.buf[self.scanned..self.end]
                .iter()
                .position(|&b| b == 0)
            {
                let nul = self.scanned + i;
                let range = (self.start, nul);
                self.start = nul + 1;
                self.scanned = self.start;
                return Ok(Some(range));
            }
            self.scanned = self.end;
            if self.eof {
                if self.start < self.end {
                    // No NUL after the last commit.
                    let range = (self.start, self.end);
                    self.start = self.end;
                    return Ok(Some(range));
                }
                return Ok(None);
            }
            if self.end == self.buf.len() {
                if self.start > 0 {
                    self.buf.copy_within(self.start..self.end, 0);
                    self.scanned -= self.start;
                    self.end -= self.start;
                    self.start = 0;
                } else {
                    let new_len = self.buf.len() * 2;
                    self.buf.resize(new_len, 0);
                }
            }
            let n = match src.read(&mut self.buf[self.end..]) {
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            if n == 0 {
                self.eof = true;
            } else {
                self.end += n;
            }
        }
    }
}

/// An iterator over the revisions of a repository, parsed while git is still writing.
///
/// Created with [`LogReader::open`]. Each item is `Ok(Revision)`; after the last one, the
/// iterator checks git's exit status and yields one final `Err` if git failed (or was
/// cancelled), then ends. Malformed records are skipped and counted
/// ([`parse_errors`](Self::parse_errors)), as in the C#.
///
/// Dropping the reader kills git. To stop it from another thread use
/// [`cancel_token`](Self::cancel_token).
pub struct LogReader {
    stream: GitStream,
    splitter: RecordSplitter,
    parser: Parser,
    refs: Arc<RefsSnapshot>,
    /// Set for a filtered log.
    rewrite: Option<Rewrite>,
    /// The stash entries to list.
    stashes: Stashes,
    done: bool,
    /// How git ended, until the commits that waited are handed out.
    failure: Option<GitError>,
}

impl LogReader {
    /// Loads the refs, then starts `git log`.
    pub fn open(runner: &GitRunner, options: &LogOptions) -> Result<LogReader> {
        Self::open_with(runner, options, CancelToken::new())
    }

    /// [`open`](Self::open) with a [`CancelToken`] created beforehand.
    pub fn open_with(
        runner: &GitRunner,
        options: &LogOptions,
        token: CancelToken,
    ) -> Result<LogReader> {
        let refs = Arc::new(RefsSnapshot::load(runner, &options.refs)?);
        Self::open_with_refs(runner, options, refs, token)
    }

    /// Starts `git log` using an already loaded [`RefsSnapshot`].
    pub fn open_with_refs(
        runner: &GitRunner,
        options: &LogOptions,
        refs: Arc<RefsSnapshot>,
        token: CancelToken,
    ) -> Result<LogReader> {
        let mut runner = runner.clone();
        let mut prepared = None;
        let mut rewrite = None;
        if options.filter != LogFilter::default() {
            let filter = options.filter.prepared(&runner, &refs, &token)?;
            // git folds the case of other than ASCII letters only in the user's locale.
            let typed = [&filter.author, &filter.committer, &filter.message];
            if !filter.match_case
                && (typed.iter().any(|t| !t.is_ascii()) || !filter.diff_content.is_ascii())
            {
                runner = runner.with_user_locale();
            }
            let options = LogOptions {
                filter,
                ..options.clone()
            };
            rewrite = Rewrite::open(&runner, &options, &token)?;
            prepared = Some(options);
        }
        let mut args = prepared.as_ref().unwrap_or(options).git_args();
        let listed = options.stashes
            && options.filter == LogFilter::default()
            && options.revisions.is_empty();
        let stashes = if listed {
            Stashes::read(&runner)?
        } else {
            Stashes::default()
        };
        // Nothing but `--` ends the arguments of a log that is not filtered.
        let end = args.len().saturating_sub(1);
        args.splice(
            end..end,
            stashes.entries.keys().map(|id| id.to_hex().into()),
        );
        let stream = runner.stream_with(args, token)?;
        Ok(LogReader {
            stream,
            splitter: RecordSplitter::new(),
            parser: Parser::new(options.all_bodies),
            refs,
            rewrite,
            stashes,
            done: false,
            failure: None,
        })
    }

    /// The refs that decorate the revisions.
    pub fn refs(&self) -> &Arc<RefsSnapshot> {
        &self.refs
    }

    /// Token that stops this reader from any thread.
    pub fn cancel_token(&self) -> CancelToken {
        self.stream.cancel_token()
    }

    /// Records skipped because they could not be parsed.
    pub fn parse_errors(&self) -> usize {
        self.parser.parse_errors()
    }
}

impl Iterator for LogReader {
    type Item = Result<Revision>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(rev) = self.rewrite.as_mut().and_then(Rewrite::pop) {
                return Some(Ok(rev));
            }
            if self.done {
                return self.failure.take().map(Err);
            }
            match self.splitter.next_record(&mut self.stream) {
                Err(e) => self.end(Some(e.into())),
                Ok(None) => {
                    let failure = self.stream.finish().err();
                    self.end(failure);
                }
                Ok(Some((a, b))) => {
                    if a == b {
                        continue;
                    }
                    let Some(mut rev) = self.parser.parse(&self.splitter.buf[a..b]) else {
                        continue;
                    };
                    // The index and the untracked files of a stash entry are no commits of
                    // their own.
                    if self.stashes.parts.contains(&rev.id) {
                        continue;
                    }
                    let decorations = self.refs.refs_at(&rev.id);
                    if !decorations.is_empty() {
                        rev.refs = decorations.to_vec();
                    }
                    if let Some(label) = self.stashes.entries.get(&rev.id) {
                        rev.parents.truncate(1);
                        rev.refs.insert(0, Arc::clone(label));
                    }
                    rev.is_head = self.refs.head.id == Some(rev.id);
                    match &mut self.rewrite {
                        Some(rewrite) => rewrite.push(rev),
                        None => return Some(Ok(rev)),
                    }
                }
            }
        }
    }
}

impl LogReader {
    fn end(&mut self, failure: Option<GitError>) {
        self.done = true;
        self.failure = failure;
        if let Some(rewrite) = &mut self.rewrite {
            rewrite.finish();
        }
    }
}

/// The stash entries of a log.
#[derive(Default)]
struct Stashes {
    /// The label of each entry's commit.
    entries: HashMap<ObjectId, Arc<GitRef>>,
    /// The commits that only make up an entry: all its parents but the first.
    parts: HashSet<ObjectId>,
}

impl Stashes {
    fn read(runner: &GitRunner) -> Result<Stashes> {
        // Without a working directory git refuses; there is nothing to list then.
        let out = runner.run([
            "-c",
            "log.showSignature=false",
            "stash",
            "list",
            "--format=%H %P",
        ])?;
        let mut stashes = Stashes::default();
        if !out.success() {
            return Ok(stashes);
        }
        for (index, line) in out.stdout_lossy().lines().enumerate() {
            let mut ids = line
                .split_whitespace()
                .filter_map(|hex| ObjectId::from_hex(hex.as_bytes()));
            let Some(id) = ids.next() else { continue };
            let label = GitRef {
                full_name: format!("refs/stash@{{{index}}}"),
                target: id,
                tag_object: None,
                kind: RefKind::Stash,
                is_checked_out: false,
                qualified: false,
            };
            // The newest entry names a commit that two entries share.
            stashes.entries.entry(id).or_insert_with(|| Arc::new(label));
            stashes.parts.extend(ids.skip(1));
        }
        Ok(stashes)
    }
}

/// Reads one commit by id (`RevisionReader.GetRevisionAsync`): `git log -z -1 --pretty=...
/// <sha>`. Because a full commit id never changes meaning, the output goes through `cache`.
/// `refs` and `is_head` of the result are not set. Returns `Ok(None)` if the commit does not
/// exist.
pub fn read_revision(
    runner: &GitRunner,
    cache: &CommandCache,
    id: &ObjectId,
    all_bodies: bool,
) -> Result<Option<Revision>> {
    let hex = id.to_hex();
    let args = [
        "log".to_owned(),
        "-z".to_owned(),
        "-1".to_owned(),
        format!("--pretty=format:{LOG_FORMAT}"),
        hex,
    ];
    let out = match runner.run_cached(cache, args) {
        Ok(o) => o,
        Err(GitError::Failed { .. }) => return Ok(None),
        Err(e) => return Err(e),
    };
    let first = out.stdout.split(|&b| b == 0).next().unwrap_or(&[]);
    if first.is_empty() {
        return Ok(None);
    }
    Ok(Parser::new(all_bodies).parse(first))
}

/// Messages from a [`LogTask`] background thread.
#[derive(Debug)]
pub enum LogEvent {
    /// The refs snapshot (sent first); revisions refer to the same refs.
    Refs(Arc<RefsSnapshot>),
    /// Newly parsed revisions, in log order.
    Batch(Vec<Revision>),
    /// git finished successfully. No more events follow.
    Finished {
        /// Total revisions delivered.
        count: usize,
        /// Records skipped because they were malformed.
        parse_errors: usize,
    },
    /// git (or the reader) failed. No more events follow. Not sent when cancelled.
    Failed(GitError),
}

/// Reads the log on a background thread and sends [`LogEvent`]s over a channel, in the batches
/// `RevisionReader.GetLog` uses: the first batch after 100 commits (quick feedback), later ones
/// after 25 000 commits or 500 ms, whichever comes first; the remainder at the end.
///
/// Dropping the task cancels it (kills git). `wake` is called after every event so the UI can
/// request a repaint (e.g. `move || ctx.request_repaint()`).
pub struct LogTask {
    token: CancelToken,
    thread: Option<JoinHandle<()>>,
}

impl LogTask {
    /// First batch size.
    pub const INITIAL_BATCH: usize = 100;
    /// Later batch size.
    pub const FURTHER_BATCH: usize = 25_000;
    /// Longest time between batches while commits are arriving.
    pub const MAX_UPDATE_DELAY: Duration = Duration::from_millis(500);

    /// Starts reading. Events arrive on the receiving end of `tx`; if the receiver is dropped the
    /// task stops by itself.
    pub fn spawn(
        runner: GitRunner,
        options: LogOptions,
        tx: Sender<LogEvent>,
        wake: impl Fn() + Send + 'static,
    ) -> LogTask {
        let token = CancelToken::new();
        let thread_token = token.clone();
        let thread = std::thread::Builder::new()
            .name("git-log".into())
            .spawn(move || run_log_task(&runner, &options, thread_token, &tx, &wake))
            .ok();
        LogTask { token, thread }
    }

    /// Stops reading and kills git. No further events are sent after the call returns... except
    /// ones already queued in the channel.
    pub fn cancel(&self) {
        self.token.cancel();
    }

    /// `true` once cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }

    /// `true` while the background thread is still running.
    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Waits for the thread to end (after [`cancel`](Self::cancel) this is quick).
    pub fn join(mut self) {
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for LogTask {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

fn run_log_task(
    runner: &GitRunner,
    options: &LogOptions,
    token: CancelToken,
    tx: &Sender<LogEvent>,
    wake: &dyn Fn(),
) {
    let send = |ev: LogEvent| -> bool {
        let ok = tx.send(ev).is_ok();
        wake();
        ok
    };
    let mut reader = match LogReader::open_with(runner, options, token.clone()) {
        Ok(r) => r,
        Err(GitError::Cancelled) => return,
        Err(e) => {
            send(LogEvent::Failed(e));
            return;
        }
    };
    if !send(LogEvent::Refs(Arc::clone(reader.refs()))) {
        return;
    }
    let mut batch: Vec<Revision> = Vec::with_capacity(LogTask::INITIAL_BATCH);
    let mut limit = LogTask::INITIAL_BATCH;
    let mut last_send = Instant::now();
    let mut count = 0usize;
    for item in reader.by_ref() {
        match item {
            Ok(rev) => {
                count += 1;
                batch.push(rev);
                if batch.len() >= limit || last_send.elapsed() >= LogTask::MAX_UPDATE_DELAY {
                    let full = std::mem::replace(
                        &mut batch,
                        Vec::with_capacity(LogTask::FURTHER_BATCH.min(4096)),
                    );
                    if !send(LogEvent::Batch(full)) {
                        return;
                    }
                    limit = LogTask::FURTHER_BATCH;
                    last_send = Instant::now();
                }
            }
            Err(GitError::Cancelled) => return,
            Err(e) => {
                if !batch.is_empty() {
                    send(LogEvent::Batch(std::mem::take(&mut batch)));
                }
                send(LogEvent::Failed(e));
                return;
            }
        }
    }
    if token.is_cancelled() {
        return;
    }
    if !batch.is_empty() && !send(LogEvent::Batch(batch)) {
        return;
    }
    send(LogEvent::Finished {
        count,
        parse_errors: reader.parse_errors(),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(parents: &str, msg: &str) -> Vec<u8> {
        format!(
            "{} {} {parents}\n100\n200\nAda\nada@x\nBob\nbob@x\n{msg}",
            "1".repeat(40),
            "2".repeat(40)
        )
        .into_bytes()
    }

    #[test]
    fn parses_fields_and_parents() {
        let p1 = "3".repeat(40);
        let p2 = "4".repeat(40);
        let mut p = Parser::new(true);
        let r = p
            .parse(&record(&format!("{p1} {p2}"), "Subject\n\nBody line\n"))
            .unwrap();
        assert_eq!(r.parents.len(), 2);
        assert_eq!(r.parents[1].to_hex(), p2);
        assert_eq!((r.author_time, r.commit_time), (100, 200));
        assert_eq!(&*r.author, "Ada");
        assert_eq!(&*r.committer_email, "bob@x");
        assert_eq!(r.subject, "Subject");
        assert!(r.has_multiline_message);
        assert_eq!(r.body.as_deref(), Some("Subject\n\nBody line"));
    }

    #[test]
    fn root_commit_empty_message_and_pool() {
        let mut p = Parser::new(false);
        let a = p.parse(&record("", "")).unwrap();
        assert!(a.parents.is_empty());
        assert_eq!(a.subject, "");
        assert!(!a.has_multiline_message);
        let b = p.parse(&record("", "x")).unwrap();
        assert!(Arc::ptr_eq(&a.author, &b.author), "names are pooled");
        assert_eq!(p.parse_errors(), 0);
    }

    #[test]
    fn vertical_feed_ends_subject_and_old_bodies_are_dropped() {
        // commit_time 200 is long before "six months ago": body dropped, flag kept.
        let mut p = Parser::new(false);
        let r = p.parse(&record("", "One\x0bTwo")).unwrap();
        assert_eq!(r.subject, "One");
        assert!(r.has_multiline_message);
        assert!(r.body.is_none());
        let mut p = Parser::new(true);
        assert_eq!(
            p.parse(&record("", "One\x0bTwo")).unwrap().body.as_deref(),
            Some("One\nTwo")
        );
    }

    #[test]
    fn malformed_records_are_counted() {
        let mut p = Parser::new(true);
        assert!(p.parse(b"short").is_none());
        let mut bad = record("", "x");
        bad[3] = b'z';
        assert!(p.parse(&bad).is_none());
        assert_eq!(p.parse_errors(), 2);
    }

    #[test]
    fn splitter_handles_chunks_and_missing_final_nul() {
        struct Slow<'a>(&'a [u8]);
        impl Read for Slow<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = self.0.len().min(buf.len()).min(3);
                buf[..n].copy_from_slice(&self.0[..n]);
                self.0 = &self.0[n..];
                Ok(n)
            }
        }
        let data = b"alpha\0beta\0\0gamma";
        let mut src = Slow(data);
        let mut s = RecordSplitter::new();
        let mut got: Vec<Vec<u8>> = Vec::new();
        while let Some((a, b)) = s.next_record(&mut src).unwrap() {
            got.push(s.buf[a..b].to_vec());
        }
        assert_eq!(got, [&b"alpha"[..], b"beta", b"", b"gamma"]);
    }

    #[test]
    fn default_args_match_the_c_sharp_command() {
        let a = LogOptions::default().git_args();
        assert_eq!(a[..2], ["log", "-z"]);
        assert!(a.iter().any(|a| a == "--all"));
        assert!(a.iter().any(|a| a == "--exclude=refs/stash"));
        assert_eq!(a.last().and_then(|a| a.to_str()), Some("--"));
        assert_eq!(a.len(), 12, "no arguments of a filter: {a:?}");
        let topo = LogOptions {
            sort: SortOrder::Topology,
            ..LogOptions::default()
        };
        assert!(topo.git_args().iter().any(|a| a == "--topo-order"));
    }
}
