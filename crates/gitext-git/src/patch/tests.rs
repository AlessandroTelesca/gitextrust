use super::*;

const BIG: &[u8] = include_bytes!("../../testdata/big.patch");
const BIG_BIN: &[u8] = include_bytes!("../../testdata/bigBin-excerpt.patch");
const REBASE: &[u8] = include_bytes!("../../testdata/rebase.diff");
const SAMPLE: &[u8] = include_bytes!("../../testdata/sample.diff");

fn one(patch: &str) -> FilePatch {
    let mut files = parse_patch(patch.as_bytes());
    assert_eq!(files.len(), 1, "{patch}");
    files.remove(0)
}

fn p(s: &str) -> Option<PathBuf> {
    Some(PathBuf::from(s))
}

/// `(kind, old, new, text)` of every line of a hunk.
fn lines(hunk: &Hunk) -> Vec<(LineKind, u32, u32, &str)> {
    hunk.lines
        .iter()
        .map(|l| {
            (
                l.kind,
                l.old_lineno.unwrap_or(0),
                l.new_lineno.unwrap_or(0),
                l.text.as_str(),
            )
        })
        .collect()
}

use LineKind::{Added, Context, NoNewlineMarker as NoNl, Removed};

const MARKER: &str = "\\ No newline at end of file";

#[test]
fn modified_file_with_two_hunks_and_section_headers() {
    let f = one("diff --git a/src/x.rs b/src/x.rs\n\
         index 1111111..2222222 100644\n\
         --- a/src/x.rs\n\
         +++ b/src/x.rs\n\
         @@ -1,3 +1,4 @@\n one\n+new\n two\n three\n\
         @@ -10,3 +11,2 @@ fn main() {\n a\n-b\n c\n");
    assert_eq!(f.old_path, p("src/x.rs"));
    assert_eq!(f.new_path, p("src/x.rs"));
    assert_eq!((f.old_mode, f.new_mode), (Some(0o100644), Some(0o100644)));
    assert_eq!(f.header.len(), 4);
    assert!(!f.is_binary && !f.mode_changed());
    let [h1, h2] = &f.hunks[..] else {
        panic!("two hunks")
    };
    assert_eq!(
        (h1.old_start, h1.old_len, h1.new_start, h1.new_len),
        (1, 3, 1, 4)
    );
    assert_eq!(h1.section_header, "");
    assert_eq!(
        lines(h1),
        [
            (Context, 1, 1, "one"),
            (Added, 0, 2, "new"),
            (Context, 2, 3, "two"),
            (Context, 3, 4, "three"),
        ]
    );
    assert_eq!(h2.section_header, "fn main() {");
    assert_eq!(
        lines(h2),
        [
            (Context, 10, 11, "a"),
            (Removed, 11, 0, "b"),
            (Context, 12, 12, "c"),
        ]
    );
}

#[test]
fn added_deleted_and_empty_files() {
    let added = one(
        "diff --git a/n b/n\nnew file mode 100755\nindex 0000000..1111111\n\
         --- /dev/null\n+++ b/n\n@@ -0,0 +1 @@\n+hi\n",
    );
    assert_eq!(
        (added.old_path.clone(), added.new_path.clone()),
        (None, p("n"))
    );
    assert_eq!((added.old_mode, added.new_mode), (None, Some(0o100755)));
    assert_eq!(lines(&added.hunks[0]), [(Added, 0, 1, "hi")]);

    let deleted = one(
        "diff --git a/n b/n\ndeleted file mode 100644\nindex 1111111..0000000\n\
         --- a/n\n+++ /dev/null\n@@ -1 +0,0 @@\n-bye\n",
    );
    assert_eq!(
        (deleted.old_path.clone(), deleted.new_path.clone()),
        (p("n"), None)
    );
    assert_eq!(deleted.path(), Some(Path::new("n")));
    assert_eq!(lines(&deleted.hunks[0]), [(Removed, 1, 0, "bye")]);

    let empty = one("diff --git a/e b/e\nnew file mode 100644\nindex 0000000..e69de29\n");
    assert_eq!(
        (empty.old_path.clone(), empty.new_path.clone()),
        (None, p("e"))
    );
    assert!(empty.hunks.is_empty() && !empty.is_binary);
}

