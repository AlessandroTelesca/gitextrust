//! LRU cache for git output that can never change.
//!
//! Port of `GitCommands/Git/CommandCache.cs` (on top of `GitExtUtils/MruCache.cs`). Same
//! semantics: bounded (default capacity 50), least recently *used* entry is evicted, a lookup
//! promotes the entry, inserting an existing key replaces it and promotes it, empty keys are
//! never cached. Differences: values are raw bytes instead of Base64 strings, and there is no
//! `Changed` event.
//!
//! Only cache commands whose output is a pure function of immutable objects, e.g. `log -1 <full
//! sha>` or a diff between two full shas. Never cache anything that reads refs, notes or the
//! work tree.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::sync::{Arc, Mutex};

use crate::runner::os_bytes;

/// Default number of cached commands, as in the C# `CommandCache(int capacity = 50)`.
pub const DEFAULT_CAPACITY: usize = 50;

/// Output and error bytes of a cached command. Cloning is cheap (shared buffers).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedOutput {
    /// Captured stdout.
    pub stdout: Arc<[u8]>,
    /// Captured stderr.
    pub stderr: Arc<[u8]>,
}

struct Entry {
    value: CachedOutput,
    /// Logical clock value of the last use; the smallest is evicted first.
    used: u64,
}

struct Inner {
    map: HashMap<Vec<u8>, Entry>,
    clock: u64,
}

/// A thread-safe, bounded LRU of command outputs keyed by the command arguments.
///
/// Create one per repository. Eviction scans the (small) map, which is fine at the default
/// capacity of 50.
pub struct CommandCache {
    capacity: usize,
    inner: Mutex<Inner>,
}

impl Default for CommandCache {
    fn default() -> Self {
        Self::new(DEFAULT_CAPACITY)
    }
}

impl CommandCache {
    /// A cache holding at most `capacity` commands (at least 1).
    pub fn new(capacity: usize) -> Self {
        CommandCache {
            capacity: capacity.max(1),
            inner: Mutex::new(Inner {
                map: HashMap::new(),
                clock: 0,
            }),
        }
    }

    /// Builds the cache key for an argument list: the arguments joined by NUL bytes.
    pub fn key<'a>(args: impl IntoIterator<Item = &'a OsStr>) -> Vec<u8> {
        let mut key = Vec::new();
        for (i, a) in args.into_iter().enumerate() {
            if i > 0 {
                key.push(0);
            }
            key.extend_from_slice(os_bytes(a));
        }
        key
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Looks up a key and, on a hit, marks it most recently used.
    pub fn get(&self, key: &[u8]) -> Option<CachedOutput> {
        if key.is_empty() {
            return None;
        }
        let mut inner = self.lock();
        inner.clock += 1;
        let now = inner.clock;
        let entry = inner.map.get_mut(key)?;
        entry.used = now;
        Some(entry.value.clone())
    }

    /// Stores (or replaces) an entry, evicting the least recently used one if the cache is full.
    /// Empty keys are ignored.
    pub fn insert(&self, key: Vec<u8>, value: CachedOutput) {
        if key.is_empty() {
            return;
        }
        let mut inner = self.lock();
        inner.clock += 1;
        let now = inner.clock;
        if !inner.map.contains_key(&key) && inner.map.len() >= self.capacity {
            let oldest = inner
                .map
                .iter()
                .min_by_key(|(_, e)| e.used)
                .map(|(k, _)| k.clone());
            if let Some(k) = oldest {
                inner.map.remove(&k);
            }
        }
        inner.map.insert(key, Entry { value, used: now });
    }

    /// The cached commands (keys with NULs shown as spaces), most recently used first.
    pub fn cached_commands(&self) -> Vec<String> {
        let inner = self.lock();
        let mut all: Vec<(&Vec<u8>, u64)> = inner.map.iter().map(|(k, e)| (k, e.used)).collect();
        all.sort_by_key(|(_, used)| std::cmp::Reverse(*used));
        all.into_iter()
            .map(|(k, _)| String::from_utf8_lossy(k).replace('\0', " "))
            .collect()
    }

    /// Number of cached commands.
    pub fn len(&self) -> usize {
        self.lock().map.len()
    }

    /// `true` if nothing is cached.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The maximum number of cached commands.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Removes everything.
    pub fn clear(&self) {
        self.lock().map.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(s: &str) -> CachedOutput {
        CachedOutput {
            stdout: Arc::from(s.as_bytes()),
            stderr: Arc::from(&b""[..]),
        }
    }

    #[test]
    fn hit_miss_and_eviction_order() {
        let c = CommandCache::new(2);
        assert!(c.get(b"a").is_none());
        c.insert(b"a".to_vec(), out("1"));
        c.insert(b"b".to_vec(), out("2"));
        // Touch "a" so "b" becomes the least recently used.
        assert_eq!(&*c.get(b"a").unwrap().stdout, b"1");
        c.insert(b"c".to_vec(), out("3"));
        assert!(c.get(b"b").is_none(), "b was evicted");
        assert!(c.get(b"a").is_some());
        assert!(c.get(b"c").is_some());
        assert_eq!(c.len(), 2);
        assert_eq!(c.cached_commands().len(), 2);
    }

    #[test]
    fn replace_promotes_and_empty_key_ignored() {
        let c = CommandCache::new(2);
        c.insert(b"a".to_vec(), out("1"));
        c.insert(b"b".to_vec(), out("2"));
        c.insert(b"a".to_vec(), out("1b"));
        c.insert(b"c".to_vec(), out("3"));
        assert!(c.get(b"b").is_none());
        assert_eq!(&*c.get(b"a").unwrap().stdout, b"1b");
        c.insert(Vec::new(), out("x"));
        assert!(c.get(b"").is_none());
        c.clear();
        assert!(c.is_empty());
    }

    #[test]
    fn key_joins_args() {
        let k = CommandCache::key([OsStr::new("log"), OsStr::new("-1")]);
        assert_eq!(k, b"log\0-1");
    }
}
