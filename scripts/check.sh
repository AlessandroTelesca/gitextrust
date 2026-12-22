#!/bin/sh
# Format, lint and test the whole workspace, failing fast. Run before every commit.
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
cargo=$here/cargo.sh

echo "== fmt =="
"$cargo" fmt --all --check
echo "== clippy =="
"$cargo" clippy --workspace --all-targets -- -D warnings
echo "== clipboard =="
# Without eframe's `clipboard` feature, copied text stays inside the app; no UI test can see that,
# because kittest has no system clipboard. These fail when the backends are not linked.
for crate in arboard smithay-clipboard; do
    "$cargo" tree --locked -p gitext-app -e normal -i "$crate" >/dev/null
done
echo "== test =="
"$cargo" test --workspace
echo "== check.sh: all stages passed =="
