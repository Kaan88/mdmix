Changes since 0.7.0 (not released yet).

## What's new

- **Start at sign-in:**
  - macOS has it too: "Open at login" and "Start hidden" in Settings > macOS, when mdmix runs from its app bundle.
  - An entry turned off in Task Manager's Startup apps (or the desktop's own list) now shows as off, and turning it on in mdmix takes that back. Entries made by earlier versions and by the installer keep working.
- **Frosted lists:** with the Mica or Acrylic backdrop on, a dropdown's list shows the page under it blurred, like the sidebar and the title row. Without a backdrop, and wherever the system can't show one (Linux always), it stays plain.
- **One running copy (macOS and Linux):** starting mdmix a second time shows the window of the copy that runs, also when it is hidden in the tray. A start at sign-in leaves it as it is.
- **Linux:**
  - Closing (or hiding) the window while it is tiled to a half or a quarter of the screen no longer makes that its size at the next start.
  - The tray icon comes back by itself when the desktop's shell restarts, and a busy shell no longer holds the window up.
- **Toolkit:** markdown-shared-rs moved to `1641f1e`.
