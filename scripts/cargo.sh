#!/bin/sh
# Wrapper every worker uses instead of calling cargo directly.
#
#   scripts/cargo.sh build | test | clippy | fmt | zigbuild ... [cargo args]
#   scripts/cargo.sh target-dir      print the target directory cargo will use
#   scripts/cargo.sh locked CMD...   run CMD (in the repo root) holding the build lock
#
# - sets the zig toolchain environment (zig is the only C toolchain here);
# - respects CARGO_TARGET_DIR. If it is unset and a `gitextrust-target` directory exists next to
#   the main checkout, all worktrees share that one; otherwise cargo's own default applies;
# - with CARGO_TARGET_DIR set (by that or by the caller), makes sure no build uses workspace
#   crates compiled from another tree. Cargo gives them the same file names in every worktree and
#   calls them fresh when no source is newer, so:
#     * a lock in the target directory is held while cargo runs, tests included, because another
#       tree's build would replace the binaries;
#     * the target directory records which tree built last. If it was not this one, or something
#       built without recording itself, crates/ is touched first;
# - runs cargo inside a memory-capped systemd scope (decision D5: uncapped builds froze this
#   container twice). The cap is mandatory; if a capped build is OOM-killed, report it, never
#   retry uncapped;
# - limits parallelism to 4 jobs for compiling subcommands.
set -eu

export PATH=$HOME/.cargo/bin:$HOME/.local/opt/zig/bin:$HOME/.local/opt/zig:$PATH
export ZIG_GLOBAL_CACHE_DIR=$HOME/.local/opt/zig/cache
export XDG_CACHE_HOME=$HOME/.local/opt/zig/xdg-cache

# Work from any worktree: run in the repo root that contains this script.
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

# The shared target directory is opt-in: it is used only where somebody has created it.
# `.git` is checked so that a source copy inside some other repository does not pick up its layout.
if [ -z "${CARGO_TARGET_DIR:-}" ] && [ -e .git ]; then
    if common=$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null); then
        shared=$(dirname -- "$(dirname -- "$common")")/gitextrust-target
        if [ -d "$shared" ]; then
            export CARGO_TARGET_DIR="$shared"
        fi
    fi
fi

# Take the build lock, unless the process that started us holds it already. GITEXTRUST_BUILD_LOCK
# says so to those we start; they do not get the file descriptor, so a daemon left behind by a
# test cannot keep the lock.
take_build_lock() {
    if [ -z "${CARGO_TARGET_DIR:-}" ]; then
        export GITEXTRUST_BUILD_LOCK=none
        return
    fi
    lock=$CARGO_TARGET_DIR/.cargo-sh.lock
    [ "${GITEXTRUST_BUILD_LOCK:-}" != "$lock" ] || return 0
    mkdir -p "$CARGO_TARGET_DIR"
    exec 9>>"$lock"
    if ! flock -n 9; then
        echo "cargo.sh: waiting for another build ($lock)" >&2
        flock 9
    fi
    export GITEXTRUST_BUILD_LOCK="$lock"
}

if [ "${1:-}" = locked ]; then
    shift
    take_build_lock
    rc=0
    "$@" 9>&- || rc=$?
    exit "$rc"
fi

if [ "${1:-}" = target-dir ]; then
    cargo metadata --format-version 1 --no-deps |
        sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p'
    exit
fi

sub=${1:-}
case "$sub" in
    build|b|test|t|check|c|clippy|zigbuild|bench|run|r|doc|d)
        case " $* " in
            *" -j "*|*" -j"[0-9]*|*" --jobs"*) ;;
            *)
                # Insert -j4 right after the subcommand (before any `--` it is still a cargo flag).
                shift
                set -- "$sub" -j4 "$@"
                ;;
        esac
        ;;
esac

capped_cargo() {
    systemd-run --user --scope --quiet -p MemoryMax=6G -p MemorySwapMax=1G -- cargo "$@"
}

# Cargo's own target directory belongs to this tree alone; these subcommands do not use any.
uses_shared_target=${CARGO_TARGET_DIR:+yes}
case "$sub" in
    ''|fmt|tree|metadata|locate-project|pkgid|search|fetch|version|--version|-V|help|--help|-h|--list)
        uses_shared_target=
        ;;
esac
if [ -z "$uses_shared_target" ]; then
    capped_cargo "$@"
    exit
fi

take_build_lock
owner=$CARGO_TARGET_DIR/.cargo-sh.owner
# Workspace units compiled after the record was last written: an older copy of this script, plain
# cargo, or an interrupted run. The name pattern is that of the crates.
unrecorded_build() {
    [ -n "$(find "$CARGO_TARGET_DIR"/*/build/gitext-* "$CARGO_TARGET_DIR"/*/*/build/gitext-* \
        -name invoked.timestamp -newer "$owner" -print 2>/dev/null)" ]
}
if [ "$(cat "$owner" 2>/dev/null)" != "$ROOT" ] || unrecorded_build; then
    echo "cargo.sh: another tree built here last, touching crates/ so that nothing of it is reused" >&2
    find crates -type f -exec touch -c {} +
    printf '%s\n' "$ROOT" >"$owner"
fi
rc=0
capped_cargo "$@" 9>&- || rc=$?
touch -c "$owner"
exit "$rc"
