# Release and update contract

Settings → Updates shows the running version, the automatic-check switch and the last result
this session. **Check now** works with **Check automatically** off. With the switch on, the first check
runs shortly after launch, including hidden starts, and subsequent checks run about every 24
hours, using elapsed wall time to catch up after sleep. Failed checks retry after about 5, 15,
and 60 minutes, then daily. mdmix remembers the time of the last successful check. Background failures stay in the log and the
Updates page. A manual failure says “Could not check for updates. Try again in a moment.”

The banner offers **Update**, **Release notes**, and **Later**. Later defers that version
until the next launch or a manual check. Settings also offers the available update.
A copy that needs a manual update shows **Open the download page**
and explains why. Both browser buttons open the fixed mdmix releases page.

On Update, mdmix downloads and verifies the files in memory while the window, device and Quit
keep working. The banner and Settings both show when a download is in progress. Quitting during
the download or worker drain discards the update before any files are replaced. A verified download waits for any open sound test or file chooser to finish. After verification,
mdmix ends active gestures, flushes pending values and waits up to 25 seconds for the worker to
finish accepted writes, undo any playback mute owed after an output switch, and restore the
lighting colour. Quit is available during that wait.
On timeout, mdmix cancels the update, keeps the window usable and waits for the existing worker
to exit before bringing back the device controls. Only a guarded swap already in progress blocks ordinary Quit. Restart closes desktop notifications, and a request to open the window during shutdown makes a hidden restart visible.
On a swap failure, mdmix starts the worker again and reads the device. It resumes an effect only if
the effect was running or already waiting for a device read. On success, mdmix saves the current
page, window geometry and effect preferences, drops the old single-instance guard, and
starts the updated executable, bundle or AppImage at the same installed path. The update restart
replaces any pending ordinary restart and waits for the old instance lock, including from the tray. A hidden
window restarts hidden when the tray is available. The normal device read resumes the
saved lighting effect, subject to the device's light setting. Both normal startup and recovery
after a failed update load the saved Mute while switching output preference and check
muted-for-switch.txt for an unmute still owed. Existing sign-in entries
keep using the installed path.

## Release assets

| System | Files in a release |
|---|---|
| Windows x64 | `mdmix-<version>-windows-x64-setup.exe`, `mdmix-<version>-windows-x64.zip`, and the updater's `g6-gui.exe` and `g6.exe`. All three packages take the executables from the same build. |
| macOS 13+ | `mdmix-<version>-macos.dmg` and the updater's `mdmix-<version>-macos-universal.zip`, for Apple Silicon and Intel. Both contain the same `mdmix.app`. |
| Linux x86_64 | `mdmix-<version>-linux-x64.tar.gz`, the updater's `mdmix-<version>-linux-x86_64.AppImage`, and `50-soundblaster-x-g6.rules` and `INSTALL-udev.txt` alongside the image. The AppImage build checks for glibc 2.31 or older. The tarball uses Ubuntu 22.04 as before. |
| All | `mdmix-update.txt` for Windows and Linux, `mdmix-update-macos.txt` for macOS, and `SHA256SUMS.txt` for every other asset. |

The macOS update zip holds `mdmix.app` at its root. Its bundle ID is `io.github.kaan88.mdmix`, its
main executable is `Contents/MacOS/mdmix`, and `Contents/MacOS/g6` is bundled with it. The licence
and third-party notices are in `Contents/Resources`. Both plist
version keys, `CFBundleShortVersionString` and `CFBundleVersion`, use the workspace version. The
helper and app are ad-hoc signed. The build extracts the zip with `ditto` and checks the signature.

In the AppImage, `AppRun` links directly to `usr/lib/mdmix/g6-gui`. The GUI process handles CLI
dispatch before logging or GUI startup. A launch through a link named `g6` passes every argument to
the packed CLI. With other launch names, a leading `--cli` is consumed and the rest go to the CLI.
Both paths use `exec` so the CLI supplies the exit status. The GUI binary loads first, so
AppImage CLI launches need its shared libraries, including fontconfig and X11. Use the
tarball's `g6` on headless systems without those libraries. The AppImage build logs the
ELF `NEEDED` entries for both binaries. Its licence and notices are in `usr/share/mdmix`.

## Manifest and channel

Set `updater::App::manifest_url` to
`https://github.com/Kaan88/mdmix/releases/latest/download/mdmix-update.txt`. The toolkit changes
the filename to `mdmix-update-macos.txt` on macOS. Use `env!("CARGO_PKG_VERSION")` as the running
version and `extras: &[]`. On Windows the app sets `engine: Some("g6")` at launch only
when `g6.exe` is beside the GUI. A GUI-only copy checks and updates as a single file.
Startup never restores a missing companion. Linux and macOS carry the CLI inside their package. The production
transport should make unauthenticated HTTPS requests and accept only HTTPS redirects.

