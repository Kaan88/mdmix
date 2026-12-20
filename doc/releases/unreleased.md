mdmix, changes since 0.7.0 (not released yet). Rename this file to `v<version>.md` when it is tagged. Unofficial and not affiliated with Creative.

**Not yet tried on a real G6.** These changes are tested with fake devices only. How the G6 behaves at its headphone jack was recorded on a real one.

## What's new since 0.7.0

- **The window:**
  - It follows an output switched outside it. Unplug the headphones and the G6 moves to Speakers by itself; the window now shows that within about a second and a half, with the output's own EQ and SBX, also while a lighting effect runs. It says "The G6 switched to Speakers." and changes nothing on the G6. (#31)
  - Switching the output mutes playback for a moment, so a jump in volume between Speakers and Headphones isn't heard. Playback is unmuted as soon as the G6 reports the new output, and also when the switch fails or the window closes. Playback you muted yourself stays muted. Turn it off in the settings dialog, Device, "Mute while switching output". The `g6` command line switches as before. (#30)
- **Desktop notifications on Windows and Linux, off by default.** Turn them on in the Settings dialog's
  Windows or Desktop page. While mdmix is in the tray or minimized, it can tell you when
  the output changes outside mdmix, the G6 disconnects or reconnects, or a lighting effect
  stops with an error. A quick replug suppresses the connection notices. If the replug
  stops a lighting effect, mdmix reports the stopped effect once the G6 is back.
  Direct mode re-enumeration that lasts past the two-second settle period can still
  produce connection notices. Switches made by `g6` stay quiet. Clicking a notification brings back
  the window on desktops that support it. On Wayland, use the tray for background
  notifications because the app can't detect a minimized window there.
