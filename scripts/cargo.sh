#!/bin/sh
# Wrapper every worker uses instead of calling cargo directly.
#
#   scripts/cargo.sh build | test | clippy | fmt | zigbuild ... [cargo args]
#   scripts/cargo.sh target-dir      print the target directory cargo will use
#
# - sets the zig toolchain environment (zig is the only C toolchain here);
# - respects CARGO_TARGET_DIR. If it is unset and a `gitextrust-target` directory exists next to
#   the main checkout, all worktrees share that one (cargo's build lock serialises builds);
#   otherwise cargo's own default applies;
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

exec systemd-run --user --scope --quiet -p MemoryMax=6G -p MemorySwapMax=1G -- cargo "$@"
