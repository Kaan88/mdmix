mdmix, changes since 0.6.0 (not released yet). Mostly fixes. Rename this file to `v<version>.md` when it is tagged. Unofficial and not affiliated with Creative.

**Not yet tried on a real G6.** These changes are tested with fake devices only. The macOS parts have not been built since 0.6.0.

## What's new since 0.6.0

- **The `g6` command line:**
  - Every option's value is checked before the first write. This covers the profile file, every setting's value, lighting profile names and the lighting store, and the output each EQ preset and SBX profile is meant for. A bad value now stops the run before anything is sent.
  - `--status` fails (exit code 1) when the G6 answers none of its queries, or when the read fails part way. A partial status is still shown, with a warning. If the G6 is found but can't be opened, it says why.
  - `--toggle-output` works out its target once, before any write, from the output the G6 reports.
  - A profile saves Smart Volume Normal, but only together with its level. Normal is listed among `--sbx-smart-volume-special-value`'s values.
  - `--lighting-disable` turns off a lighting profile's colour and effect too.
  - A profile is saved whole or not at all. A save that fails leaves the old file and makes no folder.
  - `--profile-save` and `--profile-load` of one file are matched by the path, not its spelling.
  - A preset with no G6 plugged in says no G6 was found.
- **The window:**
  - Output switches go in order. A setting meant for one output is not sent while the G6 reports the other one. The log then says "not sent: the G6 reports …".
  - A switch counts as made only when a read-back shows the new output.
  - Read-back messages are honest: a failed read-back no longer calls a sent write unmade.
  - The colour picker stops a running effect while you pick, and Cancel puts the effect back in its own colour.
  - Lighting profiles keep their effect speed. A failed lighting save puts the saved list back and does not say Saved.
  - Swatches save and remove the colour the page shows.
  - A window hidden in the tray stops the level meter (unless the Music effect needs it).
  - Direct mode bypasses the EQ as well as SBX and Scout Mode: the Equalizer page is greyed with the Direct mode banner, and the signal chain's bypass goes round SBX and the EQ.
  - The SBX and EQ switches say how the G6 ties them: turning EQ on also turns SBX on, and turning SBX off also turns EQ off. `--sbx`, `--eq` and `--playback-direct-mode` say so in `g6 --help` too.
- **The computer's sound settings:**
  - With two G6s plugged in, mdmix uses one of them and warns once in the log. Limit: the USB side picks its own first G6, and nothing ties it to the same unit.
  - A default-device switch reports each role. It says "not confirmed as the default" when the roles could not be read back.
  - macOS volumes need every channel read, and a missing control is told apart from a failed read.
  - On macOS, the old input is put back when setting the default fails.
- **Faster reads (every system):** a status read opens the G6 once instead of once per query, so `g6 --status` takes about 0.2 s instead of 2.8 s, and the window no longer waits seconds after each change (an output switch read the whole status two or three times).
- **Toolkit:** markdown-shared-rs moved to `6aef65e` (adds the host's Linux shadow, which this app's own window loop doesn't use).
- **macOS:** only one copy runs at a time. A second start ends; started from mdmix.app, it first brings the running one back. If the lock can't be taken, the log says why.
- **Linux** (see `doc/linux.md`; writes tested with fakes only):
  - Volumes, mutes and monitoring through the G6's ALSA mixer controls (`amixer`), in `g6` and the window. Percent is ALSA's mapped volume (as `alsamixer` shows it); a stepped volume that reads back half a step away (98 % as 100 %) counts as taken. A write that could not be read back says so. No mixer says why (no G6 card, `amixer` missing). The sound server is given 3 s to answer.
  - Turning Direct mode on sets the ALSA control 'Speaker Clock Source' to 'Stereo Direct', so 352.8 kHz and higher rates play; off sets 'DSP Clock'. If it can't, the error says Direct mode was set but the clock source was not (or that it was sent but could not be verified), and which options were not sent. The G6 is asked again while it settles after the change. With two G6s connected, or a G6 that still reads the opposite Direct mode, the clock source is left alone and the error says why. A mismatch is repaired: the window fixes one it reads (once per mismatch), and `g6 --playback-direct-mode Enabled` (or `Disabled`) sent again fixes it from the command line. `--status` shows the clock source and a mismatch; `--dry-run` prints the `amixer` step.
  - Only one copy of the window runs at a time (a lock file, as on macOS).
  - Settings has a Desktop page: "Start at sign-in" (an XDG autostart entry) and the tray options. The tray icon is a StatusNotifierItem (KDE; GNOME with AppIndicator); without a host for it the window never hides. On Wayland hiding closes the window and showing makes it again with its size and maximized state.
  - The taskbar shows mdmix's icon: the window is `g6-gui`, and a launcher entry and icon are written for the user (`g6-gui --remove-launcher` removes them). An AppImage (`tools/release-appimage.sh`).
  - The window shadow and rounded corners (the toolkit's client margin, with patched winit and softbuffer).
  - The clock source is repaired when a read finds it apart from Direct mode (once per mismatch; a failure is said once), but not from the read of a turn that just changed Direct mode.
  - The sound server's defaults are asked with a 3 s limit, once per lookup when it doesn't answer.
  - Messages for settings Linux does not change name Linux, not Windows.
- **Windows installer:** it removes only a PATH entry it added itself. For an install of 0.6.0 or earlier, it takes over the old folder's entry only if that install had the PATH option selected. Limit: such an entry that you added yourself can still be taken as the installer's and removed later.
- **Under the hood:**
  - CI actions are pinned to commit SHAs, and Inno Setup to 6.7.1.
  - The release includes the licence notices of bundled code (HIDAPI), and a check that they are covered.
