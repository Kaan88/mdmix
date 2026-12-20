Changes since 0.7.0 (not released yet).

## What's new

- **Start at sign-in:**
  - macOS has it too: "Open at login" and "Start hidden" in Settings > macOS, when mdmix runs from its app bundle.
  - An entry turned off in Task Manager's Startup apps (or the desktop's own list) now shows as off, and turning it on in mdmix takes that back. Entries made by earlier versions and by the installer keep working.
- **One running copy (macOS and Linux):** starting mdmix a second time shows the window of the copy that runs, also when it is hidden in the tray. A start at sign-in leaves it as it is.
- **Linux:**
  - Closing (or hiding) the window while it is tiled to a half or a quarter of the screen no longer makes that its size at the next start.
  - The tray icon comes back by itself when the desktop's shell restarts, and a busy shell no longer holds the window up.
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
