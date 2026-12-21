//! The cases of `GetAllChangedFilesOutputParserTest.TestGetStatusChangedFilesFromString`, with
//! the expectations of its `.verified.json` files.

use super::*;
use ChangeStatus::{Added, Deleted, Modified, Unmerged};

/// `(path, staged, unstaged)` of every entry.
fn sides(status: &WorkTreeStatus) -> Vec<(&str, Option<ChangeStatus>, Option<ChangeStatus>)> {
    status
        .entries
        .iter()
        .map(|e| (e.path.to_str().unwrap(), e.staged, e.unstaged))
        .collect()
}

const WARNINGS: &str = "\r\nwarning: LF will be replaced by CRLF in adfs.h.\nThe file will have its original line endings in your working directory.\nwarning: LF will be replaced by CRLF in dir.c.\nThe file will have its original line endings in your working directory.";

const ADFS: &str = "160000 160000 160000 cbca134e29be13b35f21ca4553ba04f796324b1c cbca134e29be13b35f21ca4553ba04f796324b1c";
const SUBM2: &str = "160000 160000 160000 6bd3b036fc5718a51a0d27cde134c7019798c3ce 6bd3b036fc5718a51a0d27cde134c7019798c3ce";

fn parse(s: &str) -> WorkTreeStatus {
    parse_status(s.as_bytes())
}

#[test]
fn status_modified_files() {
    let s = parse(&format!(
        "#Header\x003 unknown info\x001 .M S..U {ADFS} subm1\x001 .M SCM. {SUBM2} subm2\0{WARNINGS}"
    ));
    assert_eq!(
        sides(&s),
        [
            ("subm1", None, Some(Modified)),
            ("subm2", None, Some(Modified))
        ]
    );
    let [a, b] = [0, 1].map(|i| s.entries[i].submodule.unwrap());
    assert!(a.is_dirty() && !a.commit_changed);
    assert!(b.is_dirty() && b.commit_changed);
}

#[test]
fn status_ignored_files() {
    let s = parse(&format!("1 .M N... {ADFS} adfs.h\0? untracked_file\0"));
    assert_eq!(
        sides(&s),
        [
            ("adfs.h", None, Some(Modified)),
            ("untracked_file", None, Some(Added))
        ]
    );
    assert!(s.entries[1].untracked && !s.entries[1].ignored);
}

#[test]
fn status_staged_files() {
    let s = parse(&format!(
        "1 M. N... {ADFS} adfs.h\x001 MM N... {ADFS} adfs.h\0"
    ));
    assert_eq!(
        sides(&s),
        [
            ("adfs.h", Some(Modified), None),
            ("adfs.h", Some(Modified), Some(Modified))
        ]
    );
    // GE's three items.
    assert_eq!(s.staged_files().count(), 2);
    assert_eq!(s.unstaged_files().count(), 1);
}

#[test]
fn status_untracked_files() {
    let s = parse(&format!("1 .M S... {ADFS} subm1\0! ignored_file\0"));
    assert_eq!(
        sides(&s),
        [
            ("subm1", None, Some(Modified)),
            ("ignored_file", None, Some(Added))
        ]
    );
    assert!(s.entries[0].submodule.is_some_and(|m| !m.is_dirty()));
    assert!(s.entries[1].ignored && !s.entries[1].untracked);
}

#[test]
fn status_with_spaces() {
    let s = parse(&format!(
        "#Header\x003 unknown info\x001 .M N... {ADFS}  no trim space0 \x001 .M SCM. {SUBM2}  no trim space1 \0{WARNINGS}"
    ));
    assert_eq!(
        sides(&s),
        [
            (" no trim space0 ", None, Some(Modified)),
            (" no trim space1 ", None, Some(Modified))
        ]
    );
}

#[test]
fn unmerged_entries() {
    const O: &str = "0000000000000000000000000000000000000000";
    const A: &str = "628b3ed138239cbf0cfd993deab272ef606ac34a";
    let one = |xy: &str| {
        let s = parse(&format!(
            "u {xy} N... 100644 100644 100644 100644 {A} {A} {O} dir/f.cs"
        ));
        assert_eq!(s.entries.len(), 1, "{xy}");
        assert!(s.has_conflicts());
        let e = &s.entries[0];
        assert_eq!(e.path, Path::new("dir/f.cs"));
        assert_eq!(e.conflict.unwrap().theirs.id, None);
        (e.conflict.unwrap().kind, e.staged, e.unstaged)
    };
    use ConflictKind::*;
    // both_modified
    assert_eq!(one("UU"), (BothModified, None, Some(Unmerged)));
    // both_added
    assert_eq!(one("AA"), (BothAdded, Some(Added), Some(Added)));
    // both_deleted
    assert_eq!(one("DD"), (BothDeleted, Some(Deleted), Some(Deleted)));
    // added_by_us
    assert_eq!(one("AU"), (AddedByUs, Some(Added), Some(Unmerged)));
    // added_by_them
    assert_eq!(one("UA"), (AddedByThem, Some(Unmerged), Some(Added)));
    // deleted_by_them
    assert_eq!(one("UD"), (DeletedByThem, Some(Unmerged), Some(Deleted)));
    // deleted_by_us
    assert_eq!(one("DU"), (DeletedByUs, Some(Deleted), Some(Unmerged)));
}

#[test]
fn branch_headers_renames_and_garbage() {
    const A: &str = "1111111111111111111111111111111111111111";
    let s = parse(&format!(
        "# branch.oid {A}\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -3\0\
         2 R. N... 100644 100644 100644 {A} {A} R100 new name\0old name\0\
         2 .C N... 100644 100644 100644 {A} {A} C75 copy\0src\0\
         1 broken\0? \0"
    ));
    assert_eq!(s.branch.oid, Some(A.parse().unwrap()));
    assert_eq!(s.branch.head.as_deref(), Some("main"));
    assert_eq!(s.branch.upstream.as_deref(), Some("origin/main"));
    assert_eq!(s.branch.ahead_behind, Some((2, 3)));
    assert_eq!(s.entries.len(), 2);
    assert_eq!(
        s.entries[0].staged,
        Some(ChangeStatus::Renamed { score: 100 })
    );
    assert_eq!(s.entries[0].unstaged, None);
    assert_eq!(
        s.entries[0].paths().collect::<Vec<_>>(),
        [Path::new("old name"), Path::new("new name")]
    );
    assert_eq!(
        s.entries[1].unstaged,
        Some(ChangeStatus::Copied { score: 75 })
    );

    let unborn = parse("# branch.oid (initial)\0# branch.head (detached)\0");
    assert_eq!(unborn, WorkTreeStatus::default());
}
