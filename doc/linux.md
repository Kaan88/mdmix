# Linux

What works on Linux, how to build and test, how to let your user open the G6, and what is still to do. mdmix is
tested on Windows and macOS. On Linux, CI builds and tests it. On 2026-12-08 `g6 --status` (HID and the ALSA mixer) and
`--dry-run` were run against a real G6 (firmware 2.1.250903.1324, CachyOS, PipeWire 1.6). No write has been tried on
Linux yet: the writes are tested with fakes only.

## What works

| | Status |
|---|---|
| The G6's own settings over HID (SBX, EQ and presets, output, Direct mode, DAC filter, decoder, mic processing, lighting colour and the pulsate and cycle effects, profiles, `--status`) | The `g6` command line, as on Windows and macOS. `--status` read a real G6 on Linux; no write tried yet |
| Volumes and mutes (playback, each input's recording level) and monitoring (Line In, External Mic, SPDIF In) | Through the G6's ALSA mixer controls with `amixer` (see below). `--status` reads them from a real G6. The writes are tested with fakes only |
| The clock source that follows Direct mode | Done, tested with fakes only (see below) |
| Default device, Audio Quality, balance, speaker setup, test sounds, the music-reactive light | Not yet. They say "mdmix does not change this sound setting on Linux yet." In `g6 --help` their heading reads "Default device and balance (Windows, macOS) and test sounds (Windows): not on Linux yet". The checks before the first write cover the values, not the platform, so G6 settings given earlier on the same command line are sent first. Give these options on their own. The music effect is the exception: on every system but Windows it is refused before any write |
| The window (`g6-gui`) | Run on KDE Plasma Wayland (launched, nothing that writes clicked). It shows the G6's settings, and the volumes, mutes and monitoring (`Os::LINUX`: ALSA, monitoring on). No endpoint gear (format, balance, defaults), no meter. The settings dialog has a Desktop page (start at sign-in, the tray options). Profiles Save… and Load… open the desktop's file chooser portal (xdg-desktop-portal; zenity as rfd's stand-in); without either the window says so |
| Single instance | The toolkit's `mdshared_app::single_local`, as on macOS: a lock file and a Unix socket in a private folder (`$XDG_RUNTIME_DIR/mdshared-single`, else `/tmp/mdshared-single-<uid>`; ids `mdmix-g6-gui`). A second start asks the first copy to show its window, also one hidden in the tray, and ends; a `--tray` start says that it is one, and nothing shows. A start made while the first copy quits is never lost: refused, it waits for the lock and runs; accepted in the last moment, the quitting copy starts the app again (`App::tear_down`). While the first copy quits it is asked for up to 8 s (longer than quitting can take, `CLAIM_WAIT`), and its locks go once its device worker has ended (`OneCopy`). The `instance.lock` of 0.7.0 is taken as well, so an old copy and this one don't run side by side. On Wayland, where a window can't raise itself, one that is there without the focus is made again, with the second start's activation token. Without a lock the start runs, and the log says why. Tested within one process; two real starts are untried |
| Start at sign-in | The settings dialog, Desktop page, "Start at sign-in": an XDG autostart entry (`~/.config/autostart/mdmix-g6-gui.desktop`, running `g6-gui --tray`; from the AppImage, the AppImage, not its mount), written and read by the toolkit's `mdshared_app::autostart` (`g6-gui/src/autostart.rs`). An entry 0.7.0 wrote is still this app's; one turned off in the desktop's settings (`Hidden`, `X-GNOME-Autostart-enabled=false`) shows as off and says so. The entry's program is compared with this one exactly. Removing mdmix by hand leaves the entry: turn the setting off first, or delete the file. On Wayland a start in the tray makes no window until it is asked for (a first frame would show it). Tested on the entry's text only; the file write and a real sign-in are untried |
| Tray icon | The toolkit's StatusNotifierItem (`mdshared_ui::tray`, as the macOS menu-bar item), with the Windows icon's menu (Speakers, Headphones, Open, Quit). Seen on KDE Plasma 6.8 Wayland: the item registers (title mdmix); with "Close to tray" on, closing lets the window go and the process stays; the item's Activate makes the window again (winit can't hide a Wayland window, so hiding lets it go and showing makes it again, with the size, place and maximized state it had). The icon is made without waiting for the desktop and put up when a StatusNotifierItem host comes. Without one the window never hides, and one hidden in an icon that is gone for 5 s shows (`App::icon_shown`, `UserEvent::TrayGrace`). "Minimize to tray" can't work on Wayland: winit reports no minimized state there |
| Desktop notifications | Off by default in Settings → Desktop. Uses the session notification service for output changes made outside mdmix, settled USB connection changes, and lighting errors. On Wayland, hide the window in the tray to receive them. Clicks reopen the window where the desktop supports them |
| Window shadow and rounded corners | The toolkit's `shadow::Shadow` on its client-drawn margin (mdshared-ui `client-margin`, Linux only), with the owner's patched winit and softbuffer as `[patch.crates-io]` in `rust/Cargo.toml` (see "Window shadow" below). Seen on this desktop: see "Window shadow" |
| Taskbar icon | The window is identified as `g6-gui` (Wayland app id, X11 `WM_CLASS`) with its 256 px icon for X11. KDE and GNOME find a Wayland window's icon through the launcher entry named as its app id, so at start `g6-gui` writes `~/.local/share/applications/g6-gui.desktop` and `icons/hicolor/256x256/apps/g6-gui.png` (by the toolkit's `desktop_entry` rules: a marker line makes it ours, the user's own entry is never touched, a package's in `$XDG_DATA_DIRS` wins, written only when missing or different, each file renamed into place). `g6-gui --remove-launcher` removes it. KWin reports the window's desktop file as `g6-gui` |
| Window backdrop | None on Linux (the owner's decision, 2026-12-09): the setting is not offered (settings dialog or page) and the window asks the compositor for no blur; the chrome stays flat. Window corners stay (the client margin's) |
| Packages | An AppImage (`tools/release-appimage.sh`, built as mdview's: Docker image on Ubuntu 20.04, appimagetool, a pinned runtime) with `g6-gui`, `g6` (through a link named `g6`, or `--cli` first), the launcher entry and icon, and the udev rule with `INSTALL-udev.txt`. A tar.gz (`tools/release-linux.sh`) with `g6`, `g6-gui`, the udev rule, and the launcher entry and icon |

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
- 2026-12-08, on CachyOS with a G6 (firmware 2.1.250903.1324) and PipeWire 1.6.12: the workspace builds and its checks
  pass; `g6 --status` reads the G6 over hidraw, its ALSA mixer and the clock source; `--dry-run` prints the volume,
  mute, monitoring and clock source steps. The percentages match `amixer -M`.

Not verified:

- No write on Linux: not a G6 setting, not a volume or mute, not the clock source. They are tested with fakes only.
- The window was run on KDE Plasma Wayland only, and the agent clicked nothing that writes to the G6 (only the
  window's close button and the tray item, through KWin and D-Bus).
- The udev rule has not been tried on a fresh machine (this one could already open the G6).
- Nothing since 0.6.0 has been run on a real G6 on any system. Those fixes are tested with fakes only.
- The commits since 0.6.0 are not pushed, so CI has not run on them on any system.

To start on a Linux box with a G6: build, add the udev rule, then run `g6 --status` (read only, always safe). Any
command that writes to the G6 needs `--dry-run` unless the owner asked for that exact change.

## Open items

- **Windows and macOS with the patched winit and softbuffer never compiled.** The `[patch.crates-io]` for the
  window shadow (`rust/Cargo.toml`) replaces winit and softbuffer on every system, though the forks change only
  Wayland (winit: `set_content_margin`, nothing unless called; softbuffer: `set_premultiplied_alpha`, a no-op off
  Wayland). This machine has no Windows or macOS target (system Rust, no rustup), so neither was checked here;
  CI's Windows and macOS jobs are the first build. The shadow code itself is `cfg(target_os = "linux")`.
- **macOS code since 0.6.0 never compiled.** `g6-osaudio/src/mac.rs` and the macOS parts of `g6-gui` (such as the
  single-instance lock) build only on macOS. They changed after 0.6.0 and have not been built since. A Linux or
  Windows build does not catch their errors; CI's macOS job, or a Mac, will.
- **Nothing since 0.6.0 run on a real G6** (see above).
- **Design items deferred:** none.
- The rest of the computer's sound settings on Linux (the plan below): default device, format, balance.
- **Linux writes untried.** Volumes, mutes, monitoring and the clock source: tested with fakes only. First try, with
  sound playing: `g6 --playback-direct-mode Enabled`, then `g6 --status` (see "The clock source" below).

## The computer's sound settings on Linux

The kernel's `snd-usb-audio` driver turns the G6's USB Audio Control into ALSA mixer controls, so the volumes and
mutes are read and written through ALSA with the driver loaded and sound playing, the way `alsamixer` does. (The
Python version detached the driver and talked USB Audio Control directly, which cut the sound each time. That is gone
for good.) The backend runs `amixer` (alsa-utils) and reads `/proc/asound`; it links nothing new, so no new crate was
needed.

- **The card:** the one whose `/proc/asound/cardN/usbid` is `041e:3256`. With two G6s the first is used and a warning
  is logged once (`warn_many_g6`), as on Windows and macOS. The HID side picks its own first G6 and nothing ties the
  two to the same unit.
- **The controls** of a real G6, recorded in `rust/g6-osaudio/fixtures/g6-amixer-contents.txt` (`amixer -c 3
  contents`, read only):

  | Control | Range | Used as |
  |---|---|---|
  | `Speaker Playback Volume`, `Speaker Playback Switch` | 0..128, -64..0 dB (0.5 dB steps), 2 channels | Playback master, called 'Speakers' as on Windows |
  | `<input> Capture Volume`, `<input> Capture Switch` for Line In, External Mic, S/PDIF In, What U Hear | 0..57, -48..+9 dB (1 dB steps) | One recording entry per input ('S/PDIF In' is called 'SPDIF In') |
  | `PCM Capture Source` | Line In, External Mic, S/PDIF In, What U Hear | Which input is recorded: the "default" input when the sound server's default source is the G6 |
  | `<input> Playback Volume`, `<input> Playback Switch` for Line In, External Mic, S/PDIF In | 0..146, -64..+9 dB (0.5 dB steps) | Monitoring, with its dB range |
  | `Speaker Clock Source` | DSP Clock, Stereo Direct | Follows Direct mode (below) |
  | `Input Gain Control` (0..3), `PCM Volume`, `<input> Volume` (0..0), channel maps | | Not used |

- **Percent** is ALSA's mapped volume, what `alsamixer` and `amixer -M` show: `10^(dB/60)`, scaled so 0 % is the
  lowest step and 100 % the highest (linear in steps for a range of 24 dB or less). It is not Windows' scale: the same
  percentage is not the same level on both systems. A two-channel volume keeps its balance (each channel keeps its
  distance in steps below the louder one). The steps are uneven in percent: a capture volume's 1 dB steps are about
  4 % apart near the top, so 98 % can read back as 100 %. A read-back within half the control's largest step
  (`EndpointEntry::percent_slack`; 2 % for the playback master, 3 % for a capture volume) counts as taken, and the
  window's Undo keeps the value read back.
- **Writes** go by `numid` (`amixer -c <card> cset numid=N ...`), and each is read back. A write that does not read
  back as asked is an error naming what ALSA holds. One `amixer` took but whose read-back failed says "was sent,
  but could not be verified" with the reason. A switch that reads no value makes that volume unread (shown as —)
  rather than unmuted.
- **No mixer** says why: the window's mixer note shows the reason (no G6 card, `amixer` not found).
- **The default flag** asks the sound server: `pactl get-default-sink` / `get-default-source`, then the `alsa.card`
  of that node in `pactl list sinks` / `sources`. Without `pactl` or a server nothing is default. Each `pactl` call
  gets 3 s; one that hangs is killed, nothing is default, and the rest of that lookup is not asked (one limit, not
  four). The answer is kept for 10 s, so the mixer read after a
  change doesn't ask again. PipeWire watches the hardware mixer, so its own volume follows a write.
- **A write reads back only its control** (`amixer cget`), not the whole card.

### Speed (measured on the owner's G6, 2026-12-09)

| Step | Before | After |
|---|---|---|
| A full status read over HID (53 queries), which the window makes after every write and, for an output switch, before it too | 2.7 s: each query opened the hidraw node, about 50 ms an open, 0.2-0.4 ms a query | one open (about 50 ms) and about 15 ms of queries |
| `g6 --status` | 2.8 s | 0.19-0.25 s |
| The mixer read after a change | 5 subprocesses (`amixer contents`, 4 `pactl`), about 60 ms | `amixer contents`, about 5-10 ms (the `pactl` answer kept 10 s; the first read about 77 ms) |
| A volume or mute write | 3 `amixer` runs (about 7 ms each) | the same, the read-back being `cget` of that control |

So the slowness was the window's HID status reads, in this program, not the G6: an output switch read the whole
status two or three times around the switch, each read 2.7 s. `amixer` and `pactl` cost milliseconds. The
settling waits of the worker (400 ms) run only when the G6 answers a read without its output.

### The clock source that follows Direct mode

The G6's card has the enumerated control `Speaker Clock Source` ('DSP Clock', 'Stereo Direct'). Turning Direct mode
on over HID leaves it on 'DSP Clock', and then ALSA refuses 352.8 kHz and higher sample rates. So on Linux:

- When `g6` or the window turns Direct mode on, the control is set to 'Stereo Direct' after the HID write; when
  Direct mode goes off (also when S/PDIF-out Direct turns it off), back to 'DSP Clock'. The write is by control
  name and item name, never by index: `amixer -c <card> cset iface=MIXER,name='Speaker Clock Source' '<item>'`.
  It is read back. A clock source that is already right is left alone.
- The clock follows only when it is sure (fail closed, `clock::guard`): one G6 (the count over HID is one, several
  or unknown; several, unknown and none all refuse, as do two G6 cards in ALSA), and that G6 reads back the Direct mode
  that was sent. Right after a change the G6 answers the old value, or nothing, for a moment, so it is asked up to
  10 times, 100 ms apart, until it reads what was sent (41d8700 asked once, and on the owner's G6 turning Direct mode
  on left the clock on 'DSP Clock'). Still the opposite: it did not take it. Still no answer: "Direct mode on was
  sent to the G6, but it could not be confirmed (...); the clock source was left at 'DSP Clock'." In `g6` the message
  names the repair (`g6 --playback-direct-mode Enabled` again, or `g6 --status` to check); the window reads again in
  a turn of its own a moment later, whose heal sets the clock once Direct mode reads back. The Direct mode change
  itself is sent either way.
- A missing control or a failed write (a busy device, say) is an error that says Direct mode was set but the clock
  source was not, with `amixer`'s message. A write `amixer` took that could not be read back says the clock source
  was sent but could not be verified. In `g6` it stops the run, as any failed write does, and the error ends with
  the options that were not sent ("Not sent: --eq, --sbx-surround.", the lighting store options and the
  computer's settings included). In the window it is said as it is, apart from the Direct mode write (which went
  out), and a read-back that fails after it does not replace it.
- `--dry-run` prints the `amixer` command it would run (it reads the clock source, which writes nothing).
- `g6 --status` shows `clock source (ALSA)` after Direct mode (`clock_source` in `--json`), with a note when it does
  not match Direct mode.
- **A mismatch is repaired.** Direct mode set by SoundBlaster Command on another computer, a replugged G6, a failed
  write or another tool can leave the two out of step: Direct mode on with 'DSP Clock' (high rates refused), or off
  with 'Stereo Direct'. The window sets the clock to match when a read finds them apart, once per mismatch (a fix
  that failed is said once in a toast and the log, and not tried again on every refresh, only after the state
  changes). It doesn't heal from the read of a turn that sent a Direct mode change (the clock followed that write
  already), nor when the read gave no Direct mode. From
  the command line, send Direct mode again: `g6 --playback-direct-mode Enabled` (or `Disabled`) repairs it, and
  the `g6 --status` mismatch note names that command.
- Not known: whether S/PDIF-out Direct mode needs a clock source of its own. It is left alone.
- **The G6 re-enumerates on a Direct mode change.** Toggling Direct mode, on or off, makes the G6 drop off USB and
  come back (owner's G6, 2026-12: the kernel logs a USB disconnect in the same second as the Direct mode write's ack,
  and a new device number). This is the device's normal behaviour (see `doc/protocol.md`), not a fault. It means the
  ALSA card, PipeWire's node and the HID device all go away and come back right after the write, which likely
  explains why a G6 just after the change answers nothing for a moment (the read-back polling above). Not checked
  yet: whether the clock source write can land on the card before it is gone, or needs the card that comes back.
- Direct mode bypasses SBX, Scout Mode and the EQ (owner, by ear); the window shows all three as bypassed.

Try it (the owner, with sound playing): `g6 --dry-run --playback-direct-mode Enabled` shows the step, then
`g6 --playback-direct-mode Enabled && g6 --status`, and play a 352.8 or 384 kHz file. To test the round trip:
`g6 --playback-direct-mode Disabled && g6 --status` (expect 'DSP Clock'), then
`g6 --playback-direct-mode Enabled && g6 --status` (expect 'Stereo Direct').

## Window shadow

`g6-gui/src/app/shadow.rs` wires the toolkit's `mdshared_ui::shadow::Shadow` into g6-gui's own winit loop the way
the toolkit's window host does under `host-shadow` and as its `docs/LINUX.md` "app-side checklist" asks:
`prepare_corners` on the attributes (transparent, and on Wayland grown by the margin), `attach_corners` after
`create_window`, `set_min_content_size(760x600)`, `set_premultiplied_alpha(wants_alpha())` on the softbuffer
surface, `update` on `Resized`, `ScaleFactorChanged` and `Focused`; the surface (winit's size) and the content
(`size`, what is drawn) are two sizes, the content is copied to `content_origin` with alpha 0xFF, then
`paint_frame` and `paint_corners`; the pointer goes through `to_content`, so the resize band outside the content is
an edge (`window::edge_at` tests `x < EDGE`). The corners follow the "Window corners" setting (default Round). The
saved window size is the content's. A window the window manager holds to a size of its own (maximised, or tiled to a half or a
quarter of the screen, as `Shadow::tiled` can tell on the client route) leaves the saved size alone.

It needs mdshared-ui's `client-margin` (on for Linux in `g6-gui/Cargo.toml`), g6-gui's feature `client-margin`
(default; the softbuffer call) and the `[patch.crates-io]` in `rust/Cargo.toml`: winit
`Kaan88/winit@89ace86e65387b44cec55730e5691e894b451722` and softbuffer
`Kaan88/softbuffer@dd18fec9d08e2f466c42d4c2cece62aa0ee1eba9`, the revisions the toolkit's docs name ("Both apps pin
..."). They are in one commit: reverting it goes back to stock crates and KWin's route only (the code builds either
way).