#[test]
fn renames_copies_and_mode_changes() {
    let pure = one("diff --git a/old name b/new name\nsimilarity index 100%\n\
         rename from old name\nrename to new name\n");
    assert_eq!(
        (pure.old_path.clone(), pure.new_path.clone()),
        (p("old name"), p("new name"))
    );
    assert_eq!(pure.similarity, Some(100));
    assert!(pure.hunks.is_empty() && !pure.is_copy);

    let changed = one(
        "diff --git a/a b/b\nsimilarity index 80%\nrename from a\nrename to b\n\
         index 1111111..2222222 100644\n--- a/a\n+++ b/b\n@@ -1 +1 @@\n-x\n+y\n",
    );
    assert_eq!(
        (changed.old_path.clone(), changed.new_path.clone()),
        (p("a"), p("b"))
    );
    assert_eq!(changed.similarity, Some(80));
    assert_eq!(changed.hunks.len(), 1);

    let copy = one("diff --git a/a b/c\nsimilarity index 100%\ncopy from a\ncopy to c\n");
    assert!(copy.is_copy);
    assert_eq!((copy.old_path, copy.new_path), (p("a"), p("c")));

    let mode = one("diff --git a/run me.sh b/run me.sh\nold mode 100644\nnew mode 100755\n");
    assert!(mode.mode_changed());
    assert_eq!(
        (mode.old_path, mode.new_path),
        (p("run me.sh"), p("run me.sh"))
    );
}

#[test]
fn binary_files() {
    let changed = one(
        "diff --git a/i mg.png b/i mg.png\nindex 1111111..2222222 100644\n\
         Binary files a/i mg.png and b/i mg.png differ\n",
    );
    assert!(changed.is_binary && changed.hunks.is_empty());
    assert_eq!(changed.new_path, p("i mg.png"));
    assert_eq!(changed.header.len(), 3);

    let added = one(
        "diff --git a/b b/b\nnew file mode 100644\nindex 0000000..2222222\n\
         Binary files /dev/null and b/b differ\n",
    );
    assert!(added.is_binary);
    assert_eq!((added.old_path, added.new_path), (None, p("b")));

    let deleted = one("diff --git a/syscolor 3 gray.7z b/syscolor 3 gray.7z\n\
         deleted file mode 100644\nindex 33b006c1..00000000\n\
         Binary files a/syscolor 3 gray.7z and /dev/null differ\n");
    assert!(deleted.is_binary);
    assert_eq!(
        (deleted.old_path, deleted.new_path),
        (p("syscolor 3 gray.7z"), None)
    );
}

#[test]
fn no_newline_at_end_of_file_on_old_new_and_both_sides() {
    let head = "diff --git a/f b/f\n--- a/f\n+++ b/f\n";
    let old = one(&format!("{head}@@ -1 +1 @@\n-a\n{MARKER}\n+a\n"));
    assert_eq!(
        lines(&old.hunks[0]),
        [
            (Removed, 1, 0, "a"),
            (NoNl, 0, 0, MARKER),
            (Added, 0, 1, "a"),
        ]
    );
    let new = one(&format!("{head}@@ -1 +1 @@\n-a\n+a\n{MARKER}\n"));
    assert_eq!(
        lines(&new.hunks[0]),
        [
            (Removed, 1, 0, "a"),
            (Added, 0, 1, "a"),
            (NoNl, 0, 0, MARKER),
        ]
    );
    let both = one(&format!("{head}@@ -1 +1 @@\n-a\n{MARKER}\n+b\n{MARKER}\n"));
    assert_eq!(
        both.hunks[0]
            .lines
            .iter()
            .map(|l| l.kind)
            .collect::<Vec<_>>(),
        [Removed, NoNl, Added, NoNl]
    );
    // On an unchanged last line it follows the context line.
    let context = one(&format!("{head}@@ -1,2 +1,2 @@\n-x\n+y\n z\n{MARKER}\n"));
    assert_eq!(context.hunks[0].lines.last().unwrap().kind, NoNl);
}

