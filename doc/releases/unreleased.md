mdmix is a control panel and command-line tool for the Creative Sound BlasterX G6. Unofficial and
not affiliated with Creative.

## What's new since 0.7.0

- **Release packages**
  - Windows releases include the two raw executables used by the updater alongside the installer
    and portable zip. Setup's uninstaller removes the temporary updater files too.
  - macOS releases include a universal zip of the ad-hoc signed app alongside the DMG.
  - Linux releases build the AppImage in CI with a glibc 2.31 baseline. Both ways to run the CLI
    still work, through a link named `g6` or by passing `--cli` first.
  - Release manifests list the update downloads and their hashes. The app's update check and
    install controls are follow-up work. See [the release contract](../update.md).
