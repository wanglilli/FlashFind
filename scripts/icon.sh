#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
icons=target/FlashFind.iconset
mkdir -p "$icons"
for n in 16 32 128 256 512; do
  sips -z "$n" "$n" assets/FlashFind.png --out "$icons/icon_${n}x${n}.png" >/dev/null
  sips -z "$((n*2))" "$((n*2))" assets/FlashFind.png --out "$icons/icon_${n}x${n}@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o assets/FlashFind.icns
