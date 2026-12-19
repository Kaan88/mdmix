#!/usr/bin/env bash
# Linux release as an AppImage, the way mdview builds its own (its packaging/linux/build-appimage.sh): the binaries
# built in packaging/linux/Dockerfile (Ubuntu 20.04, glibc 2.31) from the repository mounted read-only, then an AppDir
# packed by appimagetool with a pinned, hash-checked AppImage runtime. A sibling of release-linux.sh (the tar.gz).
# RUST_TOOLCHAIN (default 1.99.1, as CI) picks the toolchain the image installs.
#
#   bash tools/release-appimage.sh             # writes dist/mdmix-<version>-linux-x86_64.AppImage
#   bash tools/release-appimage.sh /some/dir   # another output folder
#
# Inside: g6-gui (what the AppImage starts), g6 (started through a link named g6, or with --cli first), the launcher
# entry and icon (g6-gui.desktop, g6-gui.png: the window's app id), and the udev rule with how to install it, which an
# AppImage can't do itself. At its first start g6-gui writes the launcher entry for the user, running the AppImage
# ($APPIMAGE), and rewrites it when the AppImage moves or its version changes; g6-gui --remove-launcher removes it.
#
# Caches (kept between runs, safe to delete) under $MD_BUILD_CACHE (default ~/.cache/md-build), as mdview's:
#   mdmix/cargo, mdmix/target-linux, runtime-x86_64-<tag>
# Needs on the host: docker, appimagetool, mksquashfs (appimagetool's), curl, sha256sum, objdump.
set -euo pipefail

app=mdmix
image=mdmix-linux-build
runtime_tag=20251108
runtime_sha256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d

root="$(cd "$(dirname "$0")/.." && pwd)"
out_dir="${1:-$root/dist}"
case "$out_dir" in /*) ;; *) out_dir="$root/$out_dir" ;; esac
cache="${MD_BUILD_CACHE:-$HOME/.cache/md-build}"
cd "$root"

version="$(awk '/^\[workspace\.package\]/{p=1;next} /^\[/{p=0} p&&/^version[ ]*=/{gsub(/[" ]/,"",$3);print $3;exit}' rust/Cargo.toml)"
[ -n "$version" ] || { echo "cannot read the version from rust/Cargo.toml" >&2; exit 1; }

mkdir -p "$cache/$app/cargo" "$cache/$app/target-linux"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT

# 1. The build image (a no-op when nothing changed).
docker build -q --platform linux/amd64 -t "$image" --build-arg "RUST_TOOLCHAIN=${RUST_TOOLCHAIN:-1.99.1}" packaging/linux >/dev/null

# 2. The release binaries, built as the caller's user from the read-only repository.
docker run --rm --platform linux/amd64 --user "$(id -u):$(id -g)" \
    -v "$root:/src:ro" \
    -v "$cache/$app/cargo:/cache/cargo" \
    -v "$cache/$app/target-linux:/cache/target" \
    -e CARGO_HOME=/cache/cargo -e CARGO_TARGET_DIR=/cache/target -e CARGO_TERM_COLOR=never \
    -w /src/rust "$image" \
    bash -c 'export PATH=/opt/cargo/bin:$PATH
        cargo build --release --locked -p g6-gui -p g6-cli >&2 &&
        python3 /src/tools/third_party_licenses.py /src/rust x86_64-unknown-linux-gnu' \
    > "$scratch/THIRD-PARTY-LICENSES.txt"
set -- g6-gui g6
for b do
    [ -x "$cache/$app/target-linux/release/$b" ] || { echo "build left no $b" >&2; exit 1; }
    echo "$b shared libraries (NEEDED):"
    objdump -p "$cache/$app/target-linux/release/$b" | awk '$1 == "NEEDED" { print "  " $2 }'
done

# 3. The glibc the binaries ask for must be old enough.
need="$(for b do objdump -T "$cache/$app/target-linux/release/$b"; done | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -V | tail -1)"
echo "highest GLIBC symbol version needed: $need"
if [ "$(printf '%s\n2.31\n' "$need" | sort -V | tail -1)" != "2.31" ]; then
    echo "needs glibc $need, newer than 2.31" >&2
    exit 1
fi

# 4. The AppDir.
dist="$out_dir"
appdir="$dist/AppDir"
rm -rf "$appdir"
mkdir -p "$appdir/usr/lib/$app" "$appdir/usr/share/$app"
install -m 644 LICENSE "$appdir/usr/share/$app/LICENSE.txt"
install -m 644 "$scratch/THIRD-PARTY-LICENSES.txt" "$appdir/usr/share/$app/"
for b do
    install -m 755 "$cache/$app/target-linux/release/$b" "$appdir/usr/lib/$app/$b"
done
ln -s usr/lib/mdmix/g6-gui "$appdir/AppRun"
install -m 644 rust/g6-gui/assets/linux/g6-gui.png "$appdir/g6-gui.png"
install -m 644 rust/g6-gui/assets/linux/g6-gui.png "$appdir/.DirIcon"
install -m 644 rust/g6-gui/assets/linux/g6-gui.desktop "$appdir/g6-gui.desktop"
# The rule g6 prints (UDEV_RULE in g6-cli), so the two can't differ, with how to install it.
rule=$(grep -o 'r#"SUBSYSTEM[^#]*"#' rust/g6-cli/src/hid_transport.rs | head -n 1 | sed 's/^r#"//; s/"#$//')
[ -n "$rule" ] || { echo "could not read UDEV_RULE from g6-cli/src/hid_transport.rs" >&2; exit 1; }
printf '%s\n' "$rule" > "$appdir/usr/share/$app/50-soundblaster-x-g6.rules"
cp "$appdir/usr/share/$app/50-soundblaster-x-g6.rules" "$dist/50-soundblaster-x-g6.rules"
cat > "$dist/INSTALL-udev.txt" <<EOF
mdmix needs your user to be allowed to open the G6 (once per computer). An AppImage can't do this itself:
  sudo cp 50-soundblaster-x-g6.rules /etc/udev/rules.d/
  sudo udevadm control --reload-rules && sudo udevadm trigger
then unplug and replug the G6. The same rule is inside the AppImage (usr/share/mdmix) and g6 prints it.
EOF
cp "$dist/INSTALL-udev.txt" "$appdir/usr/share/$app/INSTALL-udev.txt"

# 5. The runtime appimagetool embeds, fetched once and checked, so appimagetool never downloads.
runtime="$cache/runtime-x86_64-$runtime_tag"
if [ ! -f "$runtime" ]; then
    curl -fsSL -o "$runtime.part" \
        "https://github.com/AppImage/type2-runtime/releases/download/$runtime_tag/runtime-x86_64"
    mv "$runtime.part" "$runtime"
fi
echo "$runtime_sha256  $runtime" | sha256sum -c --quiet - \
    || { echo "AppImage runtime $runtime does not match its pinned SHA-256" >&2; exit 1; }

# 6. Pack. SOURCE_DATE_EPOCH (the commit's time) makes the squashfs stamps the same every run.
out="$dist/$app-$version-linux-x86_64.AppImage"
rm -f "$out"
epoch="$(git log -1 --format=%ct 2>/dev/null || date +%s)"
find "$appdir" -exec touch -h -d "@$epoch" {} +
ARCH=x86_64 SOURCE_DATE_EPOCH="$epoch" appimagetool --no-appstream --runtime-file "$runtime" \
    "$appdir" "$out" >/dev/null
chmod 755 "$out"
ls -l "$out"
sha256sum "$out"
