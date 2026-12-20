Changes since 0.7.0 (not released yet).

## What's new

- **Start at sign-in:**
  - macOS has it too: "Open at login" and "Start hidden" in Settings > macOS, when mdmix runs from its app bundle.
  - An entry turned off in Task Manager's Startup apps (or the desktop's own list) now shows as off, and turning it on in mdmix takes that back. Entries made by earlier versions and by the installer keep working. An update by the installer leaves mdmix off if you turned it off, in mdmix or in Task Manager, and uninstalling takes Task Manager's note of it along.
- **Speaker icons:** the volume and mute icons are the shared toolkit's now, a little larger.
- **Frosted lists:** with the Mica or Acrylic backdrop on, a dropdown's list shows the page under it blurred, like the sidebar and the title row. Without a backdrop, and wherever the system can't show one (Linux always), it stays plain.
- **Starting mdmix while it quits** opens it again, on every system. On Windows both copies ended before.
- **One running copy (macOS and Linux):** starting mdmix a second time shows the window of the copy that runs, also when it is hidden in the tray, minimised or on another desktop. A start at sign-in leaves it as it is. An older version that still runs is told of in the log: quit it first.
- **Linux:**
  - Closing (or hiding) the window while it is tiled to a half or a quarter of the screen no longer makes that its size at the next start.
  - The tray icon is put up when the desktop's shell starts after mdmix or restarts, and waiting for a slow shell no longer delays the window at the start. If the icon is gone for five seconds, a window hidden in it opens.
  - A click on the tray icon hides the window on Wayland too, when it is in front.
  - "Start in the tray" works on Wayland: the window no longer opens for such a start.
- **Toolkit:** markdown-shared-rs moved to `1641f1e`.
