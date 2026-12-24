#!/bin/sh
# git as the library runs it, for the tests. Committed as an executable file: a script written by
# the test that runs it can be "busy".
#
# GITEXT_SHIM_OLD: git as it was before 2.38, without `merge-tree --write-tree`.
# GITEXT_SHIM_NO_Z: git that knows no `-z` argument.
# GITEXT_SHIM_LOG: the file every call is noted in.
# GITEXT_SHIM_VERSION: what `git version` reports.
if [ -n "$GITEXT_SHIM_LOG" ]; then
    echo "$*" >>"$GITEXT_SHIM_LOG"
fi
if [ -n "$GITEXT_SHIM_OLD" ]; then
    for arg; do
        if [ "$arg" = merge-tree ]; then
            echo 'usage: git merge-tree <base-tree> <branch1> <branch2>' >&2
            exit 129
        fi
    done
fi
if [ -n "$GITEXT_SHIM_NO_Z" ]; then
    for arg; do
        [ "$arg" = -z ] && exit 129
    done
fi
if [ -n "$GITEXT_SHIM_VERSION" ]; then
    for arg; do
        if [ "$arg" = version ]; then
            echo "git version $GITEXT_SHIM_VERSION"
            exit 0
        fi
    done
fi
exec git "$@"
