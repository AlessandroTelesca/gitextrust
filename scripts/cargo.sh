#!/bin/sh
# Wrapper every worker uses instead of calling cargo directly.
#
#   scripts/cargo.sh build | test | clippy | fmt | zigbuild ... [cargo args]
#
# - sets the zig toolchain environment (zig is the only C toolchain here);
# - uses one shared CARGO_TARGET_DIR for all worktrees (cargo's build lock serialises builds);
# - runs cargo inside a memory-capped systemd scope (decision D5: uncapped builds froze this
#   container twice). The cap is mandatory; if a capped build is OOM-killed, report it, never
#   retry uncapped;
# - limits parallelism to 4 jobs for compiling subcommands.
set -eu

export PATH=$HOME/.cargo/bin:$HOME/.local/opt/zig/bin:$HOME/.local/opt/zig:$PATH
export ZIG_GLOBAL_CACHE_DIR=$HOME/.local/opt/zig/cache
export XDG_CACHE_HOME=$HOME/.local/opt/zig/xdg-cache
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-/home/claude/work/gitextrust-target}
export TMPDIR=${TMPDIR:-/home/claude/work/gitextrust-target/tmp}
mkdir -p "$TMPDIR"

# Work from any worktree: run in the repo root that contains this script.
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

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

exec systemd-run --user --scope --quiet -p MemoryMax=6G -p MemorySwapMax=1G -- cargo "$@"
