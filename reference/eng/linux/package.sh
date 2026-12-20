#!/usr/bin/env bash
# Builds the self-contained linux-x64 release tarball of the Avalonia port (the .NET runtime is bundled: users need no
# .NET SDK or runtime). Needs the .NET SDK on the build machine only.
#
# Usage: eng/linux/package.sh [--no-build] [--out DIR]
#   --no-build   package the existing publish output (artifacts/publish-linux) without publishing again
#   --out DIR    output directory (default: artifacts/dist)
# The app is published self-contained (runtime and framework bundled) with ReadyToRun compilation of the app, the
# framework and all libraries as one composite image: the fastest start of the options that keep every feature.
# (NativeAOT was evaluated and does not work for this app yet, see src/app/GitExtensions.Avalonia/README.md.)
#
# Produces, in the output directory:
#   gitext-linux-<version>-linux-x64.tar.gz   versioned archive
#   gitext-linux-linux-x64.tar.gz             the same archive under the fixed name install.sh downloads
#   gitext-linux-linux-x64.tar.gz.sha256      checksum of the fixed-name archive
#   install.sh                                copy of eng/linux/install.sh (release asset for curl | bash)
set -euo pipefail

cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/../.."
repo_root=$PWD

build=1
out=artifacts/dist
while [ $# -gt 0 ]; do
    case "$1" in
        --no-build) build=0 ;;
        --out) out=${2:?--out needs a directory}; shift ;;
        -h|--help) sed -n '2,15p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "package.sh: unknown argument: $1" >&2; exit 2 ;;
    esac
    shift
done

export DOTNET_ROOT=${DOTNET_ROOT:-$HOME/.dotnet}
export PATH="$DOTNET_ROOT:$PATH"
export DOTNET_CLI_TELEMETRY_OPTOUT=1

APP_ID=com.github.gitextensions.GitExtensions.Avalonia
version=$(git describe --tags --always 2>/dev/null || echo unknown)
version=${version//\//-}
publish=artifacts/publish-linux

if [ "$build" = 1 ]; then
    git submodule update --init --depth 1
    rm -rf "$publish"
    dotnet publish src/app/GitExtensions.Avalonia/GitExtensions.Avalonia.csproj -c Release -o "$publish" \
        -r linux-x64 --self-contained true -p:BuildAvalonia=true \
        -p:PublishReadyToRun=true -p:PublishReadyToRunComposite=true
fi
[ -x "$publish/GitExtensions.Avalonia" ] || { echo "package.sh: $publish/GitExtensions.Avalonia is missing." >&2; exit 1; }
[ -d "$publish/Plugins" ] || { echo "package.sh: $publish/Plugins is missing." >&2; exit 1; }

stage=$(mktemp -d "${TMPDIR:-/tmp}/gitext-package.XXXXXX")
trap 'rm -rf "$stage"' EXIT
root=$stage/gitext-linux
mkdir -p "$root/share"
cp -a "$publish/." "$root/"
# Debug symbols and XML documentation are of no use to the end user.
find "$root" -maxdepth 1 \( -name '*.pdb' -o -name '*.xml' \) -delete
find "$root/Plugins" \( -name '*.pdb' -o -name '*.xml' \) -delete
cp setup/assets/Logo/git-extensions-logo-256px.png "$root/share/$APP_ID.png"
cp eng/linux/$APP_ID.desktop.in "$root/share/"
cp eng/linux/install.sh "$root/install.sh"
chmod +x "$root/install.sh" "$root/GitExtensions.Avalonia"
echo "$version" > "$root/VERSION"

mkdir -p "$out"
versioned=$out/gitext-linux-$version-linux-x64.tar.gz
fixed=$out/gitext-linux-linux-x64.tar.gz
tar --owner=0 --group=0 --numeric-owner -C "$stage" -cf - gitext-linux | gzip -9 > "$versioned"
cp "$versioned" "$fixed"
(cd "$out" && sha256sum gitext-linux-linux-x64.tar.gz > gitext-linux-linux-x64.tar.gz.sha256)
cp eng/linux/install.sh "$out/install.sh"

echo
echo "version: $version"
ls -l "$versioned" "$fixed" "$fixed.sha256" "$out/install.sh"
echo "unpacked size: $(du -sh "$root" | cut -f1)"
echo "release: gh release create <tag> $fixed $fixed.sha256 $out/install.sh $versioned --repo AlessandroTelesca/gitext-linux"
cd "$repo_root"
