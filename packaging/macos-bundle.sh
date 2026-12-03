#!/bin/bash
# Build a local, ad-hoc-signed macOS application from a native Rust executable.
set -euo pipefail
if [[ $# != 2 || ! -x "$1" || "$2" != *.app ]]; then
    echo 'Usage: macos-bundle.sh <executable> <new-name.app>' >&2
    exit 2
fi
root=$(cd "$(dirname "$0")/.." && pwd)
binary=$1
destination=$2
version=$("$binary" --version)
version=${version#SilverCraft }
# Stage beside the destination so both names use the same file system.
parent=$(dirname "$destination")
mkdir -p "$parent"
work=$(mktemp -d "$parent/.silvercraft-bundle.XXXXXX")
trap 'rm -rf -- "$work"' EXIT
contents="$work/SilverCraft.app/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources" "$work/AppIcon.iconset"
cp "$binary" "$contents/MacOS/silvercraft"
cp "$root/LICENSE" "$contents/Resources/LICENSE"
cp "$root/packaging/third-party-notices.txt" "$contents/Resources/THIRD_PARTY_NOTICES.txt"
for size in 16 32 128 256 512; do
    for scale in 1 2; do
        suffix=''
        if [[ $scale == 2 ]]; then suffix='@2x'; fi
        px=$((size * scale))
        sips -z "$px" "$px" "$root/assets/icon.png" --out "$work/AppIcon.iconset/icon_${size}x${size}${suffix}.png" >/dev/null
    done
done
iconutil -c icns "$work/AppIcon.iconset" -o "$contents/Resources/AppIcon.icns"
cat > "$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>silvercraft</string>
<key>CFBundleName</key><string>SilverCraft</string>
<key>CFBundleIdentifier</key><string>de.maierhofer-technology.silvercraft</string>
<key>CFBundleIconFile</key><string>AppIcon</string>
<key>CFBundleDevelopmentRegion</key><string>en_US</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$version</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
plutil -lint "$contents/Info.plist"
codesign --force --sign - "$work/SilverCraft.app"
codesign --verify --strict "$work/SilverCraft.app"
# mkdir reserves the final name exclusively, including concurrent invocations.
mkdir "$destination"
if ! mv "$contents" "$destination/Contents"; then
    rmdir "$destination"
    exit 1
fi
