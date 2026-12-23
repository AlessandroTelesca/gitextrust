#!/bin/sh
# Regression test for scripts/cargo.sh with a target directory shared between worktrees: no build or
# test may use workspace crates compiled from another tree. It runs the script on a tiny scratch
# workspace with two worktrees (A: main, B: branch) and takes well under a minute.
# Not part of check.sh: run it after changing cargo.sh.
#
#   scripts/test-shared-target.sh [CARGO_SH]     CARGO_SH: the script to test (default: cargo.sh)
set -u
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
script=${1:-$here/cargo.sh}
[ -f "$script" ] || { echo "$0: no such script: $script" >&2; exit 2; }
work=$here/../.tl-scratch/shared-target-test
rm -rf -- "$work"
mkdir -p "$work" || exit 2
work=$(CDPATH= cd -- "$work" && pwd)
unset CARGO_TARGET_DIR CARGO_BUILD_TARGET_DIR GITEXTRUST_BUILD_LOCK
A=$work/main B=$work/b shared=$work/gitextrust-target
failures=0

mkdir -p "$A/crates/gitext-ui/src" "$A/crates/gitext-app/src" "$A/crates/gitext-app/tests" "$A/scripts" "$shared"
cp -- "$script" "$A/scripts/cargo.sh"
chmod +x "$A/scripts/cargo.sh"
printf '[workspace]\nresolver = "3"\nmembers = ["crates/*"]\n' > "$A/Cargo.toml"
printf '/target/\n' > "$A/.gitignore"
printf '[package]\nname = "gitext-ui"\nversion = "0.1.0"\nedition = "2024"\n' > "$A/crates/gitext-ui/Cargo.toml"
printf '[package]\nname = "gitext-app"\nversion = "0.1.0"\nedition = "2024"\n[dependencies]\ngitext-ui = { path = "../gitext-ui" }\n' > "$A/crates/gitext-app/Cargo.toml"
printf 'pub enum Icon {\n    Open,\n}\npub fn answer() -> u32 {\n    42\n}\n' > "$A/crates/gitext-ui/src/lib.rs"
printf 'pub fn icon() -> gitext_ui::Icon {\n    gitext_ui::Icon::Open\n}\n' > "$A/crates/gitext-app/src/lib.rs"
# Two test binaries, run in this order; the first gives another build time to start.
printf '#[test]\nfn slow() {\n    std::thread::sleep(std::time::Duration::from_secs(4));\n}\n' > "$A/crates/gitext-app/tests/a_slow.rs"
printf '#[test]\nfn answer() {\n    println!("ran from {}", env!("CARGO_MANIFEST_DIR"));\n    assert_eq!(gitext_ui::answer(), 42);\n}\n' > "$A/crates/gitext-app/tests/b_answer.rs"
g() { git -c user.name=test -c user.email=test@localhost -c commit.gpgsign=false "$@"; }
g -C "$A" init -q -b main && g -C "$A" add -A && g -C "$A" commit -qm base || exit 2

