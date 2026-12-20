#!/bin/sh
# Create /home/claude/work/gitextrust-wt/<name> on a new branch <name> cut from main,
# sparse-checked-out WITHOUT reference/ (the C# tree; read it in /home/claude/work/gitextensions).
#
#   scripts/new-worktree.sh <name>
set -eu
[ $# -eq 1 ] || { echo "usage: $0 <name>" >&2; exit 2; }
name=$1
case "$name" in
    ''|-*|*/*|*..*) echo "invalid worktree name: $name" >&2; exit 2 ;;
esac

# Resolve the main checkout, whichever worktree this script runs from.
common=$(git -C "$(dirname -- "$0")" rev-parse --path-format=absolute --git-common-dir)
main=$(dirname -- "$common")
dest=${GITEXTRUST_WT_DIR:-/home/claude/work/gitextrust-wt}/$name

[ ! -e "$dest" ] || { echo "already exists: $dest" >&2; exit 1; }

# Sparse-checkout settings must be per worktree, never touch the main checkout.
git -C "$main" config extensions.worktreeConfig true

mkdir -p "$(dirname -- "$dest")"
git -C "$main" worktree add --no-checkout -b "$name" "$dest" main
git -C "$dest" sparse-checkout set --no-cone '/*' '!/reference/'
git -C "$dest" checkout

echo "$dest"
