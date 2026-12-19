# Release and update contract

mdmix's release packages contain the inputs for an updater built on `mdshared_app::updater`.
Checking, prompting, installing and restarting from the app are follow-up work.

## Release assets

| System | Files in a release |
|---|---|
| Windows x64 | `mdmix-<version>-windows-x64-setup.exe`, `mdmix-<version>-windows-x64.zip`, and the updater's `g6-gui.exe` and `g6.exe`. All three packages take the executables from the same build. |
| macOS 13+ | `mdmix-<version>-macos.dmg` and the updater's `mdmix-<version>-macos-universal.zip`, for Apple Silicon and Intel. Both contain the same `mdmix.app`. |
| Linux x86_64 | `mdmix-<version>-linux-x64.tar.gz`, the updater's `mdmix-<version>-linux-x86_64.AppImage`, and `50-soundblaster-x-g6.rules` and `INSTALL-udev.txt` alongside the image. The AppImage build checks for glibc 2.31 or older. The tarball uses Ubuntu 22.04 as before. |
| All | `mdmix-update.txt` for Windows and Linux, `mdmix-update-macos.txt` for macOS, and `SHA256SUMS.txt` for every other asset. |

The macOS update zip holds `mdmix.app` at its root. Its bundle ID is `io.github.kaan88.mdmix`, its
main executable is `Contents/MacOS/mdmix`, and `Contents/MacOS/g6` is bundled with it. Both plist
version keys, `CFBundleShortVersionString` and `CFBundleVersion`, use the workspace version. The
helper and app are ad-hoc signed. The build extracts the zip with `ditto` and checks the signature.

In the AppImage, `AppRun` links directly to `usr/lib/mdmix/g6-gui`. The GUI process handles CLI
dispatch before logging or GUI startup. A launch through a link named `g6` passes every argument to
the packed CLI. With other launch names, a leading `--cli` is consumed and the rest go to the CLI.
Both paths use `exec` so the CLI supplies the exit status.

## Manifest and channel

Set `updater::App::manifest_url` to
`https://github.com/Kaan88/mdmix/releases/latest/download/mdmix-update.txt`. The toolkit changes
the filename to `mdmix-update-macos.txt` on macOS. Use `env!("CARGO_PKG_VERSION")` as the running
version, `engine: Some("g6")` for the Windows companion convention, and `extras: &[]`. The
toolkit ignores the engine on Linux and macOS, where it is inside the package. The production
transport should make unauthenticated HTTPS requests and accept only HTTPS redirects.

GitHub's `latest` selects a published full release. A missing manifest (for example, when the
latest stable release predates these assets) is a failed check. Drafts and published prereleases
stay out of the default channel. The toolkit compares versions by SemVer precedence, so a newer
prerelease may be offered through an explicit test override. The tag workflow verifies the
version and uploads a draft. A tag with a prerelease suffix also gets the prerelease flag. A
person reviews the files and publishes the draft. A manual workflow run produces artifacts.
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
| Windows Inno, per-user | Yes in a writable directory. Replace `g6-gui.exe` and `g6.exe` through the guarded session. |
| Windows Inno, all-users in Program Files | A normal launch lacks write access. On `InstallerRequired`, offer a link to download the current Setup and tell the user to quit mdmix and run it with the same scope. |
| Windows zip | Yes when extracted to a writable directory outside Cargo's output. For a protected directory, offer the zip and ask the user to replace the pair manually or move the extracted copy to a writable location. |
| macOS copy in `/Applications` | Yes if the account can replace the bundle and write beside it. With a protected copy, point to the DMG and ask the user to quit and replace the app manually. |
| macOS translocated or opened from the DMG | Ask the user to copy mdmix into Applications, quit and open the installed copy. Use `bundle::running_blocker()` to explain the reason. |
| Linux AppImage | Yes when the toolkit can verify the running Type 2 image and the account can replace it in its folder. Unsupported mount or runtime layouts, restricted `/proc` or write permissions can block it. Offer the new AppImage for manual replacement in that case. |
| Linux tar.gz | Offer the tarball for manual replacement. A plain Linux executable has no AppImage to replace. |

