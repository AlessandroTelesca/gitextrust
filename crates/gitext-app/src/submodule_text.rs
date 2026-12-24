//! What the diff views show for a submodule instead of the two "Subproject commit" lines: the
//! commit before and after, how they are related and the commits between them (GE's
//! `SubmoduleResources.GetSubmoduleStatusText`). GE lists the files that differ; here the
//! commits are listed.

use std::path::Path;

use gitext_git::{
    FileDiff, GitRunner, LineKind, ObjectId, SubmoduleCommit, SubmoduleDetails, SubmoduleRelation,
    submodule_change, submodule_details,
};
use gitext_ui::diff_view::{DiffBuilder, DiffDocument};

use crate::fmt;

/// The two commits of a submodule's patch and whether its work tree has changes; `None` if the
/// patch is not of one.
fn ends(diff: &FileDiff) -> Option<(Option<ObjectId>, Option<ObjectId>, bool)> {
    let (mut old, mut new, mut dirty) = (None, None, false);
    // A combined diff (a conflict) keeps git's text.
    if diff.files.iter().any(|f| f.is_combined) {
        return None;
    }
    for file in diff.files.iter().filter(|f| f.is_submodule()) {
        for line in file.hunks.iter().flat_map(|h| &h.lines) {
            let side = match line.kind {
                LineKind::Removed => &mut old,
                LineKind::Added => &mut new,
                _ => continue,
            };
            let id = line.text.trim_end().strip_prefix("Subproject commit ")?;
            let id = match id.strip_suffix("-dirty") {
                Some(id) => {
                    dirty = true;
                    id
                }
                None => id,
            };
            *side = ObjectId::from_hex(id.as_bytes()).filter(|id| !id.is_zero());
        }
    }
    (old.is_some() || new.is_some()).then_some((old, new, dirty))
}

fn relation_name(relation: SubmoduleRelation) -> &'static str {
    match relation {
        SubmoduleRelation::NewSubmodule => "New submodule",
        SubmoduleRelation::Removed => "Removed submodule",
        SubmoduleRelation::SameCommit => "Same commit",
        SubmoduleRelation::FastForward => "Fast Forward",
        SubmoduleRelation::Rewind => "Rewind",
        SubmoduleRelation::NewerTime => "Newer commit time",
        SubmoduleRelation::OlderTime => "Older commit time",
        SubmoduleRelation::Modified => "Modified",
    }
}

fn commit_lines(out: &mut Vec<String>, commit: Option<&SubmoduleCommit>, now: i64) {
    match commit {
        Some(commit) => {
            let date = fmt::relative_and_full(now, commit.time);
            out.push(format!("\t\t\t{date}  {}", commit.author));
            out.push(format!("\t\t{}", commit.subject));
        }
        None => out.push("\t\t(this commit is not in the submodule)".to_owned()),
    }
}

/// The lines of the view.
fn lines(details: &SubmoduleDetails, now: i64) -> Vec<String> {
    let change = &details.change;
    let dirty = if change.dirty { " (dirty)" } else { "" };
    let mut out = vec![format!("Submodule {}", change.path.display())];
    if let Some(old) = change.old
        && change.old != change.new
    {
        out.push(String::new());
        out.push(format!("From:\t{old}"));
        commit_lines(&mut out, change.old_commit.as_ref(), now);
    }
    if let Some(new) = change.new {
        out.push(String::new());
        let caption = if change.old == change.new {
            "Commit:"
        } else {
            "To:  "
        };
        out.push(format!("{caption}\t{new}{dirty}"));
        commit_lines(&mut out, change.new_commit.as_ref(), now);
    }
    out.push(String::new());
    let dirty = if change.dirty { " Dirty" } else { "" };
    out.push(format!("Type: {}{dirty}", relation_name(change.relation)));
    if let (Some(added), Some(removed)) = (change.added, change.removed)
        && (added, removed) != (0, 0)
    {
        out.push(String::new());
        out.push(format!("Commits: {added} added, {removed} removed"));
    }
    if !details.commits.is_empty() {
        out.push(String::new());
        for (added, commit) in &details.commits {
            let mark = if *added { '>' } else { '<' };
            out.push(format!(
                "  {mark} {}  {}",
                commit.id.short(8),
                commit.subject
            ));
        }
        if details.more {
            out.push("  …".to_owned());
        }
    }
    if let Some(status) = &details.status
        && !status.trim().is_empty()
    {
        out.push(String::new());
        out.push("Status:".to_owned());
        out.extend(status.lines().map(str::to_owned));
    }
    out
}

fn document_of(details: &SubmoduleDetails) -> DiffDocument {
    let mut builder = DiffBuilder::default();
    for line in lines(details, fmt::now_unix()) {
        builder.info(line);
    }
    builder.build()
}

/// The view of the submodule at `path` whose patch is `diff`; `None` if it is not a
/// submodule's, so the patch itself is shown. git has no patch for a submodule that only has
/// new files: its state is then read for `unstaged`.
pub(crate) fn document(
    runner: &GitRunner,
    path: &Path,
    diff: &FileDiff,
    unstaged: bool,
) -> Option<DiffDocument> {
    let (old, new, dirty) = match ends(diff) {
        Some(ends) => ends,
        None if unstaged && diff.files.is_empty() => {
            if !runner.cwd().join(path).join(".git").exists() {
                return None;
            }
            let change = submodule_change(runner, path, false).ok()??;
            (change.old, change.new, change.dirty)
        }
        None => return None,
    };
    submodule_details(runner, path, old, new, dirty)
        .ok()
        .map(|details| document_of(&details))
}
