//! The large files in the history of HEAD, for the plugin "Find large files" (GE's
//! `FindLargeFilesForm`, which runs `ls-tree` on every commit of `rev-list HEAD`).
//!
//! The same numbers come from three processes: the large blobs from
//! `cat-file --batch-all-objects`, the shape of the history from `rev-list --parents` and, in
//! one `log --raw`, what each commit changed against its first parent. So the large files a
//! commit holds are those of its first parent with these changes, and no tree is listed.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::error::{GitError, Result};
use crate::object_id::ObjectId;
use crate::path;
use crate::runner::{CancelToken, GitRunner, GitStream};

/// How often the progress is told.
const EVERY: Duration = Duration::from_millis(150);

/// A blob of at least the size asked for that a commit of HEAD's history holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LargeFile {
    pub id: ObjectId,
    /// Bytes of the file.
    pub size: u64,
    /// Bytes it takes in the object database, compressed or as a delta.
    pub disk_size: u64,
    /// Where it was found, the one of the newest commit first.
    pub paths: Vec<PathBuf>,
    /// How many commits hold it.
    pub commits: usize,
    /// The newest committer date among those, in unix seconds.
    pub last_commit: i64,
}

/// How far a scan is.
#[derive(Clone, Debug)]
pub struct LargeFilesProgress {
    /// Commits looked at.
    pub done: usize,
    pub total: usize,
    /// What was found in them.
    pub files: Vec<LargeFile>,
}

/// Each `delimiter`-ended record of `stream`, without the delimiter; stops when `cancel` is set.
fn records(
    mut stream: GitStream,
    delimiter: u8,
    cancel: &CancelToken,
    mut take: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let mut reader = BufReader::with_capacity(1 << 16, &mut stream);
    let mut record = Vec::new();
    loop {
        record.clear();
        if reader.read_until(delimiter, &mut record)? == 0 {
            break;
        }
        if cancel.is_cancelled() {
            return Err(GitError::Cancelled);
        }
        if record.last() == Some(&delimiter) {
            record.pop();
        }
        take(&record)?;
    }
    drop(reader);
    stream.finish()
}

fn parse_error(what: &str, record: &[u8]) -> GitError {
    GitError::Parse(format!("{what}: {}", String::from_utf8_lossy(record)))
}

/// The blobs of the object database with at least `min_size` bytes: size and size on disk.
fn large_blobs(
    runner: &GitRunner,
    min_size: u64,
    cancel: &CancelToken,
) -> Result<HashMap<ObjectId, (u64, u64)>> {
    let args = [
        "cat-file",
        "--batch-all-objects",
        "--unordered",
        "--batch-check=%(objectname) %(objecttype) %(objectsize) %(objectsize:disk)",
    ];
    let mut found = HashMap::new();
    let stream = runner.stream_with(args, cancel.clone())?;
    records(stream, b'\n', cancel, |line| {
        let mut fields = line.split(|&b| b == b' ');
        let (Some(id), Some(kind), Some(size), Some(disk)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Ok(());
        };
        if kind != b"blob" {
            return Ok(());
        }
        let number = |f: &[u8]| std::str::from_utf8(f).ok()?.parse::<u64>().ok();
        if let (Some(id), Some(size), Some(disk)) =
            (ObjectId::from_hex(id), number(size), number(disk))
            && size >= min_size
        {
            found.insert(id, (size, disk));
        }
        Ok(())
    })?;
    Ok(found)
}

/// The large files of a commit: path to index of the blob.
type Held = HashMap<Vec<u8>, usize>;

/// What the history pass collects.
struct Scan {
    files: Vec<LargeFile>,
    index: HashMap<ObjectId, usize>,
    /// The commit that counted a file last: one that has it twice counts once.
    counted: Vec<usize>,
    /// Of the commits that are the first parent of one still to come.
    held: HashMap<ObjectId, Rc<Held>>,
    /// How many commits still to come have each commit as their first parent.
    children: HashMap<ObjectId, usize>,
    done: usize,
}

/// The commit being read.
struct Current {
    id: ObjectId,
    date: i64,
    held: Rc<Held>,
}

impl Scan {
    /// `\x01<id> <committer date> <parents>`
    fn start(&mut self, header: &[u8]) -> Result<Current> {
        let mut fields = header.split(|&b| b == b' ').filter(|f| !f.is_empty());
        let id = fields.next().and_then(ObjectId::from_hex);
        let date = fields
            .next()
            .and_then(|f| std::str::from_utf8(f).ok()?.parse().ok());
        let (Some(id), Some(date)) = (id, date) else {
            return Err(parse_error("unexpected commit header", header));
        };
        let mut held = Rc::default();
        if let Some(parent) = fields.next().and_then(ObjectId::from_hex) {
            let last = self.children.get_mut(&parent).is_none_or(|left| {
                *left = left.saturating_sub(1);
                *left == 0
            });
            // The last child takes it over, so a line of history is changed in place.
            let parents = if last {
                self.held.remove(&parent)
            } else {
                self.held.get(&parent).cloned()
            };
            held = parents.unwrap_or_default();
        }
        Ok(Current { id, date, held })
    }