Use `updater::Guarded` from the start of the process for Windows and macOS update writes and
cleanup. Keep the session through the download. A busy installation can be retried after the
other copy finishes. For a changed installation, ask the user to reopen the app. On Linux
`installed_files` uses the toolkit's runtime check, which includes resolving `AppRun` to the
running executable. `APPIMAGE` alone is insufficient. Use the toolkit's AppImage update and
relaunch paths so the new process starts from the image on disk.

### Inno Setup and the installed version

The per-user uninstall entry is
`HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{E6987463-1EB4-4632-8AD3-F59A4EEA153F}_is1`.
Set `App::uninstall_key` to that entry only when its `InstallLocation` matches the running
executable's directory. Use `None` for a zip or other unrecognized copy. The toolkit checks that
`DisplayVersion` exists and tries to update it after both executables are swapped. If the write
fails or the key is absent, Installed Apps continues to show the version last written by Setup.
The toolkit changes only `DisplayVersion`; it leaves Setup's numeric version fields and uninstall
log in place. All-users Setup owns the corresponding HKLM entry.

Uninstall still removes both executables at their logged paths. Setup's uninstall rules also
remove the updater's `.lck`, `.new` and `.old` files by name. Quit mdmix and any running `g6`
first. Later Setup runs with the same scope and path use the same AppId, replace both executables
and refresh Installed Apps from Setup's version. Because the files use `ignoreversion`, an older
Setup can also overwrite a newer pair. Use the current Setup for manual upgrades.
[Inno Setup's AppId rules](https://jrsoftware.org/inno-setup/documentation/topic_setup_appid.htm)

## Integrity and limits

HTTPS authenticates the release host. The toolkit checks the stated byte count where present and
the SHA-256 before replacing a payload. The manifest and payloads come from the same release and
have no separate signature. An attacker who controls the release can change both. The toolkit's
macOS updater also checks the bundle ID and the ad-hoc code signature. That seal
verifies bundle integrity and provides no publisher identity, Developer ID or notarization.

The guarded paths lock and recheck installation identity. Windows rolls back earlier swaps on a
reported companion failure, but the two executables are replaced individually. An interruption
between replacements can leave a mixed pair. The updater swaps macOS bundles and Linux images as
units where the filesystem supports exchange. The toolkit may fall back to two renames where
exchange is unavailable. None of these checks defend against arbitrary writes by the same account.

## Local verification

1. Gather the release payloads for one workspace version in a scratch directory. With Python
   3.11 or newer, run `python3 tools/write-update-manifests.py DIR`, then repeat with `--check`.
   For tagged payloads, pass `--tag v<version>` to check the tag against the workspace version.
2. From `rust/`, set `MDMIX_RELEASE_DIR` to the absolute directory and run
   `cargo test -p g6-gui --test release_manifest` to parse both production manifests with the
   toolkit and check the referenced files. Without the variable, the test generates its own
   fixture files. Run `sha256sum -c SHA256SUMS.txt` from the collected release directory when
   the workflow has produced the checksum list.
3. To smoke-test a built AppImage without the window or device, run it with `--cli --version` and
   run `--version` through a temporary link named `g6`. CI uses
   `APPIMAGE_EXTRACT_AND_RUN=1` for both and checks the exit code of an invalid CLI option.
4. After the updater is wired, put the newer payloads on a locally trusted HTTPS test server
   and use the writer's `--download-base https://localhost:PORT/path` to generate test manifests.
   In a disposable install of the previous version, set the proposed `MDMIX_UPDATE_MANIFEST`
   override to the full HTTPS URL for that platform's manifest. The toolkit honors it in debug
   builds and in release builds only after an explicit opt-in such as a future
   `--install-update`. Exercise the offer and verify the installed payloads and the version after
   restart. Try a corrupt file, a protected folder and a same-version manifest. On Windows,
   verify both binaries, Installed Apps, a later Setup run and uninstall in a disposable VM.
