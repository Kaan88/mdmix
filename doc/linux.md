# Linux

What works on Linux today, how to set it up, and what is still to do. mdmix is tested on Windows and macOS; on Linux
CI builds and tests it, but nobody has tried it with a G6 yet.

## What works

| | Status |
|---|---|
| The G6's own settings over HID (SBX, EQ and presets, output, Direct mode, DAC filter, decoder, mic processing, lighting colour and the pulsate and cycle effects, profiles, `--status`) | The `g6` command line, as on Windows and macOS |
| Volumes, mutes, monitoring, default device, Audio Quality, balance, the music-reactive light | Not yet: `g6` refuses these options on Linux with an error (its wording still names Windows). The G6 settings given earlier on the same command line are sent first, so give these options on their own |
| The window (`g6-gui`) | Built by CI, not run; it shows the G6's settings and none of the computer's sound settings until the Linux backend below exists |
| Tray icon, start at sign-in, single instance | Not yet (the toolkit's tray has a Linux backend that is untested on a real panel) |
| Packages | None yet; an AppImage is planned |

## Build

Rust 1.99 or later (`rustup`), a C compiler, `pkg-config` and libudev's headers (hidapi's Linux backend is built
against them). The window (`g6-gui`) also needs fontconfig's and X11's headers (`libfontconfig1-dev libx11-dev
libx11-xcb-dev` on Debian and Ubuntu, `fontconfig-devel libX11-devel` on Fedora).

```sh
sudo apt-get install -y build-essential pkg-config libudev-dev   # Debian, Ubuntu
sudo dnf install -y gcc pkgconf-pkg-config systemd-devel         # Fedora
cd rust
cargo build --release -p g6-cli          # target/release/g6
```

## Let your user open the G6

hidapi opens the G6's `/dev/hidraw*` node, which only root may open until a udev rule grants it to the signed-in user.
This is the rule `g6` prints when a change can't be sent to the G6:

```sh
echo 'SUBSYSTEM=="hidraw", ATTRS{idVendor}=="041e", ATTRS{idProduct}=="3256", TAG+="uaccess"' \
  | sudo tee /etc/udev/rules.d/50-soundblaster-x-g6.rules
sudo udevadm control --reload-rules
sudo udevadm trigger
```

Without it, `g6 --status` shows every value as unknown. Unplug and replug the G6 if it still does after the rule. (An older version of this guide gave a rule on
`SUBSYSTEM=="usb"`; that grants the USB device node but not the hidraw node, so replace it.)

## Plan: the computer's sound settings

On Linux the kernel's `snd-usb-audio` driver already turns the G6's USB Audio Control into ALSA mixer controls (the
playback volume and mute, the inputs' capture volumes and switches, likely the monitoring parts; to be confirmed on a
G6). So the volumes and mutes
can be read and written through ALSA, with the driver loaded and sound playing, the way `alsamixer` does. The Python
version instead detached the driver and talked USB Audio Control directly, which cut the computer's sound each time;
that approach was dropped and won't come back.

To do, as a backend in `g6-osaudio` next to Windows' and macOS's:

1. Find the G6's ALSA card (by its USB id or name) and list its mixer controls; record their names and ranges from a
   real G6 into a test fixture (read-only, `amixer -c <card> contents`).
2. Read and write volumes and mutes through the ALSA mixer API. That needs the `alsa` crate (and libasound), a new
   dependency the owner has to approve; the alternative is calling `amixer`, which needs nothing new.
3. The default device and the format belong to the sound server (PipeWire or PulseAudio), not to ALSA: through
   `wpctl`/`pactl`, or left out at first.
4. Turn the matching switches on in the window's capability table (`g6-gui/src/os.rs`, `Os::LINUX`); the pages
   follow it.
5. The desktop: the toolkit's tray (StatusNotifierItem) tried on a real panel; start at sign-in through an XDG
   autostart entry and single instance (both coming in the toolkit); an AppImage.