#[test]
fn carriage_returns_are_part_of_the_line() {
    let f = one("diff --git a/w b/w\n--- a/w\n+++ b/w\n@@ -1,2 +1,2 @@\n same\r\n-a\r\n+a\n");
    assert_eq!(
        lines(&f.hunks[0]),
        [
            (Context, 1, 1, "same\r"),
            (Removed, 2, 0, "a\r"),
            (Added, 0, 2, "a"),
        ]
    );
}

#[test]
fn quoted_unicode_and_space_paths() {
    let quoted = one("diff --git \"a/d\\303\\244 x\" \"b/d\\303\\244 x\"\n\
         old mode 100644\nnew mode 100755\n");
    assert_eq!(quoted.new_path, p("dä x"));
    let renamed = one(
        "diff --git a/f one.txt \"b/f\\ttwo\"\nsimilarity index 90%\n\
         rename from f one.txt\nrename to \"f\\ttwo\"\n--- a/f one.txt\t\n+++ \"b/f\\ttwo\"\n\
         @@ -1 +1 @@\n-1\n+2\n",
    );
    assert_eq!(
        (renamed.old_path, renamed.new_path),
        (p("f one.txt"), p("f\ttwo"))
    );
    let tabbed = one(
        "diff --git a/é a b.txt b/é a b.txt\n--- a/é a b.txt\t\n+++ b/é a b.txt\t\n\
         @@ -1 +1 @@\n-1\n+2\n",
    );
    assert_eq!(tabbed.new_path, p("é a b.txt"));
}

#[test]
fn content_that_looks_like_headers_and_mail_trailers() {
    let f = one("diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,2 +1,2 @@\n\
         --- not a header\n-diff --git a/x b/x\n+++ nor this\n+@@ -1 +1 @@\n-- \n2.30.0\n");
    assert_eq!(f.hunks.len(), 1);
    assert_eq!(
        lines(&f.hunks[0]),
        [
            (Removed, 1, 0, "-- not a header"),
            (Removed, 2, 0, "diff --git a/x b/x"),
            (Added, 0, 1, "++ nor this"),
            (Added, 0, 2, "@@ -1 +1 @@"),
        ]
    );
}

#[test]
fn blank_context_without_space_and_damaged_input_do_not_panic() {
    let f = one("diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,3 +1,3 @@\n a\n\n-b\n+c\n");
    assert_eq!(f.hunks[0].lines[1].text, "");
    assert_eq!(f.hunks[0].lines[1].kind, Context);
    for bad in [
        "",
        "\n\n",
        "diff --git ",
        "diff --git x",
        "diff --git \"a",
        "diff --git a/f b/f\n@@ garbage",
        "diff --git a/f b/f\n@@ -1,9 +1,9 @@\n a\n",
        "diff --git a/f b/f\n@@ -4294967295,2 +4294967295,2 @@\n a\n b\n",
        "diff --cc \n@@@",
        "diff --cc f\n@@@ garbage",
        "diff --cc f\n@@@ -1 +1 @@@\n",
        "diff --cc f\n@@@@ -1 -1 -4294967295,2 +4294967295,2 @@@@\n   a\n   b\n",
    ] {
        let _ = parse_patch(bad.as_bytes());
    }
}

/// Ports `TestCombinedDiff`.
#[test]
fn combined_diffs_are_recognised_and_parsed() {
    let files = parse_patch(
        b"diff --cc GitCommands/Patches/PatchProcessor.cs\n\
          index ec3da25f4,5acc3b45b..000000000\n\
          --- a/GitCommands/Patches/PatchProcessor.cs\n\
          +++ b/GitCommands/Patches/PatchProcessor.cs\n\
          diff --combined UnitTests/GitCommandsTests/Patches/PatchProcessorTest.cs\n\
          index cdf8bebba,55ff37bb9..000000000\n\
          @@@ -1,1 -1,1 +1,1 @@@\n\
          - a\n -b\n++c\n",
    );
    assert_eq!(files.len(), 2);
    assert!(files.iter().all(|f| f.is_combined));
    assert!(files[0].hunks.is_empty());
    assert_eq!(
        files[0].new_path,
        p("GitCommands/Patches/PatchProcessor.cs")
    );
    assert_eq!(files[1].header.len(), 2);
    let hunk = &files[1].hunks[0];
    assert_eq!(hunk.parents, [(1, 1), (1, 1)]);
    let lines: Vec<_> = hunk
        .lines
        .iter()
        .map(|l| (l.kind, l.text.as_str(), l.old_lineno, l.new_lineno))
        .collect();
    assert_eq!(
        lines,
        [
            (Removed, "- a", None, None),
            (Removed, " -b", None, None),
            (Added, "++c", None, Some(1)),
        ]
    );
}