    /// `:<old mode> <new mode> <old id> <new id> <status>` and the path.
    fn change(&mut self, commit: &mut Current, meta: &[u8], name: &[u8]) {
        let mut fields = meta.split(|&b| b == b' ');
        let mode = fields.nth(1).unwrap_or_default();
        let id = fields.nth(1).and_then(ObjectId::from_hex);
        // A blob or a symbolic link, not a submodule or a deletion.
        let file = mode.starts_with(b"10") || mode.starts_with(b"12");
        let blob = id
            .filter(|_| file)
            .and_then(|id| self.index.get(&id).copied());
        match blob {
            Some(blob) => {
                Rc::make_mut(&mut commit.held).insert(name.to_vec(), blob);
                let file = &mut self.files[blob];
                let path = path::from_bytes(name);
                if !file.paths.contains(&path) {
                    file.paths.push(path);
                }
            }
            None if commit.held.contains_key(name) => {
                Rc::make_mut(&mut commit.held).remove(name);
            }
            None => {}
        }
    }

    fn end(&mut self, commit: Current) {
        self.done += 1;
        for &blob in commit.held.values() {
            if std::mem::replace(&mut self.counted[blob], self.done) == self.done {
                continue;
            }
            let file = &mut self.files[blob];
            file.commits += 1;
            file.last_commit = file.last_commit.max(commit.date);
        }
        if self.children.get(&commit.id).is_some_and(|&left| left > 0) {
            self.held.insert(commit.id, commit.held);
        }
    }

    /// The files a commit holds so far.
    fn found(&self) -> Vec<LargeFile> {
        let held = self.files.iter().filter(|f| f.commits > 0);
        held.map(|f| {
            let mut file = f.clone();
            file.paths.reverse();
            file
        })
        .collect()
    }
}

/// The blobs of at least `min_size` bytes in the history of HEAD, largest first. `progress` is
/// told now and then what was found so far. Empty without a commit.
pub fn find_large_files(
    runner: &GitRunner,
    min_size: u64,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(LargeFilesProgress),
) -> Result<Vec<LargeFile>> {
    let head = runner.run(["rev-parse", "--verify", "-q", "HEAD^{commit}"])?;
    if !head.success() {
        return Ok(Vec::new());
    }
    let blobs = large_blobs(runner, min_size, cancel)?;
    if blobs.is_empty() {
        return Ok(Vec::new());
    }
    let mut scan = Scan {
        files: Vec::with_capacity(blobs.len()),
        index: HashMap::with_capacity(blobs.len()),
        counted: vec![0; blobs.len()],
        held: HashMap::new(),
        children: HashMap::new(),
        done: 0,
    };
    for (id, (size, disk_size)) in blobs {
        scan.index.insert(id, scan.files.len());
        scan.files.push(LargeFile {
            id,
            size,
            disk_size,
            paths: Vec::new(),
            commits: 0,
            last_commit: 0,
        });
    }

    let mut total = 0;
    let args = ["rev-list", "--parents", "HEAD", "--"];
    let stream = runner.stream_with(args, cancel.clone())?;
    records(stream, b'\n', cancel, |line| {
        let mut ids = line.split(|&b| b == b' ');
        if ids.next().is_some() {
            total += 1;
            if let Some(parent) = ids.next().and_then(ObjectId::from_hex) {
                *scan.children.entry(parent).or_default() += 1;
            }
        }
        Ok(())
    })?;

    let args = [
        "log",
        "--topo-order",
        "--reverse",
        "--root",
        "--diff-merges=first-parent",
        "--raw",
        "-z",
        "--no-abbrev",
        "--no-renames",
        "--no-show-signature",
        "--no-color",
        "--format=%x01%H %ct %P",
        "HEAD",
        "--",
    ];
    let mut current: Option<Current> = None;
    let mut meta: Option<Vec<u8>> = None;
    let mut told = Instant::now();
    let stream = runner.stream_with(args, cancel.clone())?;
    records(stream, 0, cancel, |record| {
        // A path follows its line of metadata, whatever it looks like.
        if let Some(meta) = meta.take() {
            if let Some(commit) = &mut current {
                scan.change(commit, &meta, record);
            }
            return Ok(());
        }
        let record = record.strip_prefix(b"\n").unwrap_or(record);
        if let Some(header) = record.strip_prefix(b"\x01") {
            if let Some(commit) = current.take() {
                scan.end(commit);
            }
            if told.elapsed() >= EVERY {
                told = Instant::now();
                progress(LargeFilesProgress {
                    done: scan.done,
                    total,
                    files: scan.found(),
                });
            }
            current = Some(scan.start(header)?);
        } else if record.starts_with(b":") {
            meta = Some(record.to_vec());
        }
        Ok(())
    })?;
    if let Some(commit) = current.take() {
        scan.end(commit);
    }
    let mut files = scan.found();
    files.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.paths.cmp(&b.paths)));
    Ok(files)
}