| Route | Where | Looks |
|---|---|---|
| client (Wayland) | every compositor while the corners are rounded (`Auto`, KDE included); `MD_SHADOW=client` | the margin round the content carries the shadow; rounded corners; margin 0 (square) while maximised, fullscreen or tiled |
| kwin | KDE Wayland with square corners, or `MD_SHADOW=kwin` | KWin draws the shadow outside the window; square |
| client-x11 | X11 and Xwayland only with `MD_SHADOW=client` | ARGB window with `_GTK_FRAME_EXTENTS`; rounded; the margin stays when maximised or tiled, cleared to transparent and taking no input (so no shadow over the neighbour), with square corners |
| none | X11 by default, no compositor, `MD_SHADOW=none`, `MDSHARED_NO_SHADOW=1` | the window as before |

`MDSHARED_SHADOW_LOG=1` logs the route taken.

Seen on this desktop (2026-12-09, KDE Plasma Wayland, scale 1; the window launched with scratch settings and
`MDSHARED_SHADOW_LOG=1`, nothing clicked; screenshots of the active window):

- Auto on Wayland: route `client`, rounded corners, the shadow in the margin round the content.
- `MD_SHADOW=client` on Wayland: the same.
- `MD_SHADOW=client` on Xwayland (`WAYLAND_DISPLAY` unset): route `client-x11`, rounded, shadowed; the window is
  72 px smaller than asked, as the toolkit says of X11 (the window manager takes the request as the whole window).
  The size kept at closing is then the window's, so it doesn't shrink start after start.
