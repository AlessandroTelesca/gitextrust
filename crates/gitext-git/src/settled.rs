//! "Settled stamp" of files, for caching answers that depend on files git replaces.
//!
//! Port of `GitModule.GetSettledStamp` / `GetSettledConfigStamp` and the index-stamp caching
//! in `InTheMiddleOfConflictedMerge` (`GitCommands/Git/GitModule.cs` ~584-700).
//!
//! A stamp identifies the contents of files by modification time and size. Because timestamps
//! can be coarse and git replaces files rather than appending to them, a file written within the
//! last 3 seconds is not trusted: [`settled_stamp`] returns `None` and the caller must recompute
//! instead of caching.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Files modified more recently than this are "not settled" (the C# uses 3 seconds).
pub const SETTLE_TIME: Duration = Duration::from_secs(3);

/// A value identifying the current state of `paths`, or `None` if any file was written within
/// [`SETTLE_TIME`] or cannot be inspected. Missing paths contribute a fixed marker.
pub fn settled_stamp<P: AsRef<Path>>(paths: &[P]) -> Option<String> {
    let now = SystemTime::now();
    let mut stamp = String::new();
    for p in paths {
        let meta = match std::fs::metadata(p.as_ref()) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                stamp.push_str("-;");
                continue;
            }
            Err(_) => return None,
        };
        let modified = meta.modified().ok()?;
        // A modification time in the future counts as "just written" (clock skew).
        match now.duration_since(modified) {
            Ok(age) if age >= SETTLE_TIME => {}
            _ => return None,
        }
        let nanos = modified.duration_since(UNIX_EPOCH).ok()?.as_nanos();
        let len = if meta.is_file() { meta.len() } else { 0 };
        stamp.push_str(&format!("{nanos}:{len};"));
    }
    Some(stamp)
}

/// Stamp of the files that define the repository configuration: the repository config,
/// `config.worktree`, the legacy `remotes` directory, and the global and system config.
/// Returns `None` if the configuration is partly given in the environment (`GIT_CONFIG*`), which
/// is not in any file. Included files (`[include]`) are not covered.
pub fn config_stamp(git_dir: &Path, common_dir: &Path) -> Option<String> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
    if std::env::var_os("GIT_CONFIG").is_some()
        || std::env::var_os("GIT_CONFIG_COUNT").is_some()
        || std::env::var_os("GIT_CONFIG_PARAMETERS").is_some()
    {
        return None;
    }
    let mut paths: Vec<PathBuf> = vec![
        common_dir.join("config"),
        git_dir.join("config.worktree"),
        common_dir.join("remotes"),
    ];
    if let Some(global) = env("GIT_CONFIG_GLOBAL") {
        paths.push(PathBuf::from(global));
    } else {
        let home = env("HOME").map(PathBuf::from).unwrap_or_default();
        let xdg = env("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        paths.push(home.join(".gitconfig"));
        paths.push(xdg.join("git").join("config"));
    }
    if let Some(system) = env("GIT_CONFIG_SYSTEM") {
        paths.push(PathBuf::from(system));
    }
    settled_stamp(&paths)
}

/// A single cached value valid while a [`settled_stamp`] stays the same.
///
/// ```ignore
/// // "Is a merge conflicted?" only changes when the index file does.
/// let stamp = settled_stamp(&[git_dir.join("index")]);
/// let conflicted = cache.get_or_compute(stamp, || runner.run(["ls-files", "--unmerged"]));
/// ```
///
/// With a `None` stamp the value is always recomputed and never stored. The stamp must be taken
/// **before** computing, so a change in between is noticed on the next call.
pub struct StampedCache<T: Clone> {
    slot: Mutex<Option<(String, T)>>,
}

impl<T: Clone> Default for StampedCache<T> {
    fn default() -> Self {
        StampedCache {
            slot: Mutex::new(None),
        }
    }
}

impl<T: Clone> StampedCache<T> {
    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the stored value if `stamp` equals the stored one, otherwise computes, stores
    /// (only when `stamp` is `Some`) and returns it.
    pub fn get_or_compute(&self, stamp: Option<String>, compute: impl FnOnce() -> T) -> T {
        if let Some(s) = &stamp {
            let slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((stored, value)) = slot.as_ref()
                && stored == s
            {
                return value.clone();
            }
        }
        let value = compute();
        if let Some(s) = stamp {
            *self.slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((s, value.clone()));
        }
        value
    }

    /// Forgets the stored value.
    pub fn invalidate(&self) {
        *self.slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn stamp_is_none_for_fresh_files_and_missing_is_marker() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("index");
        assert_eq!(settled_stamp(&[&f]).as_deref(), Some("-;"));
        std::fs::write(&f, b"x").unwrap();
        assert_eq!(settled_stamp(&[&f]), None, "just written: not settled");
    }

    #[test]
    fn stamp_changes_with_content_once_settled() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("index");
        std::fs::write(&f, b"x").unwrap();
        let old = SystemTime::now() - Duration::from_secs(60);
        let set = |t: SystemTime| {
            std::fs::File::options()
                .write(true)
                .open(&f)
                .unwrap()
                .set_modified(t)
                .unwrap()
        };
        set(old);
        let a = settled_stamp(&[&f]).unwrap();
        assert_eq!(settled_stamp(&[&f]).unwrap(), a);
        set(old - Duration::from_secs(5));
        assert_ne!(settled_stamp(&[&f]).unwrap(), a);
    }

    #[test]
    fn stamped_cache_reuses_only_with_equal_stamp() {
        let c = StampedCache::new();
        let calls = Cell::new(0);
        let compute = || {
            calls.set(calls.get() + 1);
            calls.get()
        };
        assert_eq!(c.get_or_compute(Some("a".into()), compute), 1);
        assert_eq!(c.get_or_compute(Some("a".into()), compute), 1);
        assert_eq!(c.get_or_compute(Some("b".into()), compute), 2);
        assert_eq!(c.get_or_compute(None, compute), 3, "None never caches");
        assert_eq!(c.get_or_compute(Some("b".into()), compute), 2);
        c.invalidate();
        assert_eq!(c.get_or_compute(Some("b".into()), compute), 4);
    }
}
