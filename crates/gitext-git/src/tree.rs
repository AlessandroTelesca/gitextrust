//! Directory listings and file contents of a commit.
//!
//! Port of `GitCommands/Git/GitTreeParser.cs` and the `ls-tree` / `show <commit>:<path>` calls of
//! `GitModule`. A directory is listed on its own (no `-r`), so a file tree can load lazily.

use std::collections::HashSet;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use crate::cache::CommandCache;
use crate::diff::{MODE_SUBMODULE, parse_mode};
use crate::error::Result;
use crate::object_id::ObjectId;
use crate::path;
use crate::runner::{GitRunner, os_bytes};

/// How many bytes git inspects for a NUL to call a file binary (`FIRST_FEW_BYTES`).
pub const BINARY_PROBE_LEN: usize = 8000;

/// What a tree entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntryKind {
    /// A regular file (mode `100644` or `100755`).
    Blob,
    /// A directory.
    Tree,
    /// A submodule: the entry's id is a commit of the other repository.
    Commit,
    /// A symbolic link; the blob holds the target.
    Symlink,
}

/// One entry of a directory. Port of `GitItem`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeEntry {
    /// `0o100644`, `0o100755`, `0o120000`, `0o040000` or `0o160000`.
    pub mode: u32,
    /// File, directory, ...
    pub kind: EntryKind,
    /// Blob, tree or (submodule) commit id.
    pub id: ObjectId,
    /// Size in bytes of a blob; `None` for directories and submodules.
    pub size: Option<u64>,
    /// Name within the directory (not the full path).
    pub name: PathBuf,
}

impl TreeEntry {
    /// An executable file.
    pub fn is_executable(&self) -> bool {
        self.mode == 0o100755
    }
}

/// Parses `git ls-tree -z` output, with or without the size column of `-l`. Entries that do not
/// look right are skipped, as in the C#.
pub fn parse_tree(output: &[u8]) -> Vec<TreeEntry> {
    output
        .split(|&b| b == 0)
        .filter_map(parse_tree_entry)
        .collect()
}

/// `<mode> <type> <id>[ <size>]\t<name>`
fn parse_tree_entry(record: &[u8]) -> Option<TreeEntry> {
    let tab = record.iter().position(|&b| b == b'\t')?;
    let (info, name) = (&record[..tab], &record[tab + 1..]);
    let mut fields = info.split(|&b| b == b' ').filter(|f| !f.is_empty());
    let mode_text = fields.next().filter(|m| m.len() == 6)?;
    let mode = parse_mode(mode_text)?;
    let kind = match fields.next()? {
        b"tree" => EntryKind::Tree,
        b"commit" => EntryKind::Commit,
        b"blob" if mode == 0o120000 => EntryKind::Symlink,
        b"blob" => EntryKind::Blob,
        _ => return None,
    };
    let id = ObjectId::from_hex(fields.next()?)?;
    // "-" for directories and submodules.
    let size = fields
        .next()
        .and_then(|s| std::str::from_utf8(s).ok()?.parse().ok())
        .filter(|_| mode != MODE_SUBMODULE);
    (!name.is_empty()).then(|| TreeEntry {
        mode,
        kind,
        id,
        size,
        name: path::from_bytes(name),
    })
}

/// `<commit>:<path>`, or just `<commit>` for the root directory.
fn object_at(commit: &ObjectId, path: &Path) -> OsString {
    let mut spec = commit.to_hex().into_bytes();
    let mut bytes = os_bytes(path.as_os_str());
    while let Some(b) = bytes.strip_suffix(b"/") {
        bytes = b;
    }
    if !bytes.is_empty() {
        spec.push(b':');
        spec.extend_from_slice(bytes);
    }
    OsString::from_vec(spec)
}

/// The entries of the directory `dir` in `commit`, in git's order; an empty `dir` is the root.
/// Fails if `dir` is not a directory there. Cached.
pub fn list_tree(
    runner: &GitRunner,
    cache: &CommandCache,
    commit: &ObjectId,
    dir: &Path,
) -> Result<Vec<TreeEntry>> {
    let args: [OsString; 5] = [
        "ls-tree".into(),
        "-z".into(),
        "-l".into(),
        "--full-tree".into(),
        object_at(commit, dir),
    ];
    Ok(parse_tree(&runner.run_cached(cache, args)?.stdout))
}