GitHub's `latest` selects a published full release. A missing manifest (for example, when the
latest stable release predates these assets) is a failed check. Drafts and published prereleases
stay out of the default channel. The toolkit compares versions by SemVer precedence, so a newer
prerelease may be offered through an explicit test override. The tag workflow verifies the
version and uploads a draft. A tag with a prerelease suffix also gets the prerelease flag. A
person reviews the files and publishes the draft. The workflow refuses an existing release for
the tag and checks the draft's uploaded assets against the checksum list. A manual run produces artifacts.
[GitHub's latest-release rules](https://docs.github.com/en/rest/releases/releases#get-the-latest-release)

The manifests are UTF-8 text in toolkit format 1. This is an illustrative Windows entry with
example hashes and size.

```text
manifest: 1
version: 0.8.0
windows-x86_64.asset: g6-gui.exe
windows-x86_64.url: https://github.com/Kaan88/mdmix/releases/download/v0.8.0/g6-gui.exe
windows-x86_64.sha256: 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
windows-x86_64.size: 12345678
windows-x86_64.engine.url: https://github.com/Kaan88/mdmix/releases/download/v0.8.0/g6.exe
windows-x86_64.engine.sha256: fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210
```

`linux-x86_64` names the AppImage. `macos-aarch64` and `macos-x86_64` both name the same universal
zip, with the same URL, hash and size. Payload URLs use the exact release tag. The size is in
bytes. The format has no companion size key. The writer checks that `g6.exe` fits the toolkit's
128 MiB download cap, and the manifest carries its SHA-256. Free-form release notes stay in
GitHub's release description. The pinned parser at `6aef65ec` is identical to the parser at
`1641f1e3`, including `P.size`, which older toolkit versions reject.

## Which copies can update

| Install | In-place update and fallback |
|---|---|
| Windows Inno, per-user | Yes in a writable directory. The guarded session replaces the GUI and the companion when present. |
| Windows Inno, all-users in Program Files | A normal launch lacks write access. On `InstallerRequired`, offer a link to download the current Setup and tell the user to quit mdmix and run it with the same scope. |
| Windows zip | Yes when extracted to a writable directory outside Cargo's output. For a protected directory, point to the current Windows zip for manual replacement. |
| macOS copy in `/Applications` | Yes if the account can replace the bundle and write beside it. With a protected copy, point to the DMG and ask the user to quit and replace the app manually. |
| macOS translocated or opened from the DMG | Ask the user to copy mdmix into Applications, quit and open the installed copy. Use `bundle::running_blocker()` to explain the reason. |
| Linux AppImage | Yes when the toolkit can verify the running Type 2 image and the account can replace it in its folder. Unsupported mount or runtime layouts, restricted `/proc` or write permissions can block it. Offer the new AppImage for manual replacement in that case. |
| Linux tar.gz | Offer the tarball for manual replacement. A plain Linux executable has no AppImage to replace. |

mdmix captures a single `updater::Guarded` session on launch and keeps it through the download.
Startup cleanup and installed-version recording run only for an eligible primary GUI instance.
Before replacing files, mdmix prepares an update record in its settings folder and
publishes it after a successful swap. An interruption before publication can leave
backups that require manual cleanup. Startup checks
the record and the identity and contents of each retired copy before removing it. A copy
still in use is kept for a later try. mdmix keeps the retired copy if the installed path
is missing.

If an unrecognized file or directory with an updater suffix is beside mdmix, Update asks
you to move it away. This includes a Finder-created `mdmix.app.zip` and files left by an
interrupted update that mdmix cannot identify. Leave the installed files in place.
On macOS, the toolkit handles an empty ordinary `.update-lock` file. If the hidden
file beside the bundle has contents or is a different kind of file, mdmix asks you
to move it away once no update is running.
The same checks run again before installation. If mdmix cannot save the update record,
it leaves the current installation in place.

Companion recovery is left to an explicit Update. A busy installation can be retried after the
other copy finishes. For a changed installation, ask the user to reopen the app. On Linux
`installed_files` uses the toolkit's runtime check, which includes resolving `AppRun` to the
running executable. `APPIMAGE` alone is insufficient. Use the toolkit's AppImage update and
relaunch paths so the new process starts from the image on disk. An in-place AppImage update
keeps the old filename, including any version in it. On Windows, a running or locked `g6.exe`
makes Update ask the user to close it before trying again. A process still using `g6.exe.old`
from an earlier update can block the next one until it exits.

### Inno Setup and the installed version

The per-user uninstall entry is
`HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{E6987463-1EB4-4632-8AD3-F59A4EEA153F}_is1`.
Set `App::uninstall_key` to that entry only when its `InstallLocation` matches the running
executable's directory. mdmix reads the path as UTF-16 from the registry. Both paths are
canonicalized after dropping trailing separators, so a
verbatim path prefix or trailing backslash does not change the match. Use `None` for a zip or
other unrecognized copy. The toolkit checks that
`DisplayVersion` exists and tries to update it after both executables are swapped. If the write
fails or the key is absent, Installed Apps continues to show the version last written by Setup.
The toolkit changes only `DisplayVersion`; it leaves Setup's numeric version fields and uninstall
log in place. All-users Setup owns the corresponding HKLM entry. An in-place Windows update
refreshes the executables. Setup or a fresh zip refreshes the accompanying README, licence and
third-party notices.

Uninstall removes both executables at their logged paths, the updater lock and any leftover
write probe. The app handles updater leftovers. Uninstall leaves files ending in `.old` or
`.new`. If you choose to remove settings and logs, uninstall keeps saved profiles and other
files outside its list of mdmix data files. Silent uninstall keeps settings and logs.
Quit mdmix and any running `g6`
first. Later Setup runs with the same scope and path use the same AppId, replace both executables
and refresh Installed Apps from Setup's version. Because the files use `ignoreversion`, an older
Setup can also overwrite a newer pair. Use the current Setup for manual upgrades.
[Inno Setup's AppId rules](https://jrsoftware.org/inno-setup/documentation/topic_setup_appid.htm)

## Integrity and limits

Update replaces the installed `g6.exe` beside the Windows app when present, or the entire macOS app bundle, including files you changed or added there.

HTTPS authenticates the release host. A damaged download is reported as “The download was damaged. Try again.”
The log records the technical reason. The toolkit checks the stated byte count where present and
the SHA-256 before replacing a payload. The manifest and payloads come from the same release and
have no separate signature. An attacker who controls the release can change both. The toolkit's
macOS updater also checks the bundle ID and the ad-hoc code signature. That seal
verifies bundle integrity and provides no publisher identity, Developer ID or notarization.

The guarded paths lock and recheck installation identity. The macOS bundle identity check is
included in the toolkit pinned at `1641f1e3`. Windows tries to roll back earlier swaps on a
reported companion failure, but the two executables are replaced individually. An interruption
between replacements can leave a mixed pair. The updater swaps macOS bundles and Linux images as
units where the filesystem supports exchange. mdmix requires exchange on macOS. Linux follows
the toolkit's AppImage replacement rules. The updater checks the folder before handing off
to the toolkit, whose final filesystem operations still use names. Avoid changing files in
the installation folder while an update is being installed.

## Local verification

1. Gather the release payloads for one workspace version in a scratch directory. With Python
   3.10 or newer, run `python3 tools/write-update-manifests.py DIR`, then repeat with `--check`.
   For tagged payloads, pass `--tag v<version>` to check the tag against the workspace version.
2. From `rust/`, set `MDMIX_RELEASE_DIR` to the absolute directory and run
   `cargo test -p g6-gui --test release_manifest` to parse both production manifests with the
   toolkit and check the referenced files. Without the variable, the test generates its own
   fixture files. Run `sha256sum -c SHA256SUMS.txt` from the collected release directory when
   the workflow has produced the checksum list.
3. To smoke-test a built AppImage without the window or device, run it with `--cli --version` and
   run `--version` through a temporary link named `g6`. CI uses
   `APPIMAGE_EXTRACT_AND_RUN=1` for both and checks the exit code of an invalid CLI option.
4. On Windows, run `cargo test -p g6-gui a_running_copy_updates_both_executables` from `rust/`.
   It runs a copied debug test executable from a scratch folder and supplies a manifest and
   payloads through an in-process transport. The test covers a bad companion hash, a running
   companion after download and a companion that appears during a GUI-only download. It
   exercises both a GUI-only swap and a swap that launches both replacement executables,
   all without a window or an Installed Apps entry.
5. For a full HTTPS and GUI test, build an older debug version and copy it out of Cargo's
   output into a disposable install layout (both executables on Windows, an app bundle on
   macOS, or an AppImage on Linux). Serve a newer release's payloads over HTTPS with a
   certificate that the system already trusts. Generate the manifests with
   `--download-base https://HOST:PORT/path`. Set `MDMIX_UPDATE_MANIFEST` in the older debug
   process's environment to the full URL of its platform manifest before opening that copy.
   Use Settings → Updates → Check now, press Update, and verify the new version and window state
   after restart. Repeat with a corrupt payload, a protected folder and a same-version manifest.
   A normal release build uses the production manifest. For Windows Installed Apps, also try
   Setup, update, reinstall and uninstall in a disposable VM.
