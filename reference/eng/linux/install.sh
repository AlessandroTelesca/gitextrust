#!/usr/bin/env bash
# Installs or updates Git Extensions (Avalonia port) for the current user. No root, no .NET installation needed.
#
# Usage: install.sh [options] [tarball]
#   tarball            install from this local gitext-linux-*-linux-x64.tar.gz instead of downloading the latest release
#   --uninstall        remove the application, launcher entry, icon and command link (settings are never touched)
#   --pause            wait for Enter before exiting (used by the launcher's "Update" action in a terminal)
#   --prefix DIR       application directory (default: ~/.local/opt/gitext-linux)
#   --repo OWNER/NAME  GitHub repository to download from (default: AlessandroTelesca/gitext-linux)
#   -h, --help         this text
# Environment: GITEXT_PREFIX (same as --prefix), GITEXT_BASE_URL (download location, for testing)
#
# Run it again at any time to update; user settings live in ~/.config and are left alone.
# Install the latest release:
#   curl -fsSL https://github.com/AlessandroTelesca/gitext-linux/releases/latest/download/install.sh | bash
set -euo pipefail

APP_ID=com.github.gitextensions.GitExtensions.Avalonia
ASSET=gitext-linux-linux-x64.tar.gz
repo=AlessandroTelesca/gitext-linux
prefix=${GITEXT_PREFIX:-$HOME/.local/opt/gitext-linux}
tarball=
uninstall=0
pause=0

# Re-run from a private copy: an update replaces the directory this script may live in.
if [ -z "${GITEXT_INSTALL_REEXEC:-}" ] && [ -f "${BASH_SOURCE[0]:-}" ]; then
    self=$(mktemp "${TMPDIR:-/tmp}/gitext-install.XXXXXX")
    cp "${BASH_SOURCE[0]}" "$self"
    GITEXT_INSTALL_REEXEC=1 GITEXT_INSTALL_SELF=$self exec bash "$self" "$@"
fi
work=
cleanup() {
    rc=$?
    trap - EXIT
    [ -n "$work" ] && rm -rf "$work"
    [ -n "${GITEXT_INSTALL_SELF:-}" ] && rm -f "$GITEXT_INSTALL_SELF"
    if [ "$pause" = 1 ]; then
        echo
        read -r -p "Press Enter to close..." _ || true
    fi
    exit $rc
}
trap cleanup EXIT

while [ $# -gt 0 ]; do
    case "$1" in
        --uninstall) uninstall=1 ;;
        --pause) pause=1 ;;
        --prefix) prefix=${2:?--prefix needs a directory}; shift ;;
        --repo) repo=${2:?--repo needs OWNER/NAME}; shift ;;
        -h|--help) sed -n '2,15p' "${GITEXT_INSTALL_SELF:-$0}" | sed 's/^# \{0,1\}//'; exit 0 ;;
        -*) echo "install.sh: unknown option: $1" >&2; exit 2 ;;
        *) tarball=$1 ;;
    esac
    shift
done

data_home=${XDG_DATA_HOME:-$HOME/.local/share}
apps_dir=$data_home/applications
icon_dir=$data_home/icons/hicolor/256x256/apps
bin_dir=$HOME/.local/bin
desktop_file=$apps_dir/$APP_ID.desktop
icon_file=$icon_dir/$APP_ID.png
link_file=$bin_dir/gitextensions