#[test]
fn a_conflict_is_parsed_with_its_markers_and_more_than_one_hunk() {
    let f = one("diff --cc f\nindex 1,2..0\n--- a/f\n+++ b/f\n\
         @@@ -1,2 -1,2 +1,4 @@@ fn main()\n\
         ++<<<<<<< HEAD\n +ours\n++=======\n+ theirs\n  both\n\
         @@@ -9 -9,0 +11 @@@\n- gone\n  \n\\ No newline at end of file\n\
         * Unmerged path g\n");
    assert_eq!(f.hunks.len(), 2);
    assert_eq!(f.hunks[0].section_header, "fn main()");
    assert_eq!((f.hunks[0].new_start, f.hunks[0].new_len), (1, 4));
    let kinds: Vec<_> = f.hunks[0].lines.iter().map(|l| l.kind).collect();
    assert_eq!(kinds, [Added, Added, Added, Added, Context]);
    assert_eq!(f.hunks[0].lines[4].new_lineno, Some(5));
    assert_eq!(f.hunks[1].parents, [(9, 1), (9, 0)]);
    let kinds: Vec<_> = f.hunks[1].lines.iter().map(|l| l.kind).collect();
    assert_eq!(kinds, [Removed, Context, NoNl]);
}

/// An octopus merge has three parents and more.
#[test]
fn a_combined_diff_of_three_parents_has_three_columns() {
    let f = one("diff --combined f\n@@@@ -1 -1 -1 +1 @@@@\n-  a\n+++b\n");
    assert_eq!(f.hunks[0].parents, [(1, 1), (1, 1), (1, 1)]);
    assert_eq!(f.hunks[0].lines[0].kind, Removed);
    assert_eq!(f.hunks[0].lines[1].text, "+++b");
}

/// Ports `TestCorrectlyLoadPatch` and `TestCorrectlyLoadReversePatch`.
#[test]
fn small_patch_both_directions() {
    let body = "@@ -1,2 +1,2 @@\n iiiiii\n-ąśdkjaldskjlaksd\n+changed again€\n";
    for (header, a, b) in [
        (
            "diff --git b/thisisatesta.txt a/thisisatestb.txt",
            "a/thisisatesta.txt",
            "b/thisisatestb.txt",
        ),
        (
            "diff --git a/thisisatestb.txt b/thisisatesta.txt",
            "b/thisisatestb.txt",
            "a/thisisatesta.txt",
        ),
    ] {
        let text = format!("{header}\nindex 5e4dce2..5eb1e6f 100644\n--- {a}\n+++ {b}\n{body}");
        let f = one(&text);
        assert_eq!(f.header[0], header);
        assert_eq!(f.header[1], "index 5e4dce2..5eb1e6f 100644");
        assert_eq!(f.old_path, p(&a[2..]));
        assert_eq!(f.new_path, p(&b[2..]));
        assert_eq!(f.hunks[0].lines[2].text, "changed again€");
    }
}

/// Ports `ColorPrefixDiff` (without the colours): any one-component prefix is removed.
#[test]
fn custom_prefixes() {
    for (src, dst) in [("before:/", "after:/"), ("a:./", "b:./"), ("./", "./")] {
        let f = one(&format!(
            "diff --git {src}GitCommands/x.cs {dst}GitCommands/x.cs\nindex 70b40..c1e6c 100644\n\
             --- {src}GitCommands/x.cs\n+++ {dst}GitCommands/x.cs\n@@ -1 +1 @@\n-a\n+b\n"
        ));
        assert_eq!(f.old_path, p("GitCommands/x.cs"));
        assert_eq!(f.new_path, p("GitCommands/x.cs"));
    }
}