/// The entries of the directory `dir` as the index has them (GE's `GitModule.GetTree` of the
/// artificial commits: `ls-files --stage`); an empty `dir` is the root. A directory has no id
/// (all zeroes) and nothing has a size. Not cached: the index changes.
pub fn list_index(runner: &GitRunner, dir: &Path) -> Result<Vec<TreeEntry>> {
    let mut args: Vec<OsString> = [
        "--literal-pathspecs",
        "ls-files",
        "-z",
        "--full-name",
        "--stage",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    if !dir.as_os_str().is_empty() {
        args.push("--".into());
        args.push(dir.into());
    }
    Ok(parse_index(&runner.run_ok(args)?.stdout, dir))
}

/// Parses `<mode> <id> <stage>\t<path>` records sorted by path into the entries of `dir`.
fn parse_index(output: &[u8], dir: &Path) -> Vec<TreeEntry> {
    let mut entries: Vec<TreeEntry> = Vec::new();
    let mut folders = HashSet::new();
    for record in output.split(|&b| b == 0) {
        let Some(tab) = record.iter().position(|&b| b == b'\t') else {
            continue;
        };
        let mut fields = record[..tab].split(|&b| b == b' ');
        let mode = fields.next().and_then(parse_mode);
        let id = fields.next().and_then(ObjectId::from_hex);
        let (Some(mode), Some(id)) = (mode, id) else {
            continue;
        };
        let full = path::from_bytes(&record[tab + 1..]);
        let Ok(rest) = full.strip_prefix(dir) else {
            continue;
        };
        let mut parts = rest.components();
        let Some(name) = parts.next() else { continue };
        let name = PathBuf::from(name.as_os_str());
        if parts.next().is_some() {
            if folders.insert(name.clone()) {
                entries.push(TreeEntry {
                    mode: 0o040000,
                    kind: EntryKind::Tree,
                    id: ObjectId::from_bytes([0; 20]),
                    size: None,
                    name,
                });
            }
        // A conflicted file has one record per stage, next to each other.
        } else if entries.last().is_none_or(|e| e.name != name) {
            let kind = match mode {
                MODE_SUBMODULE => EntryKind::Commit,
                0o120000 => EntryKind::Symlink,
                _ => EntryKind::Blob,
            };
            entries.push(TreeEntry {
                mode,
                kind,
                id,
                size: None,
                name,
            });
        }
    }
    entries
}

/// The contents of `file` in `commit`, byte for byte. Not cached (files can be large). Fails if
/// there is no file at that path (also for directories and submodules).
pub fn read_file(runner: &GitRunner, commit: &ObjectId, file: &Path) -> Result<Vec<u8>> {
    let args: [OsString; 3] = ["cat-file".into(), "blob".into(), object_at(commit, file)];
    Ok(runner.run_ok(args)?.stdout)
}

/// The contents of a blob, e.g. [`TreeEntry::id`] or [`ChangedFile::old_id`]. Not cached.
///
/// [`ChangedFile::old_id`]: crate::ChangedFile::old_id
pub fn read_blob(runner: &GitRunner, id: &ObjectId) -> Result<Vec<u8>> {
    Ok(runner.run_ok(["cat-file", "blob", &id.to_hex()])?.stdout)
}

/// git's heuristic: a NUL byte among the first [`BINARY_PROBE_LEN`] bytes. Attributes
/// (`.gitattributes`) are not consulted.
pub fn is_binary(data: &[u8]) -> bool {
    data[..data.len().min(BINARY_PROBE_LEN)].contains(&0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_records_become_the_entries_of_one_directory() {
        let id = |c: char| c.to_string().repeat(40);
        let out = format!(
            "100644 {a} 0\ta.txt\0100755 {b} 1\tboth\0100755 {b} 2\tboth\0\
             120000 {a} 0\tdir/link\0100644 {a} 0\tdir/sub/x\0160000 {b} 0\tsubm\0",
            a = id('a'),
            b = id('b'),
        );
        let names = |dir: &str| {
            parse_index(out.as_bytes(), Path::new(dir))
                .into_iter()
                .map(|e| (e.name.display().to_string(), e.kind))
                .collect::<Vec<_>>()
        };
        let entry = |name: &str, kind| (name.to_owned(), kind);
        assert_eq!(
            names(""),
            [
                entry("a.txt", EntryKind::Blob),
                entry("both", EntryKind::Blob),
                entry("dir", EntryKind::Tree),
                entry("subm", EntryKind::Commit),
            ]
        );
        assert_eq!(
            names("dir"),
            [
                entry("link", EntryKind::Symlink),
                entry("sub", EntryKind::Tree)
            ]
        );
    }

    /// Ports `GitTreeParserTests.Parse_should_return_the_list`.
    #[test]
    fn parses_the_list_of_the_c_sharp_test() {
        let out = concat!(
            "100644 blob 25d7b5d771e84982a3dfd8bd537531d8fb45d491\t.editorconfig\0",
            "100644 blob bf29d31ff93be092ce746849e8db0984d4a83231\t.gitattributes\0",
            "040000 tree 93185d6bd18327f5a23bc34e7eb75e66ec0ef2d1\t.github\0",
            "100644 blob 46cccae116d2e5a1a2f818b0b31adde4ab3800a9\t.gitignore\0",
            "100644 blob e55070b6c781e278bc68fc1b2525f56318d18244\t.gitmodules\0",
            "100644 blob 1a569e3aa555e8cdf14dcc29f9bf4edf9aa465eb\t.mailmap\0",
            "040000 tree 5c1f6ae123f16e2bee1c5a064cf293c11250d98f\t.nuget\0",
            "100644 blob 1e53ed8f6759a92d4596af6a99ef04f1554bfd57\t.travis.yml\0",
            "100644 blob 960498876e233a6119e20fc73171bca2e26f57c0\t space first\0",
            "100644 blob 38f33cf556b4aae690c640e48375cf1ff659b7a6\t space /in / path .txt\0",
            "040000 tree 58d57013ed2ef925fc1b3f6fe72ead258c522e75\tBin\0",
            "160000 commit ec097fc11ec61f502d5fced60e27d54b5fe326c0\tsubm\0",
            "040000 tree 0c7cce8981b980d03431f65b9b54c680a467fa2e\tBuild",
        );
        let items = parse_tree(out.as_bytes());
        assert_eq!(items.len(), 13);
        let check = |i: usize, id: &str, mode: u32, name: &str, kind: EntryKind| {
            let item = &items[i];
            assert_eq!(item.id.to_hex(), id);
            assert_eq!(item.mode, mode);
            assert_eq!(item.name, Path::new(name));
            assert_eq!(item.kind, kind);
        };
        check(
            3,
            "46cccae116d2e5a1a2f818b0b31adde4ab3800a9",
            0o100644,
            ".gitignore",
            EntryKind::Blob,
        );
        check(
            9,
            "38f33cf556b4aae690c640e48375cf1ff659b7a6",
            0o100644,
            " space /in / path .txt",
            EntryKind::Blob,
        );
        check(
            10,
            "58d57013ed2ef925fc1b3f6fe72ead258c522e75",
            0o040000,
            "Bin",
            EntryKind::Tree,
        );
        check(
            11,
            "ec097fc11ec61f502d5fced60e27d54b5fe326c0",
            0o160000,
            "subm",
            EntryKind::Commit,
        );
    }

    /// Ports `Parse_should_return_empty_if_null` and
    /// `ParseSingle_should_return_null_if_input_invalid`.
    #[test]
    fn rejects_invalid_entries() {
        assert!(parse_tree(b"").is_empty());
        let z = "0".repeat(40);
        for bad in [
            "Hello World".to_owned(),
            format!("ZZZZZZ blob {z}\tREADME.md"),
            format!("100644 blob {}\tREADME.md", &z[1..]),
            format!("100644 blob {z}0\tREADME.md"),
            format!("100644 ZZZZ {z}0\tREADME.md"),
            format!("1006444 blob {z}\tREADME.md"),
            format!("10064 blob {z}\tREADME.md"),
            "100644 blob 960498876e233a6119e20fc73171bca2e26f57c0 space".to_owned(),
        ] {
            assert!(parse_tree(bad.as_bytes()).is_empty(), "{bad}");
        }
    }

    /// `ParseSingle_should_return_GitItem`, and the `-l` size column.
    #[test]
    fn single_entries_with_and_without_size() {
        let id = "25d7b5d771e84982a3dfd8bd537531d8fb45d491";
        let plain = parse_tree(format!("100644 blob {id}\t.editorconfig").as_bytes());
        assert_eq!(plain[0].name, Path::new(".editorconfig"));
        assert_eq!(plain[0].size, None);
        let sized = parse_tree(
            format!(
                "100755 blob {id}     123\ta\0120000 blob {id}       4\tl\0040000 tree {id}       -\td\0"
            )
            .as_bytes(),
        );
        assert_eq!(sized[0].size, Some(123));
        assert!(sized[0].is_executable());
        assert_eq!(
            (sized[1].kind, sized[1].size),
            (EntryKind::Symlink, Some(4))
        );
        assert_eq!((sized[2].kind, sized[2].size), (EntryKind::Tree, None));
    }

    #[test]
    fn binary_heuristic_and_object_names() {
        assert!(!is_binary(b""));
        assert!(is_binary(b"a\0b"));
        let mut late = vec![b'a'; BINARY_PROBE_LEN];
        late.push(0);
        assert!(!is_binary(&late));
        let id = ObjectId::ZERO;
        assert_eq!(object_at(&id, Path::new("")), id.to_hex().as_str());
        assert_eq!(
            object_at(&id, Path::new("a/b/")),
            format!("{id}:a/b").as_str()
        );
    }
}
