#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/home/build"
cargo build --locked --release --lib --bin flashfind
app="$PWD/dist/FlashFind.app"
mkdir -p target/smodules "$app/Contents/MacOS" "$app/Contents/Resources"
flags=(-O -parse-as-library -target arm64-apple-macosx14.0 -module-cache-path "$PWD/target/smodules" -import-objc-header native/FlashFind.h)
libs=(target/release/libflashfind.a -framework AppKit -framework SwiftUI -framework Quartz -framework Carbon -framework CoreServices -framework CoreFoundation -Xlinker -dead_strip)
if [[ "${1:-}" == verify ]]; then
  swiftc "${flags[@]}" -D VERIFY native/*.swift tests/Smoke.swift "${libs[@]}" -o target/Smoke
  exit
fi
swiftc "${flags[@]}" native/*.swift "${libs[@]}" -o target/FlashFind
if [[ ! -s assets/FlashFind.icns || assets/FlashFind.png -nt assets/FlashFind.icns ]]; then bash scripts/icon.sh; fi
install -m 644 assets/FlashFind.icns "$app/Contents/Resources/FlashFind.icns"
install -m 755 target/FlashFind "$app/Contents/MacOS/FlashFind"
cp LICENSE THIRD-PARTY-NOTICES.txt "$app/Contents/Resources/"
cp native/Info.plist "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
printf '%s\n' "$app"
