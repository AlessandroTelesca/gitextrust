#!/bin/sh
# Remove /home/claude/work/gitextrust-wt/<name> and delete its branch.
# Refuses (and keeps the branch) when the branch is not merged into main or the worktree is dirty.
#
#   scripts/remove-worktree.sh <name>
set -eu
[ $# -eq 1 ] || { echo "usage: $0 <name>" >&2; exit 2; }
name=$1
case "$name" in
    ''|-*|*/*|*..*) echo "invalid worktree name: $name" >&2; exit 2 ;;
esac

common=$(git -C "$(dirname -- "$0")" rev-parse --path-format=absolute --git-common-dir)
main=$(dirname -- "$common")
dest=${GITEXTRUST_WT_DIR:-/home/claude/work/gitextrust-wt}/$name

# Check merged first so an unmerged branch leaves everything in place.
if ! git -C "$main" merge-base --is-ancestor "$name" main; then
    echo "refusing: branch '$name' is not merged into main" >&2
    exit 1
fi
# No --force: git refuses to remove a dirty worktree.
git -C "$main" worktree remove "$dest"
git -C "$main" branch -d "$name"
echo "removed $dest and branch $name"
