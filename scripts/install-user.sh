#!/bin/sh
# Install gitextrust for the current user: binary, launcher entry and icons. No root needed.
# Safe to run again to update.
#
#   scripts/install-user.sh [BINARY]     BINARY defaults to the output of scripts/release.sh
#   scripts/install-user.sh --uninstall  remove all of it again (settings are kept)
#
# The launcher files are read from ../packaging/linux, relative to this script.
set -eu

id=io.github.alessandrotelesca.gitextrust
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
assets=$here/../packaging/linux

usage() { echo "usage: $0 [BINARY] | --uninstall"; }

uninstall=0
binary=
case "${1-}" in
    --uninstall) uninstall=1 ;;
    -h|--help) usage; exit 0 ;;
    -*) usage >&2; exit 2 ;;
    *) binary=${1-} ;;
esac
[ $# -le 1 ] || { usage >&2; exit 2; }

data=${XDG_DATA_HOME:-$HOME/.local/share}
bin=$HOME/.local/bin/gitextrust
apps=$data/applications
desktop=$apps/$id.desktop
hicolor=$data/icons/hicolor
icons="48x48/apps/$id.png 128x128/apps/$id.png 256x256/apps/$id.png scalable/apps/$id.svg"

refresh_caches() {
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "$apps" >/dev/null 2>&1 || true
    fi
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -f -t "$hicolor" >/dev/null 2>&1 || true
    fi
}

if [ "$uninstall" = 1 ]; then
    rm -f -- "$bin" "$desktop"
    for icon in $icons; do
        rm -f -- "$hicolor/$icon"
    done
    refresh_caches
    echo "gitextrust removed. Settings in ~/.config/gitextrust are untouched."
    exit 0
fi

# Without an argument, take what scripts/release.sh built.
if [ -z "$binary" ]; then
    target_dir=$("$here/cargo.sh" target-dir) && [ -n "$target_dir" ] ||
        { echo "$0: cannot find the cargo target directory: pass BINARY" >&2; exit 1; }
    binary=$target_dir/x86_64-unknown-linux-gnu/release/gitextrust
    # In a shared target directory that file may be another tree's; release.sh leaves ours here.
    root=$(dirname -- "$here")
    [ "$target_dir" = "$root/target" ] || binary=$root/target/dist/gitextrust
fi
[ -f "$binary" ] || { echo "$0: no such binary: $binary (run scripts/release.sh or pass BINARY)" >&2; exit 1; }
[ -f "$assets/$id.desktop" ] || { echo "$0: missing $assets/$id.desktop" >&2; exit 1; }

# The launcher gets the absolute path: the desktop session's PATH may lack ~/.local/bin.
# Quote it as the Desktop Entry spec requires.
case "$bin" in
    *['"`$\%']*) echo "$0: unsupported character in the install path: $bin" >&2; exit 1 ;;
    *[!A-Za-z0-9/._+-]*) exec_path="\"$bin\"" ;;
    *) exec_path=$bin ;;
esac

mkdir -p "$HOME/.local/bin" "$apps"
if ! [ "$binary" -ef "$bin" ]; then
    # Rename into place, so that a running gitextrust does not block the update.
    cp -- "$binary" "$bin.new.$$"
    chmod 755 "$bin.new.$$"
    mv -f -- "$bin.new.$$" "$bin"
fi

for icon in $icons; do
    mkdir -p "$hicolor/${icon%/*}"
    cp -- "$assets/icons/hicolor/$icon" "$hicolor/$icon"
    chmod 644 "$hicolor/$icon"
done

while IFS= read -r line; do
    case "$line" in
        Exec=*) printf 'Exec=%s %%f\n' "$exec_path" ;;
        *) printf '%s\n' "$line" ;;
    esac
done < "$assets/$id.desktop" > "$desktop"
chmod 644 "$desktop"

refresh_caches

echo "gitextrust installed:"
echo "  binary:   $bin"
echo "  launcher: $desktop"
echo "  icons:    $hicolor/*/apps/$id.*"
