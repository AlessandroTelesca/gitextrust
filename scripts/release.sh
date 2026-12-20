#!/bin/sh
# Build the portable release binary (glibc 2.28 floor via zig) and verify it.
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
target=x86_64-unknown-linux-gnu

"$here/cargo.sh" zigbuild --release --target "$target.2.28" -p gitext-app

bin=${CARGO_TARGET_DIR:-/home/claude/work/gitextrust-target}/$target/release/gitextrust
echo "binary: $bin"
ls -l "$bin"
python3 -I "$here/elf_needed.py" --max-glibc 2.28 "$bin"