/// Ports `CreatePatchFromString_with_spaces`.
#[test]
fn submodule_patch_with_spaces() {
    let f = one(
        "diff --git a/sub modules/test submodule b/sub modules/test submodule\n\
         --- a/sub modules/test submodule\t\n+++ b/sub modules/test submodule\t\n\
         @@ -1 +1 @@\n\
         -Subproject commit 4c54fbefd8032acb59aa33ade3fb4bdff32bdde7\n\
         +Subproject commit 4c54fbefd8032acb59aa33ade3fb4bdff32bdde7-dirty",
    );
    assert_eq!(f.old_path, p("sub modules/test submodule"));
    assert_eq!(f.new_path, p("sub modules/test submodule"));
    assert!(f.hunks[0].lines[1].text.ends_with("-dirty"));
}

/// Ports `TestCorrectlyLoadsTheRightNumberOfDiffsInAPatchFile`, `...TheRightFileNames...`,
/// `...OneNewFile`, `...OneDeleteFile` and `...ChangeFiles`.
#[test]
fn big_patch() {
    let files = parse_patch(BIG);
    assert_eq!(files.len(), 17);
    let old_names: std::collections::HashSet<_> = files
        .iter()
        .map(|f| f.old_path.as_ref().or(f.new_path.as_ref()))
        .collect();
    let new_names: std::collections::HashSet<_> = files.iter().map(FilePatch::path).collect();
    assert_eq!((old_names.len(), new_names.len()), (17, 17));
    let new = files.iter().filter(|f| f.old_path.is_none()).count();
    let deleted = files.iter().filter(|f| f.new_path.is_none()).count();
    assert_eq!((new, deleted, files.len() - new - deleted), (1, 1, 15));
    // Every hunk holds exactly the lines its header announces.
    for h in files.iter().flat_map(|f| &f.hunks) {
        let old = h.lines.iter().filter(|l| l.old_lineno.is_some()).count();
        let new = h.lines.iter().filter(|l| l.new_lineno.is_some()).count();
        assert_eq!((old as u32, new as u32), (h.old_len, h.new_len));
    }
}

/// `TestCorrectlyLoadsBinaryPatch`, on the first entries of `bigBin.patch`.
#[test]
fn binary_patch_data() {
    let files = parse_patch(BIG_BIN);
    assert_eq!(files.len(), 3);
    assert!(files.iter().all(|f| f.is_binary && f.hunks.is_empty()));
}

/// Ports `TestCorrectlyLoadsRebaseDiff`.
#[test]
fn rebase_diff() {
    let files = parse_patch(REBASE);
    assert_eq!(files.len(), 13);
    assert!(files.iter().any(|f| f.is_combined));
}

/// Ports `DiffLineNumAnalyzerTests.CanGetHeaders`, `CanGetContextLines`, `CanGetMinusLines` and
/// `CanGetPlusLines`. The numbers are 1-based lines of the patch text.
#[test]
fn line_numbers_of_the_sample_diff() {
    // The file starts with a byte order mark.
    let file = parse_patch(SAMPLE.strip_prefix(b"\xef\xbb\xbf").unwrap()).remove(0);
    // Map "line of the patch" to the parsed line; `None` for hunk headers.
    let mut at = std::collections::HashMap::new();
    let mut n = file.header.len();
    let mut headers = Vec::new();
    for hunk in &file.hunks {
        n += 1;
        headers.push(n);
        for line in &hunk.lines {
            n += 1;
            at.insert(n, line);
        }
    }
    assert_eq!(headers, [5, 17]);
    let check = |n: usize, kind: LineKind, old: Option<u32>, new: Option<u32>| {
        let l = at[&n];
        assert_eq!(
            (l.kind, l.old_lineno, l.new_lineno),
            (kind, old, new),
            "line {n}"
        );
    };
    check(6, Context, Some(9), Some(9));
    check(14, Context, Some(15), Some(16));
    check(18, Context, Some(33), Some(34));
    check(25, Context, Some(39), Some(40));
    check(9, Removed, Some(12), None);
    check(21, Removed, Some(36), None);
    check(12, Added, None, Some(14));
    check(13, Added, None, Some(15));
    check(22, Added, None, Some(37));
}
