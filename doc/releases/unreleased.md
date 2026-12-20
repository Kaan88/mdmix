mdmix, changes since 0.7.0 (not released yet). Rename this file to `v<version>.md` when it is tagged. Unofficial and not affiliated with Creative.

**Not yet tried on a real G6.** These changes are tested with fake devices only. How the G6 behaves at its headphone jack was recorded on a real one.

## What's new since 0.7.0

- Windows uninstall keeps saved profiles, personal files and copies ending in `.old` or `.new`, even if you choose to delete mdmix settings and logs.
- Settings shows automatic update checks as off for the session if mdmix could not read its settings. You can still check by hand.

- **The window:**
  - A window hidden in the tray or minimized no longer keeps the processor busy waiting to draw. On Wayland,
    hiding the window releases a slider still in hand.
  - If mdmix cannot read its settings, it tells you when the window opens. Automatic update checks and settings
    saves pause for that session, so the saved settings are preserved.
  - It follows an output switched outside it. Unplug the headphones and the G6 moves to Speakers by itself; the window now shows that within about a second and a half, with the output's own EQ and SBX, also while a lighting effect runs. It says "The G6 switched to Speakers." and changes nothing on the G6. A change you make just then, meant for the output left (EQ, SBX and its levels), is not sent to the new one. (#31)
  - Switching the output mutes playback for a moment, so a jump in volume between Speakers and Headphones isn't heard. Playback is unmuted after the new output settles and its saved settings are restored, and also when the switch fails or the window closes. If mdmix is killed or the G6 is unplugged in that moment, it unmutes the next time it finds the G6, also after a restart. Playback you muted before the switch stays muted, and so does a mute you click in the window during it. Limit: a mute made in the system's mixer or with a media key during that moment can't be told from mdmix's own, so it is undone; so is one made after mdmix was killed in that moment and before its next start. Turn it off in the settings dialog, Device, "Mute while switching output". (#30)
  - The whole window can be used from the keyboard. Tab and Shift+Tab go through every control: the sidebar (output, mute, volume, pages), the page, and the Settings button. Before, only sliders, switches and some buttons were reached.
    - Enter or Space presses a button, opens a page, a gear, a dropdown or the colour picker, and picks a colour swatch.
    - In a dropdown the arrows, Home and End move, Enter picks and Escape closes.
    - Left and Right change a choice such as the output or the mic boost, one step for each press. A held key changes it once, so the output doesn't flip back and forth. Where nothing is chosen yet, Enter picks the first.
    - The arrows also move along the sidebar's pages and a row of colour swatches.
    - A control stays focused through a status read or a reconnect of the G6, and when you switch to another window and back.
    - Held arrows cannot take over a slider gesture or edit a picker or Settings form that opened after the press. Settings opens immediately and releases any slider still held by the mouse.
    - A button you clicked has no focus ring. A slider you clicked has one, as the arrow keys move it, until you click elsewhere or leave the window.
  - Cancelling the colour picker keeps Undo from bringing back an already-sent preview. Screen readers follow the adjusted colour axis, identify the endpoint behind its gear, and can still read the disabled Update button during a check.
  - A lighting effect or a saved lighting profile chosen while the G6 is away is refused with a message, not sent later.
  - Tab starts at the control you clicked last, and the page scrolls to the control in focus.
  - With the Mica or Acrylic backdrop on, a dropdown's list shows the page under it blurred, like the sidebar and the title row. Without a backdrop, and wherever the system can't show one (Linux always), it stays plain.
  - The volume and mute icons are the shared toolkit's now, a little larger.
  - The title row no longer shows the firmware version beside "mdmix". It is still in Settings > Device and in the Profiles page's Device status.
  - The Mixer fits the smallest window (760 x 600): Playback and Monitoring side by side, Recording under them, and all the faders, readings and Mute buttons in view. The groups are as high as the window allows, down to a limit, and up to the height they had. A larger window shows the groups as before, except that where all three now fit on one line (the default window, 1180 x 780) they share it, and a strip without a level no longer has its "no meter" words over the fader's end.
  - In Settings > Device, Firmware, Connection and Transport are plain information (label and value in normal text, no greyed-out box) and not something to click.
- **Starting mdmix while it quits** opens it again. On Windows both copies ended before. In two cases it doesn't, and you start it again once it is gone:
  - macOS: you click its icon in the Dock while it quits.
  - Windows: the copy that quits is still the old 0.7.0.
- **One running copy (macOS and Linux):** starting mdmix a second time shows the window of the copy that runs, also when it is hidden in the tray, minimised or on another desktop. A start at sign-in leaves it as it is. An older version that still runs is told of in the log: quit it first.
- **Start at sign-in:**
  - macOS has it too: "Open at login" and "Start hidden" in Settings > macOS, when mdmix runs from its app bundle.
  - An entry turned off in Task Manager's Startup apps (or the desktop's own list) now shows as off, and turning it on in mdmix takes that back. Entries made by earlier versions and by the installer keep working. An update by the installer leaves mdmix off if you turned it off, in mdmix or in Task Manager, and uninstalling takes Task Manager's note of it along.
