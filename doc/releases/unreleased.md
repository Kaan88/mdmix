mdmix, changes since 0.7.0 (not released yet). Rename this file to `v<version>.md` when it is tagged. Unofficial and not affiliated with Creative.

**Not yet tried on a real G6.** These changes are tested with fake devices only. How the G6 behaves at its headphone jack was recorded on a real one.

## What's new since 0.7.0

- **The window:**
  - It follows an output switched outside it. Unplug the headphones and the G6 moves to Speakers by itself; the window now shows that within about a second and a half, with the output's own EQ and SBX, also while a lighting effect runs. It says "The G6 switched to Speakers." and changes nothing on the G6. A change you make just then, meant for the output left (EQ, SBX and its levels), is not sent to the new one. (#31)
  - Switching the output mutes playback for a moment, so a jump in volume between Speakers and Headphones isn't heard. Playback is unmuted as soon as the G6 reports the new output, and also when the switch fails or the window closes. If mdmix is killed or the G6 is unplugged in that moment, it unmutes the next time it finds the G6, also after a restart. Playback you muted before the switch stays muted, and so does a mute you click in the window during it. Limit: a mute made in the system's mixer or with a media key during that moment can't be told from mdmix's own, so it is undone; so is one made after mdmix was killed in that moment and before its next start. Turn it off in the settings dialog, Device, "Mute while switching output". The `g6` command line switches as before. (#30)
