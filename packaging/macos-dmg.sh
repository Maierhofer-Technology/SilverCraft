#!/bin/bash
# Package the signed app and an Applications shortcut for drag-and-drop installation.
set -euo pipefail

app=$1
output=$2
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT

codesign --verify --deep --strict "$app"
ditto "$app" "$stage/SilverCraft.app"
ln -s /Applications "$stage/Applications"
hdiutil create -quiet -volname SilverCraft -srcfolder "$stage" -fs HFS+ -format UDZO "$output"
hdiutil verify -quiet "$output"
