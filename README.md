# mdmix: Sound BlasterX G6 control for Windows, macOS and Linux

**mdmix is a free, open-source control panel for the Creative Sound BlasterX G6 USB DAC and headphone amp.** It
runs on Windows, macOS and Linux and replaces Sound Blaster Command. Use it to set SBX, the equalizer and its presets,
Direct mode, the DAC filter, the mixer, the microphone and the lighting from one small native app. It needs no
account, runs no background service and sends no telemetry. It comes with a `g6` command line tool for scripts.

> **Status: in development. The latest release is 0.7.0.** Windows is the main target. On macOS the window and the
> `g6` command line set the G6 and the Mac's sound settings, with a menu-bar icon and opening at login. On
> Linux the window and `g6` set the G6 and the ALSA volumes and mutes, with a tray icon, start at sign-in and an
> AppImage, and Direct mode switches the ALSA clock so 352.8 and 384 kHz play (see [doc/linux.md](doc/linux.md)).
> What changed is in [doc/releases](doc/releases).
> mdmix is unofficial and is not affiliated with, endorsed by or supported by Creative Technology Ltd.

![mdmix showing the SBX Acoustic Engine page in the dark theme](doc/screenshots/sbx-dark.png)

| Playback | Equalizer |
|---|---|
| ![The playback page: output, Direct mode, DAC filter and decoder](doc/screenshots/playback-dark.png) | ![The equalizer page: preset, curve and ten band sliders](doc/screenshots/equalizer-light.png) |

| Recording | Signal chain |
|---|---|
| ![The recording page: microphone, Voice Clarity, Voice Morph and the other inputs](doc/screenshots/recording-light.png) | ![The signal chain page: every stage of the playback and mic paths, with the Direct mode switch that bypasses SBX and the EQ](doc/screenshots/signal-chain-dark.png) |

The pictures are drawn by the app itself from a sample device state (`g6-gui --shot <page> <theme> --sample busy`).

## What it does

mdmix talks to the G6 over USB directly, the way Sound Blaster Command does. A change takes effect as soon as you
click. mdmix then reads the setting back from the G6, so what you see is what the device is really doing. If the G6
refuses a change, the control springs back and says why.

| Page | Controls |
|---|---|
| **SBX Acoustic Engine** | SBX on/off, Surround, Crystalizer, Bass, Smart Volume, Dialog+, each with its level; Scout Mode |
| **Equalizer** | EQ on/off, preamp, 10 bands (31 Hz to 16 kHz), the 43 Sound Blaster Command presets with their speaker and headphone curves |
| **Playback** | Output (speakers or headphones), Direct mode, SPDIF-out direct mode, DAC filter, decoder mode, headphone virtualization to Line Out, Audio Quality (sample rate and bit depth) |
| **Mixer** | Faders and mutes for playback and recording (Line In, External Mic, SPDIF In, What U Hear), mic boost |
| **Microphone** | Voice Clarity, noise reduction, echo cancellation, mic Smart Volume, mic EQ and its presets, Voice Morph |
| **Lighting** | Logo light on/off and colour, volume-ring light, pulsate and colour cycle effects, saved colours and lighting profiles |
| **Signal chain** | The whole audio path on one page, from the computer through the decoder, SBX, EQ and DAC to the output, plus the mic path. Each stage switches on or off and opens its own page |
| **Profiles** | Save every sound setting to a file and load it back (the same files as `g6 --profile-save` / `--profile-load`), and what the G6 reports (firmware, output, modes). The theme and the window's look are in the ⚙ settings dialog, which has Save and Load too |

How the G6 ties some of these together (seen on the device, not something mdmix adds):

- **SBX and the EQ:** the G6 runs the EQ on the SBX processor. Turning the EQ on also turns SBX on, and turning SBX
  off also turns the EQ off. mdmix shows the other switch change straight away.
- **Direct mode** sends the sound past the processor, so SBX, Scout Mode and the EQ are bypassed while it is on.
  Switching Direct mode makes the G6 reconnect over USB for a moment.

Ctrl+Z (⌘Z on a Mac) undoes the last change. Unplug the G6 and mdmix says so; plug it back in and mdmix reads it
again.

### What each system gets

The G6's own settings (everything sent to the device over USB) work the same everywhere. The parts that belong to the
computer's sound settings depend on the system:

