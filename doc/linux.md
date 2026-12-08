# Linux

The starting point for Linux work: what works, how to build and test, how to let your user open the G6, and what is
still to do. mdmix is tested on Windows and macOS. On Linux, CI builds and tests it, but nobody has tried it with a G6
yet.

## What works

| | Status |
|---|---|
| The G6's own settings over HID (SBX, EQ and presets, output, Direct mode, DAC filter, decoder, mic processing, lighting colour and the pulsate and cycle effects, profiles, `--status`) | The `g6` command line, as on Windows and macOS. Not yet run against a G6 on Linux |
| Volumes, mutes, monitoring, default device, Audio Quality, balance, the music-reactive light | Not yet. `g6` refuses these options on Linux with an error (its wording still names Windows). The checks before the first write cover the values, not the platform, so G6 settings given earlier on the same command line are sent first. Give these options on their own. The music effect is the exception: on every system but Windows it is refused before any write |
| The window (`g6-gui`) | Built by CI, not run. It shows the G6's settings and none of the computer's sound settings until the Linux backend below exists |
| Tray icon, start at sign-in, single instance | Not yet. The toolkit's tray has a Linux backend that is untested on a real panel. The single-instance guard exists on Windows (a mutex) and macOS (a lock file) only |
| Packages | The release has a tar.gz with `g6`, `g6-gui` and the udev rule (`tools/release-linux.sh`). No AppImage yet |

## Build and test

You need Rust 1.99 or later (`rustup`; CI uses 1.99.1), a C compiler, `pkg-config` and libudev's headers (hidapi's
Linux backend is built against them). The window also needs fontconfig's and X11's headers. The window's tests measure
text, so CI also installs a font (DejaVu).

These are the packages CI installs on Ubuntu (`.github/workflows/rust.yml`), plus a compiler:

```sh
sudo apt-get install -y build-essential pkg-config libudev-dev libfontconfig1-dev libx11-dev libx11-xcb-dev fonts-dejavu-core
```

On Fedora (not tried): `sudo dnf install -y gcc pkgconf-pkg-config systemd-devel fontconfig-devel libX11-devel
dejavu-sans-fonts`.

Then, in `rust/`, the checks CI runs:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked --no-fail-fast
```

Count failures by grepping the output for `FAILED` and `panicked`. The tests never open a device, so they are safe with
a G6 plugged in.

To build: `cargo build --release -p g6-cli` (gives `target/release/g6`) and `cargo build --release -p g6-gui`. The
release tar.gz comes from `sh tools/release-linux.sh` at the repository root. It needs a clean git tree.

## Let your user open the G6

hidapi opens the G6's `/dev/hidraw*` node. Only root may open it until a udev rule grants it to the signed-in user.
This is the rule `g6` prints when it can't open the G6, and the one in the release tar.gz:

```sh
echo 'SUBSYSTEM=="hidraw", ATTRS{idVendor}=="041e", ATTRS{idProduct}=="3256", TAG+="uaccess"' \
  | sudo tee /etc/udev/rules.d/50-soundblaster-x-g6.rules
sudo udevadm control --reload-rules
sudo udevadm trigger
```

Without it, `g6 --status` fails: it says the G6 was found but could not be opened. If it still fails after the rule,
unplug and replug the G6. An older version of this guide gave a rule on `SUBSYSTEM=="usb"`. That grants the USB
device node but not the hidraw node, so replace it.

## Verified and not verified

Verified:

- CI builds and tests the workspace on Ubuntu, with clippy and `-D warnings`, up to 0.6.0.
- The 0.6.0 tar.gz was built on Ubuntu 22.04.

Not verified:

- Nothing has been run against a real G6 on Linux: not `--status`, not a write, not the window.
- The udev rule has not been tried on a real machine.
- Nothing since 0.6.0 has been run on a real G6 on any system. Those fixes are tested with fakes only.
- The commits since 0.6.0 are not pushed, so CI has not run on them on any system.

To start on a Linux box with a G6: build, add the udev rule, then run `g6 --status` (read only, always safe). Any
command that writes to the G6 needs `--dry-run` unless the owner asked for that exact change.

## Open items

- **macOS code since 0.6.0 never compiled.** `g6-osaudio/src/mac.rs` and the macOS parts of `g6-gui` (such as the
  single-instance lock) build only on macOS. They changed after 0.6.0 and have not been built since. A Linux or
  Windows build does not catch their errors; CI's macOS job, or a Mac, will.
- **Nothing since 0.6.0 run on a real G6** (see above).
- **Design items deferred:** #25 keyboard access, #26 the greyed-out device info in Settings, #27 the Mixer at the
  smallest window (760 x 600).
- The computer's sound settings on Linux (the plan below).

## Plan: the computer's sound settings

On Linux the kernel's `snd-usb-audio` driver already turns the G6's USB Audio Control into ALSA mixer controls (the
playback volume and mute, the inputs' capture volumes and switches, likely the monitoring parts; to be confirmed on a
G6). So the volumes and mutes can be read and written through ALSA, with the driver loaded and sound playing, the way
`alsamixer` does. The Python version instead detached the driver and talked USB Audio Control directly, which cut the
computer's sound each time. That approach was dropped and won't come back.

To do, as a backend in `g6-osaudio` next to Windows' and macOS's:

1. Find the G6's ALSA card (by its USB id or name) and list its mixer controls. Record their names and ranges from a
   real G6 into a test fixture (read only: `amixer -c <card> contents`).
2. Read and write volumes and mutes through the ALSA mixer API. That needs the `alsa` crate (and libasound), a new
   dependency the owner has to approve. The alternative is calling `amixer`, which needs nothing new.
3. The default device and the format belong to the sound server (PipeWire or PulseAudio), not to ALSA: through
   `wpctl`/`pactl`, or left out at first.
4. Turn the matching switches on in the window's capability table (`g6-gui/src/os.rs`, `Os::LINUX`). The pages
   follow it.
5. Two G6s: the Windows and macOS backends use one G6 and warn once (`warn_many_g6`). The HID side picks its own first
   G6, and nothing ties the two to the same unit. A Linux backend has the same limit unless it matches them.
6. The desktop: the toolkit's tray (StatusNotifierItem) tried on a real panel; start at sign-in through an XDG
   autostart entry; a single instance (a lock file, as on macOS); an AppImage.