- Auto on Xwayland: route `none`, the window as before.

Not tried: a drag or a resize from the outer band, maximise, tile and fullscreen (margin 0), a scale change, KWin's
route (square corners chosen), GNOME, sway, a real X11 session.

## Plan: what is left

1. **Default device and format** belong to the sound server (PipeWire or PulseAudio), not to ALSA: through
   `pactl set-default-sink` / `set-default-source` (and the `PCM Capture Source` for an input), and the format
   through PipeWire's settings or left out. Then `Os::LINUX.endpoint_settings` can come on (the gear also holds the
   balance, which ALSA can do: the two channels of a volume).
2. **Writes on a real G6:** each volume, mute, monitoring level and the clock source, once, with sound playing.
3. **The window's shadow:** tried by a person on GNOME, sway, a real X11 session, a fractional scale, with a drag
   and a resize from the outer band, maximise, tile and fullscreen (only launched here, nothing clicked).
4. **The desktop:** the tray's menu and a click by a person (seen here only through D-Bus: the item registers,
   its Activate shows the window); GNOME with the AppIndicator extension, and a panel without a host; "Minimize to
   tray" on Wayland (winit reports no minimized state); start at sign-in tried at a real sign-in; a second
   start bringing a hidden window back; the profile file chooser (the portal) opened by a person.