| | Windows 10 and 11 | macOS 13 and later | Linux |
|---|---|---|---|
| G6 settings (SBX, EQ, Direct mode, DAC filter, mic, lighting, profiles) | yes | yes | yes |
| Volumes and mutes | every endpoint and input | playback, and the selected input | playback and every input (ALSA) |
| Monitoring levels (Line In, mic, SPDIF In to the output) | yes | no (macOS doesn't show them) | yes (ALSA) |
| Audio Quality, balance, default device | yes | yes | later |
| Default communication device | yes | no (macOS has none) | later |
| Speaker setup (stereo, 5.1, 7.1) and speaker test | yes | no (the G6 is a stereo device on macOS) | later |
| Live level meter and the music-reactive light | yes | no | later |
| Tray or menu-bar icon | yes | yes | yes, where the desktop has a StatusNotifierItem host (KDE; GNOME with AppIndicator) |
| Desktop notifications | off by default | unavailable | off by default |
| Start at sign-in | yes | yes, from the app bundle | yes |

The window shows only the controls that work on the system it runs on, so nothing in it is greyed out because of the
system.

Tested on G6 firmware **2.1.250903.1324**. Firmware updates are out of scope; use Sound Blaster Command for those.

## Get it

Releases, with a Windows installer and zip, a macOS DMG, and a Linux AppImage and tar.gz, are on the
[releases page](https://github.com/Kaan88/mdmix/releases). Or build it from source with Rust 1.99 or later (`rustup`
from [rustup.rs](https://rustup.rs)); the code is in [`rust/`](rust/).

**Updates.** Settings → Updates shows the app version and the last check's result. mdmix checks shortly after launch
and about daily while it runs, including in the tray. Turn off **Check automatically** to check by hand only.
When an update is available, choose **Update**, **Later**, or open the release notes. An update restarts mdmix in
the same visible or hidden state. Copies that need a manual update offer the download page.

**Windows** also needs Visual Studio Build Tools (Desktop development with C++). From the repository root:

```powershell
powershell -File tools/release.ps1   # builds, then writes dist/mdmix-<version>-windows-x64.zip
```

The zip holds `g6.exe` (the command line) and `g6-gui.exe` (the window). Nothing is installed. The script needs
Inno Setup 6 to also write `dist/mdmix-<version>-windows-x64-setup.exe`. Pass `-NoSetup` to build just the zip
without Inno Setup. The installer installs for the current
user, without admin rights, into `%LOCALAPPDATA%\Programs\mdmix`. It adds a Start menu entry. A desktop shortcut,
"Start mdmix with Windows (in the tray)" and `g6` on PATH are offered, all off by default. The installer removes only
a PATH entry it added itself. One limit: on an upgrade from 0.6.0 or earlier with the PATH option ticked, an entry
for that folder that you added yourself can be taken as the installer's and removed later. The installer isn't signed yet, so SmartScreen may warn.

**macOS** (Apple Silicon or Intel, macOS 13 or later), from `rust/`:

```sh
cargo run --release -p g6-gui        # the window
cargo run --release -p g6-cli -- --status
```

The app in the release DMG is ad-hoc signed and macOS may block it on first launch. The release notes say how
to open it. The workflow also builds update assets; see [the release contract](doc/update.md).

**Linux**: the AppImage (`tools/release-appimage.sh` builds it) is one file: make it executable and start it.
On its first start it adds mdmix to your launcher (`~/.local/share/applications/g6-gui.desktop` and its icon, running
the AppImage where it is; moved or updated, it writes it again); `mdmix-<version>-linux-x86_64.AppImage
--remove-launcher` takes it away (turn off "Start at sign-in" in Settings before deleting the AppImage). `ln -s` the AppImage to a file named `g6` on your PATH for the command line (or start
it with `--cli` first). Both ways load the GUI binary first and need its libraries, including fontconfig and X11.
Use the tarball's `g6` on headless systems without those libraries. Your user needs a udev rule to open the G6,
once: the AppImage can't install it, so follow
`INSTALL-udev.txt` next to it (the rule is `50-soundblaster-x-g6.rules`). The tar.gz (`tools/release-linux.sh`) has the
two programs, the rule, and the launcher entry and icon. See [doc/linux.md](doc/linux.md).

## The `g6` command line

```sh
g6 --status                            # everything the G6 reports, read only
g6 --status --json                     # the same, for scripts
g6 --set-output Headphones --dry-run   # show the bytes a change would send, without sending them
g6 --help                              # every setting
```

The same flags work on every system. A setting a system doesn't have is refused with a message that says so.

Every option's value is checked before the first write, so a bad value stops the run before anything is sent.
`g6` exits with 0 on success, 1 on an error and 2 on a usage error (a bad option). A second Ctrl+C during a
lighting effect, when the first did not stop it, ends it with 130. `--status` also exits with 1 when the G6 answers none of its queries,
or when the read fails part way (the partial status is still shown, with a warning).

With two G6s plugged in, the computer's sound settings use one of them and warn once. The USB side picks its own
first G6, and nothing ties the two to the same unit.

## Safety

Sending bad data to a USB device can, in theory, break it. mdmix only sends commands that were captured from
Sound Blaster Command and understood. It never sends guessed bytes, and it never touches the firmware. Use it at your
own risk.

## How it's built

mdmix is written in Rust: one small executable with no bundled runtime and no web view. Its interface is drawn with
[mdshared-ui](https://github.com/Kaan88/markdown-shared-rs), the toolkit behind
[mdview](https://github.com/Kaan88/markdown-viewer-rs) and [mdedit](https://github.com/Kaan88/markdown-editor-rs). The
crates and how to build and test them are described in [rust/README.md](rust/README.md). Plans:
[doc/gui-plan.md](doc/gui-plan.md), [doc/rust-port.md](doc/rust-port.md), and what is left in
[doc/parity.md](doc/parity.md).

## Where it comes from

- Nils Skowasch reverse-engineered the USB protocol from Wireshark / USBPcap captures, in
  [soundblaster-x-g6-cli](https://github.com/nils-skowasch/soundblaster-x-g6-cli).
- This repository continues that project, with its full history. It adds the GUI, status read-back, EQ presets,
  lighting effects, profiles and a test suite that needs no hardware. The current code was rewritten from the owner's
  own USB captures of Sound Blaster Command (`payloads/raw/g6-sbc-mit-*`), and no code from the original project
  remains. The earlier Python version stays in the git history.
- [USB protocol notes](doc/protocol.md) and the [GUI mockup](doc/mockups/01-sbc-sidebar.html).

## Licence

MIT, see [LICENSE](LICENSE), from this commit on. Earlier releases (up to and including alpha.2) and the earlier git
history remain under GPL-2.0-only, as before.

*Sound Blaster, Sound BlasterX, SBX and Sound Blaster Command are trademarks of Creative Technology Ltd. They're used
here only to say which device this software works with.*