- **Linux:**
  - Closing (or hiding) the window while it is tiled to a half or a quarter of the screen no longer makes that its size at the next start.
  - The tray icon is put up when the desktop's shell starts after mdmix or restarts, and waiting for a slow shell no longer delays the window at the start. If the icon is gone for five seconds, a window hidden in it opens.
  - A click on the tray icon hides the window on Wayland too, when it is in front.
  - Quitting takes the window off the screen at once on Wayland too. It could stand there frozen for a few seconds.
  - "Start in the tray" works on Wayland: the window no longer opens for such a start.
- **Toolkit:** markdown-shared-rs moved to `1641f1e`.
- **Release packages**
  - Windows releases include the two raw executables used by the updater alongside the installer
    and portable zip. Setup's uninstaller removes the temporary updater files too.
  - macOS releases include a universal zip of the ad-hoc signed app alongside the DMG.
  - Linux releases build the AppImage in CI with a glibc 2.31 baseline. Both ways to run the CLI
    still work, through a link named `g6` or by passing `--cli` first.
  - Release manifests list the update downloads and their hashes. See [the release contract](../update.md).
- **Updates.** mdmix checks shortly after launch and about daily, even in the tray. Settings → Updates shows the app
  version, Check automatically, Check now and an Update button when a release is available. Later
  defers the notice until the next start or manual check. Copies that need a manual update link to the download page.
  mdmix stays usable during downloads, retries failed checks, and waits for device operations to finish before replacing files.
  The update keeps Mute while switching output and desktop notifications, and checks for an unmute still owed after restarting. The screen reader announces update state changes. Quitting before the swap discards the download.
  mdmix keeps personal files next to the installation, including zipped copies of the macOS app. If a file
  has a name the updater needs, the update asks you to move it away first.
- **Desktop notifications on Windows and Linux, off by default.** Turn them on in the Settings dialog's
  Windows or Desktop page. While mdmix is in the tray or minimized, it can tell you when
  the output changes outside mdmix, the G6 disconnects or reconnects, or a lighting effect
  stops with an error. A quick replug suppresses the connection notices. If the replug
  stops a lighting effect, mdmix reports the stopped effect once the G6 is back.
  Direct mode re-enumeration that lasts past the two-second settle period can still
  produce connection notices. Switches made by `g6` stay quiet. Clicking a notification brings back
  the window on desktops that support it. On Wayland, use the tray for background
  notifications because the app can't detect a minimized window there.
- **Windows accessibility:** UI Automation exposes the pages, control names, values and disabled reasons,
  dropdowns, colour picker and Settings. Status toasts and foreground G6 connection changes are announced politely.
- **Output switches:** saved EQ and SBX are restored only once the G6 confirms the new output. The commands
  `g6 --set-output` and `g6 --toggle-output` check every switch and exit with status 1 if the G6 stays on the
  other output. A switch with saved settings or later options takes a little longer, and silence gives a warning.
- **Quick arrow-key taps:** overlapping reads no longer report a change as failed before its own write is answered.
- **Profiles and Undo:** profile loads restore linked SBX and EQ choices together. Saving uses the last values
  the G6 actually reported and asks you to select an existing JSON file before replacing it. Undo respects the
  output a change was made on. Smart Volume mode and Windows default device choices no longer offer Undo.
