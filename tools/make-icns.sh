#!/bin/sh
# Makes the macOS app icon, rust/g6-gui/assets/macos/mdmix.icns, from rust/g6-gui/assets/mdmix-icon-1024.png with the
# system's sips and iconutil (macOS only). Run from anywhere: sh tools/make-icns.sh
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
src="$root/rust/g6-gui/assets/mdmix-icon-1024.png"
out="$root/rust/g6-gui/assets/macos/mdmix.icns"
tmp=$(mktemp -d)
set_dir="$tmp/mdmix.iconset"
mkdir "$set_dir"
for s in 16 32 128 256 512; do
    sips -z "$s" "$s" "$src" --out "$set_dir/icon_${s}x${s}.png" >/dev/null
    d=$((s * 2))
    sips -z "$d" "$d" "$src" --out "$set_dir/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$set_dir" -o "$out"
rm -rf "$tmp"
echo "$out"
