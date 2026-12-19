mdmix, changes since 0.7.0 (not released yet). Rename this file to `v<version>.md` when it is tagged. Unofficial and not affiliated with Creative.

**Not yet tried on a real G6.** These changes are tested with fake devices only. How the G6 behaves at its headphone jack was recorded on a real one.

## What's new since 0.7.0

- **The window:**
  - It follows an output switched outside it. Unplug the headphones and the G6 moves to Speakers by itself; the window now shows that within about a second and a half, with the output's own EQ and SBX, also while a lighting effect runs. It says "The G6 switched to Speakers." and changes nothing on the G6. (#31)
  - Switching the output mutes playback for a moment, so a jump in volume between Speakers and Headphones isn't heard. Playback is unmuted as soon as the G6 reports the new output, and also when the switch fails or the window closes. Playback you muted yourself stays muted. Turn it off in the settings dialog, Device, "Mute while switching output". The `g6` command line switches as before. (#30)
