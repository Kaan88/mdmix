#!/bin/sh
# Linux release: g6 (the command line) and g6-gui (the window) for x86_64, in a tar.gz with the udev rule, the licences
# and notes. Build it on the oldest distribution it should run on (CI uses Ubuntu 22.04): the binaries need that
# glibc or newer. Needs a clean git tree (the notes name the commit), pkg-config and the headers of libudev,
# fontconfig and X11 (doc/linux.md).
#
#   sh tools/release-linux.sh              # writes dist/mdmix-<version>-linux-x64.tar.gz
#   sh tools/release-linux.sh /some/dir    # another output folder
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
RUST="$ROOT/rust"
OUT=${1:-"$ROOT/dist"}
case "$OUT" in /*) ;; *) OUT="$ROOT/$OUT" ;; esac
TARGET=x86_64-unknown-linux-gnu

if [ -n "$(git -C "$ROOT" status --porcelain)" ]; then
    echo "The git tree is not clean; commit or stash first, so the notes name the commit it was built from:" >&2
    git -C "$ROOT" status --porcelain >&2
    exit 1
fi
REV=$(git -C "$ROOT" rev-parse HEAD)

cd "$RUST"
cargo build --release --locked --target "$TARGET" -p g6-cli -p g6-gui
TARGET_DIR=$(cargo metadata --locked --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
VER=$(cargo metadata --locked --format-version 1 --no-deps | python3 -c 'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"]=="g6-gui"))')

NAME="mdmix-$VER-linux-x64"
STAGE="$OUT/$NAME"
rm -rf "$STAGE"
mkdir -p "$STAGE"
cp "$TARGET_DIR/$TARGET/release/g6" "$TARGET_DIR/$TARGET/release/g6-gui" "$STAGE/"
cp "$ROOT/LICENSE" "$STAGE/LICENSE.txt"
# The launcher entry and icon the desktop finds the window's taskbar icon through (its app id is g6-gui).
cp "$RUST/g6-gui/assets/linux/g6-gui.desktop" "$RUST/g6-gui/assets/linux/g6-gui.png" "$STAGE/"
python3 "$ROOT/tools/third_party_licenses.py" "$RUST" "$TARGET" > "$STAGE/THIRD-PARTY-LICENSES.txt"
# The rule g6 prints (UDEV_RULE in g6-cli), so the two can't differ.
RULE=$(grep -o 'r#"SUBSYSTEM[^#]*"#' "$RUST/g6-cli/src/hid_transport.rs" | head -n 1 | sed 's/^r#"//; s/"#$//')
[ -n "$RULE" ] || { echo "could not read UDEV_RULE from g6-cli/src/hid_transport.rs" >&2; exit 1; }
printf '%s\n' "$RULE" > "$STAGE/50-soundblaster-x-g6.rules"
GLIBC=$(ldd --version 2>/dev/null | head -n 1 | sed 's/.* //')
cat > "$STAGE/NOTES.txt" <<EOF
mdmix $VER for Linux x86_64 (glibc $GLIBC or newer; $(rustc --version))
Source: https://github.com/Kaan88/mdmix, commit $REV

g6      the command line (g6 --help, g6 --status). Add --dry-run to see the bytes without sending them.
g6-gui  the window: the G6's own settings, and the volumes, mutes and monitoring through ALSA (amixer). The default
        device and format are not built for Linux yet.

First, let your user open the G6 (once):
  sudo cp 50-soundblaster-x-g6.rules /etc/udev/rules.d/
  sudo udevadm control --reload-rules && sudo udevadm trigger
then unplug and replug the G6. Without it, g6 --status shows every value as unknown.

Nothing is installed; copy g6 and g6-gui where you like (~/.local/bin). Settings: ~/.local/share/g6-gui.
The taskbar icon: g6-gui writes its launcher entry and icon for your user on its first start
(~/.local/share/applications/g6-gui.desktop, ~/.local/share/icons/hicolor/256x256/apps/g6-gui.png). For a
system-wide install use the two files here instead (g6-gui on the PATH):
  sudo install -Dm644 g6-gui.desktop /usr/share/applications/g6-gui.desktop
  sudo install -Dm644 g6-gui.png /usr/share/icons/hicolor/256x256/apps/g6-gui.png
To remove it, turn off "Start at sign-in" in Settings > Desktop first (or delete ~/.config/autostart/mdmix-g6-gui.desktop),
run g6-gui --remove-launcher, then delete the programs.
Not yet tried with a G6 on Linux by a person: see doc/linux.md for what works and what is planned.
Third-party crates and their licences: THIRD-PARTY-LICENSES.txt.
EOF
( cd "$STAGE" && sha256sum g6 g6-gui ) >> "$STAGE/NOTES.txt"
TAR="$OUT/$NAME.tar.gz"
tar -C "$OUT" -czf "$TAR" "$NAME"
echo "wrote $TAR"
sha256sum "$TAR"
