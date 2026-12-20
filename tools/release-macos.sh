#!/bin/sh
# macOS release: mdmix.app (the window, with the g6 command line inside) in a DMG, for Apple Silicon and Intel
# (a universal build), macOS 13 or later. Signed ad hoc only, not notarized: see NOTES.txt in the DMG for how to open
# it the first time. Needs a clean git tree (the notes name the commit) and Xcode's command line tools.
#
#   sh tools/release-macos.sh              # writes dist/mdmix-<version>-macos.dmg and the universal app zip
#   sh tools/release-macos.sh /some/dir    # another output folder
#   ARCHS="aarch64" sh tools/release-macos.sh   # one architecture only (faster; the DMG says which)
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
RUST="$ROOT/rust"
OUT=${1:-"$ROOT/dist"}
case "$OUT" in /*) ;; *) OUT="$ROOT/$OUT" ;; esac
ARCHS=${ARCHS:-"aarch64 x86_64"}
export MACOSX_DEPLOYMENT_TARGET=13.0
BUNDLE_ID="io.github.kaan88.mdmix"

if [ -n "$(git -C "$ROOT" status --porcelain)" ]; then
    echo "The git tree is not clean; commit or stash first, so the DMG names the commit it was built from:" >&2
    git -C "$ROOT" status --porcelain >&2
    exit 1
fi
REV=$(git -C "$ROOT" rev-parse HEAD)
SCRATCH=$(mktemp -d)
trap 'rm -rf "$SCRATCH"' EXIT

TARGETS=""
for a in $ARCHS; do
    t="$a-apple-darwin"
    if ! rustup target list --installed | grep -qx "$t"; then
        echo "Rust target $t is not installed: rustup target add $t" >&2
        exit 1
    fi
    TARGETS="$TARGETS $t"
done

cd "$RUST"
for t in $TARGETS; do
    # --locked: Cargo.lock decides every version. The release profile (lto, 1 codegen unit, strip) is in Cargo.toml.
    cargo build --release --locked --target "$t" -p g6-cli -p g6-gui
done
TARGET_DIR=$(cargo metadata --locked --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
VER=$(cargo metadata --locked --format-version 1 --no-deps | python3 -c 'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"]=="g6-gui"))')

STAGE="$OUT/mdmix-$VER-macos"
APP="$STAGE/mdmix.app"
rm -rf "$STAGE"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

# One binary per program, holding every architecture built.
for bin in g6-gui g6; do
    set --
    for t in $TARGETS; do set -- "$@" "$TARGET_DIR/$t/release/$bin"; done
    lipo -create "$@" -output "$APP/Contents/MacOS/$bin"
done
mv "$APP/Contents/MacOS/g6-gui" "$APP/Contents/MacOS/mdmix"

# The icon: the committed .icns if there is one, else made from the 1024 px artwork.
ICNS="$RUST/g6-gui/assets/macos/mdmix.icns"
if [ -f "$ICNS" ]; then
    cp "$ICNS" "$APP/Contents/Resources/mdmix.icns"
else
    ICONSET="$SCRATCH/mdmix.iconset"
    mkdir -p "$ICONSET"
    for s in 16 32 128 256 512; do
        sips -z $s $s "$RUST/g6-gui/assets/mdmix-icon-1024.png" --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
        d=$((s * 2))
        sips -z $d $d "$RUST/g6-gui/assets/mdmix-icon-1024.png" --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
    done
    iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/mdmix.icns"
fi

cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>mdmix</string>
    <key>CFBundleDisplayName</key><string>mdmix</string>
    <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
    <key>CFBundleExecutable</key><string>mdmix</string>
    <key>CFBundleIconFile</key><string>mdmix</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$VER</string>
    <key>CFBundleVersion</key><string>$VER</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>LSMinimumSystemVersion</key><string>13.0</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSHumanReadableCopyright</key><string>MIT licence. Not affiliated with Creative Technology Ltd.</string>
</dict>
</plist>
EOF
plutil -lint "$APP/Contents/Info.plist" >/dev/null
cp "$ROOT/LICENSE" "$APP/Contents/Resources/LICENSE.txt"
python3 "$ROOT/tools/third_party_licenses.py" "$RUST" $TARGETS > "$APP/Contents/Resources/THIRD-PARTY-LICENSES.txt"

# Ad hoc signature: Apple Silicon runs nothing unsigned, and the bundle's seal covers the helper too.
codesign --force --sign - --timestamp=none "$APP/Contents/MacOS/g6"
codesign --force --sign - --timestamp=none "$APP"
codesign --verify --deep --strict "$APP"

cp "$APP/Contents/Resources/LICENSE.txt" "$APP/Contents/Resources/THIRD-PARTY-LICENSES.txt" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
ARCH_TEXT=$(lipo -archs "$APP/Contents/MacOS/mdmix")
ARCH_TEXT=$(printf '%s\n' "$ARCH_TEXT" | awk '{$1=$1; print}')
case "$ARCH_TEXT" in
    arm64|x86_64) ZIP_ARCH=$ARCH_TEXT ;;
    'x86_64 arm64'|'arm64 x86_64') ZIP_ARCH=universal ;;
    *) echo "unexpected mdmix architectures: $ARCH_TEXT" >&2; exit 1 ;;
esac
ZIP="$OUT/mdmix-$VER-macos-$ZIP_ARCH.zip"
rm -f "$ZIP"
ditto -c -k --sequesterRsrc --keepParent "$APP" "$ZIP"
ditto -x -k "$ZIP" "$SCRATCH/extracted"
codesign --verify --deep --strict "$SCRATCH/extracted/mdmix.app"
# lipo takes every argument after -verify_arch as an architecture.
set -- $ARCH_TEXT
lipo "$SCRATCH/extracted/mdmix.app/Contents/MacOS/mdmix" -verify_arch "$@"
lipo "$SCRATCH/extracted/mdmix.app/Contents/MacOS/g6" -verify_arch "$@"
cat > "$STAGE/NOTES.txt" <<EOF
mdmix $VER for macOS 13 or later ($ARCH_TEXT; $(rustc --version))
Source: https://github.com/Kaan88/mdmix, commit $REV

Install: drag mdmix.app to Applications.

Opening it the first time: mdmix is not signed with an Apple Developer ID or notarized, so macOS refuses it with
"mdmix can't be opened" or "Apple could not verify mdmix". To allow it once:
  1. Open mdmix (double-click it in Applications) and close the warning.
  2. Open System Settings > Privacy & Security, scroll to "mdmix was blocked", and click Open Anyway.
  3. Open mdmix again and confirm.
Or, in Terminal:  xattr -dr com.apple.quarantine /Applications/mdmix.app

The command line is inside the app:  /Applications/mdmix.app/Contents/MacOS/g6 --help
To have it as "g6":  sudo ln -s /Applications/mdmix.app/Contents/MacOS/g6 /usr/local/bin/g6

Both talk to a Sound BlasterX G6 over USB HID, and set the Mac's own sound settings of the G6 (volume, mute, input,
format, default device) through Core Audio. macOS shows no monitoring controls of the G6 and has no speaker setup
for it, so those settings are Windows only. mdmix keeps its settings in ~/Library/Application Support/g6-gui.
To remove it, turn off "Open at login" in Settings > macOS first, then delete mdmix.app (and that folder). If the app is
gone already, delete ~/Library/LaunchAgents/io.github.kaan88.mdmix.plist, or macOS keeps trying to open it at login.
Third-party crates and their licences: THIRD-PARTY-LICENSES.txt.
EOF

DMG="$OUT/mdmix-$VER-macos.dmg"
rm -f "$DMG"
hdiutil create -quiet -volname "mdmix $VER" -srcfolder "$STAGE" -fs HFS+ -format UDZO -ov "$DMG"
echo "wrote $DMG ($ARCH_TEXT)"
echo "wrote $ZIP ($ARCH_TEXT)"
shasum -a 256 "$DMG" "$ZIP"
