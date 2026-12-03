#!/bin/bash
# Package a native executable built and tested by the matching runner.
set -euo pipefail

input=$1
output=$2
architecture=$3
version=$4
root=$(cd "$(dirname "$0")/.." && pwd)
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT

mkdir -p "$stage/DEBIAN" "$stage/usr/bin" "$stage/usr/share/applications" \
    "$stage/usr/share/pixmaps" "$stage/usr/share/doc/silvercraft"
install -m 755 "$input/silvercraft" "$stage/usr/bin/silvercraft"
install -m 644 "$root/assets/icon.png" "$stage/usr/share/pixmaps/silvercraft.png"
install -m 644 "$input/LICENSE" "$stage/usr/share/doc/silvercraft/copyright"
install -m 644 "$input/third-party-notices.txt" "$stage/usr/share/doc/silvercraft/"
cat > "$stage/DEBIAN/control" <<CONTROL
Package: silvercraft
Version: $version
Architecture: $architecture
Maintainer: Maierhofer-Technology <j.maierhofer@maierhofer-technology.de>
Depends: libc6 (>= 2.39), libgl1, libx11-6, libxkbcommon0, curl
Recommends: xdg-utils
Section: graphics
Priority: optional
Description: Film scanner workbench for preserving transmission TIFFs
CONTROL
cat > "$stage/usr/share/applications/silvercraft.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=SilverCraft
Comment=Capture and inspect film scans
Exec=silvercraft
Icon=silvercraft
Categories=Graphics;Scanning;
Terminal=false
DESKTOP
dpkg-deb --root-owner-group --build "$stage" "$output"
test "$(dpkg-deb --field "$output" Architecture)" = "$architecture"
