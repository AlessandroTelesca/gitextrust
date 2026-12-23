#!/bin/sh
# Check the colours, format, lint and test the whole workspace, failing fast. Run before every commit.
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
cargo=$here/cargo.sh
# Hold the build lock from the first stage to the last: another tree building in between would
# make the later stages recompile.
[ -n "${GITEXTRUST_BUILD_LOCK:-}" ] || exec "$cargo" locked "$here/check.sh" "$@"

echo "== colours =="
# Colours live in theme.rs only, so that everything follows the light and the dark theme. A line
# that really needs a literal (image maths, test input) says why after `theme-exempt:`.
colour='Color32::(from_[a-z_]+|[A-Z][A-Z_]*)|(^|[^A-Za-z0-9_])rgb\(|Rgba::|Hsva|hex_color!'
found=$(cd "$here/.." && grep -rnE "$colour" crates/*/src crates/*/examples --include='*.rs' |
    grep -v -e '^crates/gitext-ui/src/theme\.rs:' -e 'theme-exempt:' |
    sed -E 's/Color32::(TRANSPARENT|PLACEHOLDER)//g' |
    grep -E "$colour" || true)
if [ -n "$found" ]; then
    printf '%s\n' "$found" >&2
    echo "check.sh: colours outside crates/gitext-ui/src/theme.rs (add a Palette field)" >&2
    exit 1
fi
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
