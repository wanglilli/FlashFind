#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ "$#" == 0 ]]; then bash scripts/build.sh; fi
app="$PWD/dist/FlashFind.app"
version=$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")
name="FlashFind-$version-arm64.dmg"
tmp=$(mktemp -d "$PWD/target/package.XXXXXX")
stage="$tmp/image"
mount="$tmp/check"
mkdir -p "$stage" "$mount"
codesign --verify --strict --deep "$app"
ditto --noextattr --norsrc "$app" "$stage/FlashFind.app"
ln -s /Applications "$stage/Applications"
hdiutil create -volname "FlashFind $version" -srcfolder "$stage" -format UDZO -fs HFS+ "$tmp/$name"
hdiutil verify "$tmp/$name"
hdiutil attach -readonly -nobrowse -noautoopen -mountpoint "$mount" "$tmp/$name"
trap 'hdiutil detach "$mount" >/dev/null' EXIT
codesign --verify --deep --strict --verbose=2 "$mount/FlashFind.app"
test "$(readlink "$mount/Applications")" = /Applications
test "$(plutil -extract CFBundleShortVersionString raw "$mount/FlashFind.app/Contents/Info.plist")" = "$version"
cmp "$app/Contents/MacOS/FlashFind" "$mount/FlashFind.app/Contents/MacOS/FlashFind"
hdiutil detach "$mount"
trap - EXIT
install -m 644 "$tmp/$name" "dist/$name"
(cd dist && shasum -a 256 "$name" > "$name.sha256" && shasum -a 256 -c "$name.sha256")