a() { "$A/scripts/cargo.sh" "$@" >"$work/a.log" 2>&1; }
b() { "$B/scripts/cargo.sh" "$@" >"$work/b.log" 2>&1; }
# expect NAME pass|fail COMMAND...   (COMMAND failing is what `fail` asks for)
expect() {
    name=$1 want=$2
    shift 2
    if "$@"; then got=pass; else got=fail; fi
    if [ "$got" = "$want" ]; then
        echo "ok    $name"
    else
        echo "WRONG $name: expected to $want, did $got"
        failures=$((failures + 1))
    fi
}
# A fresh worktree B with one sed edit.
new_b() {
    [ ! -d "$B" ] || g -C "$A" worktree remove --force "$B"
    g -C "$A" worktree add -q --detach "$B" main || exit 2
    sed -i "$2" "$B/$1"
}
# A's sources become newer than everything B has written so far (A's worker saved a file).
a_edits() { sleep 0.1; touch "$A"/crates/*/src/*.rs "$A"/crates/*/tests/*.rs; }
b_edits() { sleep 0.1; touch "$B"/crates/*/src/*.rs "$B"/crates/*/tests/*.rs; }

# False failure: B has a new variant; A builds; then B edits only the app crate.
new_b crates/gitext-ui/src/lib.rs 's/Open,/Open, CloneRepoGit,/'
a_edits
a build
sleep 0.1
sed -i 's/Icon::Open$/Icon::CloneRepoGit/' "$B/crates/gitext-app/src/lib.rs"
expect "B builds against its own new enum variant" pass b build

# False pass: B's code is broken, A's artifacts are newer than B's sources.
new_b crates/gitext-ui/src/lib.rs 's/    42/    41/'
a_edits
a test
expect "B's failing test fails after A tested" fail b test
new_b crates/gitext-ui/src/lib.rs 's/    42/    "no"/'
a_edits
a check --workspace
expect "B's type error fails check after A checked" fail b check --workspace
a_edits
a clippy --workspace --all-targets
expect "B's type error fails clippy after A ran clippy" fail b clippy --workspace --all-targets
a_edits
a build --release
expect "B's type error fails a release build after A's" fail b build --release

# A build that does not record itself (a tree with an older cargo.sh, or plain cargo).
new_b crates/gitext-ui/src/lib.rs 's/    42/    41/'
a_edits
a test
cp -p "$shared/.cargo-sh.owner" "$work/owner" 2>/dev/null
b_edits
b build --tests
[ ! -f "$work/owner" ] || cp -p "$work/owner" "$shared/.cargo-sh.owner"
expect "A passes after an unrecorded build of broken B" pass a test

# One worktree switching branches.
g -C "$A" checkout -q -b broken && sed -i 's/    42/    41/' "$A/crates/gitext-ui/src/lib.rs" &&
    g -C "$A" commit -qam broken || exit 2
expect "switched to a broken branch: test fails" fail a test
g -C "$A" checkout -q main
expect "switched back: test passes" pass a test

# The same tree again must not rebuild anything.
a build
a build
expect "a repeated build compiles nothing" fail grep -q Compiling "$work/a.log"

# Two trees at once: B builds while A's tests run; A must still run its own binaries.
new_b crates/gitext-ui/src/lib.rs 's/    42/    43/'
sed -i 's/42);/43);/' "$B/crates/gitext-app/tests/b_answer.rs"
a_edits
a build --tests
a test -- --nocapture &
a_pid=$!
sleep 1.5
b_edits # the old manual workaround, so that the old script rebuilds too
b test -- --nocapture &
b_pid=$!
expect "A's test run passes" pass wait "$a_pid"
expect "B's test run, started during A's, passes" pass wait "$b_pid"
expect "A ran the binary built from A" pass grep -qx "ran from $A/crates/gitext-app" "$work/a.log"
expect "B ran the binary built from B" pass grep -qx "ran from $B/crates/gitext-app" "$work/b.log"

# Callers holding an outer lock must not deadlock; fmt and target-dir never wait.
expect "build under an outer flock" pass timeout 60 flock "$shared/.heavy.lock" "$A/scripts/cargo.sh" build -q
flock "$shared/.cargo-sh.lock" sleep 5 &
holder=$!
sleep 0.5
quietly() { "$@" >/dev/null 2>&1; }
expect "target-dir does not wait for the build lock" pass quietly timeout 3 "$A/scripts/cargo.sh" target-dir
expect "fmt does not wait for the build lock" pass timeout 3 "$A/scripts/cargo.sh" fmt --all
wait "$holder"

if [ "$failures" -eq 0 ]; then
    rm -rf -- "$work"
    echo "test-shared-target.sh: all passed"
else
    echo "test-shared-target.sh: $failures wrong; scratch kept in $work" >&2
    exit 1
fi
