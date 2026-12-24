//! The paths of the app once more, against SHA-256 repositories: the fixtures of the tests named
//! here make one (`SHA256` of the parent module), the tests themselves are unchanged.

use super::*;

/// Makes the repositories of this test SHA-256 ones, until dropped.
struct Sha256;

impl Sha256 {
    fn on() -> Sha256 {
        SHA256.set(true);
        Sha256
    }
}

impl Drop for Sha256 {
    fn drop(&mut self) {
        SHA256.set(false);
    }
}

macro_rules! on_sha256 {
    ($($name:ident: $test:path,)+) => { $(
        #[test]
        fn $name() {
            let _format = Sha256::on();
            $test();
        }
    )+ };
}

#[test]
fn ids_are_64_digits_and_a_root_commit_is_compared_with_its_empty_tree() {
    let _format = Sha256::on();
    let mut r = Repo::new();
    std::fs::write(r.path().join("a"), "one\n").unwrap();
    r.git(&["add", "a"]);
    let root = r.commit("first");
    assert_eq!(root.hex_len(), 64);
    let info = discover(r.path()).unwrap();
    assert_eq!(info.object_format, ObjectFormat::Sha256);
    assert_eq!(
        ObjectFormat::Sha256.empty_tree().to_hex(),
        r.git(&["hash-object", "-t", "tree", "/dev/null"])
    );
    let cache = CommandCache::default();
    let base = DiffSpec::new(root)
        .resolve_base(&info.runner(), &cache)
        .unwrap();
    assert_eq!(base, ObjectFormat::Sha256.empty_tree());
    let files = changed_files(&info.runner(), &cache, &DiffSpec::new(root)).unwrap();
    assert_eq!(files.len(), 1);
}

on_sha256! {
    log_and_head: super::linear_history_newest_first_with_head_and_branch,
    log_of_a_merge: super::merge_has_two_parents_and_branch_refs,
    refs: super::tags_lightweight_annotated_and_remote_branches,
    diff_files: super::changed_files_of_a_commit_and_of_the_root,
    diff_patches: super::patches_of_every_kind_of_change,
    blame: super::blame_follows_renames_and_shows_uncommitted_lines,
    file_history: super::file_history_follows_renames,
    history_of_a_file: history::a_merge_of_changes_on_both_sides_joins_two_lines,
    tree: super::tree_listing_and_file_contents,
    status: staging::status_of_a_real_work_tree,
    staging_hunks: staging::a_hunk_stages_and_unstages_alone,
    staging_lines: staging::single_lines_and_a_mixed_selection_across_two_hunks,
    staging_unborn: staging::unborn_branch_stage_and_unstage,
    staging_conflicts: staging::conflicts_show_and_stage_as_resolved,
    staging_submodules: staging::submodule_state_and_staging,
    commit: commit::commit_on_an_unborn_branch_and_on_top_of_it,
    merge_conflict: merge::a_conflict_is_resolved_and_continued,
    merge_abort: merge::abort_brings_the_autostash_back,
    conflicts: conflicts::every_kind_is_resolved,
    rebase_list: rebase::the_todo_list_is_read_without_changing_anything,
    rebase_edited: rebase::an_edited_list_reorders_drops_and_rewords,
    cherry_pick: pick::conflict_skip_and_abort,
    revert: pick::revert_one_and_several,
    patches: patches::mail_patches_are_committed,
    stash: stash::saving_listing_applying_popping_and_dropping,
    stash_content: stash::untracked_files_and_the_content_of_a_stash,
    reflog: reflog::entries_are_those_of_git_reflog,
    worktrees: worktrees::adding_and_listing,
    worktrees_of_a_bare_repository: worktrees::a_bare_repository_has_an_entry_without_files,
    pull_rebase: remote::pull_rebase_replays_local_commits,
    push_with_lease: remote::rejected_push_and_force_with_lease,
    push_several: remote::several_branches_at_once_change_only_those,
    push_stale_lease: remote::a_stale_lease_is_refused,
}
