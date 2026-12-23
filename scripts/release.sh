#!/bin/sh
# Build the portable release binary (glibc 2.28 floor via zig) and verify it.
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
target=x86_64-unknown-linux-gnu
# Hold the build lock until the binary is copied: every tree writes the same path in a shared
# target directory.
[ -n "${GITEXTRUST_BUILD_LOCK:-}" ] || exec "$here/cargo.sh" locked "$here/release.sh" "$@"

"$here/cargo.sh" zigbuild --release --target "$target.2.28" -p gitext-app

target_dir=$("$here/cargo.sh" target-dir)
[ -n "$target_dir" ] || { echo "$0: cannot find the cargo target directory" >&2; exit 1; }
bin=$target_dir/$target/release/gitextrust
root=$(dirname -- "$here")
# A target directory outside this tree is shared: keep our own copy of the result.
if [ "$target_dir" != "$root/target" ]; then
    mkdir -p "$root/target/dist"
    cp -- "$bin" "$root/target/dist/gitextrust"
    bin=$root/target/dist/gitextrust
fi
echo "binary: $bin"
ls -l "$bin"
python3 -I "$here/elf_needed.py" --max-glibc 2.28 "$bin"