case "$prefix" in
    /*) ;;
    *) echo "install.sh: the prefix must be an absolute path: $prefix" >&2; exit 2 ;;
esac
case "$prefix" in
    *[\"\\\`\$%]*) echo "install.sh: the prefix must not contain \" \\ \` \$ or %: $prefix" >&2; exit 2 ;;
esac

refresh_caches() {
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$apps_dir" >/dev/null 2>&1 || true
    command -v gtk-update-icon-cache >/dev/null 2>&1 \
        && [ -f "$data_home/icons/hicolor/index.theme" ] \
        && gtk-update-icon-cache -f -t "$data_home/icons/hicolor" >/dev/null 2>&1 || true
}

if [ "$uninstall" = 1 ]; then
    rm -rf "$prefix"
    rm -f "$desktop_file" "$icon_file"
    [ "$(readlink "$link_file" 2>/dev/null)" = "$prefix/GitExtensions.Avalonia" ] && rm -f "$link_file"
    refresh_caches
    echo "Git Extensions removed. Your settings in ~/.config are untouched."
    exit 0
fi

if [ "$(uname -m)" != x86_64 ]; then
    echo "install.sh: this build is for x86_64 only (found $(uname -m))." >&2
    exit 1
fi

work=$(mktemp -d "${TMPDIR:-/tmp}/gitext-install.XXXXXX")

if [ -z "$tarball" ]; then
    command -v curl >/dev/null 2>&1 || { echo "install.sh: curl is required to download the release." >&2; exit 1; }
    base=${GITEXT_BASE_URL:-https://github.com/$repo/releases/latest/download}
    echo "Downloading $base/$ASSET"
    curl -fL --progress-bar -o "$work/$ASSET" "$base/$ASSET"
    if curl -fsSL -o "$work/$ASSET.sha256" "$base/$ASSET.sha256" 2>/dev/null; then
        (cd "$work" && sha256sum -c "$ASSET.sha256" >/dev/null) || { echo "install.sh: checksum mismatch, aborting." >&2; exit 1; }
        echo "Checksum OK."
    else
        echo "No checksum published for this release; skipping verification." >&2
    fi
    tarball=$work/$ASSET
else
    [ -f "$tarball" ] || { echo "install.sh: no such file: $tarball" >&2; exit 1; }
fi

echo "Extracting..."
mkdir "$work/x"
tar -xzf "$tarball" -C "$work/x"
src=$(find "$work/x" -mindepth 1 -maxdepth 1 -type d | head -n 1)
[ -n "$src" ] && [ -x "$src/GitExtensions.Avalonia" ] || { echo "install.sh: the archive does not contain GitExtensions.Avalonia." >&2; exit 1; }
[ -f "$src/share/$APP_ID.png" ] && [ -f "$src/share/$APP_ID.desktop.in" ] || { echo "install.sh: the archive is missing its launcher files." >&2; exit 1; }

# Swap the application directory; a running instance keeps its (renamed) files.
mkdir -p "$(dirname "$prefix")"
new=$prefix.new.$$
old=$prefix.old.$$
mv "$src" "$new"
if [ -e "$prefix" ]; then mv "$prefix" "$old"; fi
mv "$new" "$prefix"
rm -rf "$old"
# Keep a copy for the Update action (also present in the archive).
[ -f "$prefix/install.sh" ] || cp "${GITEXT_INSTALL_SELF:-$0}" "$prefix/install.sh"
chmod +x "$prefix/install.sh" "$prefix/GitExtensions.Avalonia"

mkdir -p "$apps_dir" "$icon_dir"
install -m 644 "$prefix/share/$APP_ID.png" "$icon_file"

# The launcher: absolute Icon= path (GNOME only picks up a themed icon name after an icon cache refresh).
binary=$prefix/GitExtensions.Avalonia
case "$binary" in
    *" "*) exec_cmd="\"$binary\"" ;;
    *) exec_cmd=$binary ;;
esac
case "$prefix/install.sh" in
    *" "*) installer="\"$prefix/install.sh\"" ;;
    *) installer=$prefix/install.sh ;;
esac
terminal=
for candidate in ptyxis gnome-terminal kgx konsole xfce4-terminal xterm; do
    if command -v "$candidate" >/dev/null 2>&1; then terminal=$candidate; break; fi
done
case "$terminal" in
    ptyxis|gnome-terminal|kgx|xfce4-terminal) update_exec="$terminal -- $installer --pause" ;;
    konsole|xterm) update_exec="$terminal -e $installer --pause" ;;
    *) update_exec="$installer --pause" ;;
esac

sed -e "s|@UPDATE_EXEC@|$update_exec|g" \
    -e "s|@EXEC@|$exec_cmd|g" \
    -e "s|@BINARY@|$binary|g" \
    -e "s|@ICON@|$icon_file|g" \
    "$prefix/share/$APP_ID.desktop.in" > "$desktop_file"
chmod 644 "$desktop_file"

mkdir -p "$bin_dir"
ln -sfn "$binary" "$link_file"
refresh_caches

version=unknown
[ -f "$prefix/VERSION" ] && version=$(cat "$prefix/VERSION")
echo
echo "Git Extensions $version installed to $prefix"
echo "  launcher: $desktop_file"
echo "  command:  $link_file   (needs ~/.local/bin in PATH)"
ldconfig_bin=$(command -v ldconfig || echo /sbin/ldconfig)
if [ -x "$ldconfig_bin" ] && ! "$ldconfig_bin" -p 2>/dev/null | grep 'libicuuc\.so' >/dev/null; then
    echo "Note: libicu was not found; if the app does not start, install it (Fedora/Nobara: sudo dnf install libicu)." >&2
fi
if ! command -v git >/dev/null 2>&1; then
    echo "Note: git is not installed; Git Extensions needs it (Fedora/Nobara: sudo dnf install git)." >&2
fi
