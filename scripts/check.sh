#!/bin/sh
# Format, lint and test the whole workspace, failing fast. Run before every commit.
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
cargo=$here/cargo.sh

echo "== fmt =="
"$cargo" fmt --all --check
echo "== clippy =="
"$cargo" clippy --workspace --all-targets -- -D warnings
echo "== test =="
"$cargo" test --workspace
echo "== check.sh: all stages passed =="