## AppImage

`bash tools/release-appimage.sh` builds `dist/mdmix-<version>-linux-x86_64.AppImage` locally or in the release workflow,
the way mdview builds its own
(`packaging/linux/build-appimage.sh` there): the binaries in `packaging/linux/Dockerfile` (Ubuntu 20.04, glibc 2.31,
plus libudev) from the repository mounted read-only, the glibc they need checked (2.31 at most), an AppDir packed by
`appimagetool` with the same pinned, hash-checked runtime (`type2-runtime` 20251108). Caches under
`~/.cache/md-build/mdmix`. Inside, `AppRun` links to `usr/lib/mdmix/g6-gui` so the toolkit can verify the image
for an in-place update. When the image starts through a link named `g6` or with `--cli` first, `g6-gui` immediately
execs `usr/lib/mdmix/g6`. The same launch forms work after extraction through `AppRun` or a link named `g6`.
The GUI binary loads first, so these CLI launches need its shared libraries, including fontconfig and X11.
Use the tar.gz's `g6` on headless systems without those libraries. The build lists the ELF `NEEDED` entries
of both binaries. The image also holds `g6-gui.desktop`, the icon and `.DirIcon`, the licence and notices, and
`usr/share/mdmix/` with the udev rule and `INSTALL-udev.txt` (also written next to the AppImage: an AppImage can't
install a udev rule).

At its first start `g6-gui` writes the launcher entry for the user with `Exec=` the AppImage itself (`$APPIMAGE`, not
its mount), and rewrites it when the AppImage moves or its version changes; start at sign-in runs the AppImage too.
`--remove-launcher` removes the entry and icon (not the start at sign-in entry,
`~/.config/autostart/mdmix-g6-gui.desktop`: turn that off in the app first, or delete it). A path or name an entry can't hold is logged, not written. Built and run here (2026-12-09, KDE Plasma 6.8 Wayland): 5.6 MB;
`--cli --status` read the G6; the entry was written to `~/.local/share/applications/g6-gui.desktop` with the
AppImage's path; the taskbar showed mdmix's icon for the window and the tray its icon.
5. **Two G6s:** the ALSA card and the HID device are each the first one found; nothing matches them. The clock
   source refuses to follow with two G6s rather than guess.
