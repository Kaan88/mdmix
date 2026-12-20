# macOS handoff

The starting brief for the session that ports mdmix to macOS, written 2026-12-07 at v0.5.0 (`f/g0-proto`, tagged and
released on GitHub). Windows is done. macOS comes next and Linux after it, and 1.0 ships once all three are done.

> **Update after 0.6.0.** The macOS port shipped in 0.6.0, and work is now on `main`, not `f/g0-proto`. Since 0.6.0 the
> window keeps one running copy per user on macOS, through the toolkit's `single_local` (a lock file and a Unix socket in
> `~/Library/Caches/mdshared-single`): a second start has the running copy show its window, then ends (`--tray` shows nothing; a copy that is quitting is
> waited for) (the old `instance.lock` in the data
> folder is still taken too, so 0.7.0 ends beside it); if the lock can't be taken for another reason, the start goes on and the log says why. That code and the other macOS changes since 0.6.0 have not been compiled yet. Opening at login came after 0.7.0: a
> LaunchAgent (`~/Library/LaunchAgents/io.github.kaan88.mdmix.plist`) through the toolkit's `autostart`, offered only
> from the .app bundle; no real login tried. Linux is next: see `doc/linux.md`. The brief below is kept as it was written.

The current macOS release script builds a DMG and an update zip from the same ad-hoc signed universal
app. The bundle identity and packaging requirements are in [the release contract](update.md).

## Where things stand

- **Repo:** github.com/Kaan88/mdmix. Work branch `f/g0-proto`; GitHub's default branch `main` is far behind and is not
  the base for releases.
- **Licence:** MIT, copyright "Kaan". Releases up to v0.1.0-alpha.2 and the old history remain GPL-2.0-only.
- **Version:** 0.5.0 for every crate, set once as the workspace version in `rust/Cargo.toml`.
- **Checks:** `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` and
  `cargo test --workspace` (about 400 tests) are green on Windows. Count failures by grepping for `FAILED` and
  `panicked`, not by summing the totals.
- **Release on Windows:** `tools/release.ps1` builds the zip and the Inno Setup installer (`installer/mdmix.iss`,
  `tools/setup.ps1`, `tools/common.ps1`) into `dist/`.

## Crates (`rust/`)

| Crate | What it does | macOS status |
|---|---|---|
| `g6-proto` | Wire format, status parsing, curves and per-output memory. Pure Rust. | Should build as is. |
| `g6-device` | HID over `hidapi` (=2.6.7): finds interface 4 (VID 041e, PID 3256), sends reports, answers queries with an accept predicate. Unplug detection is a hidapi enumeration. | hidapi uses IOHidManager on macOS. Check whether interface 4 is found by `interface_number` there (on macOS it can be -1; you may need to match on usage page/usage instead). Check whether exclusive access or Input Monitoring permission is needed. |
| `g6-osaudio` | OS audio. Windows only today: `win.rs` (Core Audio: endpoints, volume, mute, balance, meter, formats), `win_settings.rs` (IPolicyConfig: default endpoint, device format, speaker setup), `win_stream.rs` (speaker test and Voice Morph test audio), `win_desktop.rs` (tray, Run key). `lib.rs` has `#[cfg(not(windows))]` stubs. `settings.rs` holds the platform-independent logic behind traits (`SpeakerEndpoint`, `FormatEndpoint`), which is judged by reading back. | Needs a `mac_*` backend: CoreAudio (`AudioObjectGetPropertyData`/`SetPropertyData`) for volume, mute, balance, default device, nominal sample rate/format and a level meter; a menu-bar item (NSStatusItem) for the tray; a LaunchAgent or SMAppService for start at login. |
| `g6-cli` | The `g6` command. Volume and mute flags go through `os_volume.rs` to g6-osaudio. | Builds once g6-osaudio has macOS implementations or refusals. |
| `g6-gui` | The window. winit 0.30.13 + softbuffer 0.4.8 (the macOS target deps are already in `Cargo.toml`) and the owner's toolkit markdown-shared-rs, pinned to rev 1d01634 (7613c96 when this handoff was written). Single instance: `mdshared_app::single_mutex`, which is Windows only. Icons: `assets/mdmix.ico`, `assets/mdmix-tray.ico`, and 1024 px PNG sources. `build.rs` embeds the exe icon with rc.exe and skips other targets. | Needs a single-instance mechanism, an .icns made from the 1024 PNG, a menu-bar icon (template image), and the window chrome checked (the custom title bar was drawn for Windows). |
| `g6-testui` | A test UI helper. | Check that it builds. |

## What to do, in order

1. **Build:** run `cargo build --workspace` on the Mac and list every compile error. Fix them by gating Windows code
   or adding stubs, without changing Windows behaviour.
2. **HID:** check that `g6 --status` reads the G6 on macOS. Read-only is always allowed. Write nothing to the G6
   unless the owner asks for that exact change.
3. **CoreAudio backend:** volume, mute, balance, default device, the meter and Audio Quality (sample rate and bit
   depth). Speaker layout on macOS is Audio MIDI Setup's "Configure Speakers" (the channel layout property); decide
   with the owner whether it is in scope. Keep the read-back rule: judge a write by reading it back, never by the
   return code alone.
4. **GUI on macOS:**
   - the window and its chrome;
   - a menu-bar item that does what the Windows tray does (Speakers/Headphones, Open, Quit);
   - close or minimize to the menu bar;
   - start at login;
   - a single instance;
   - the app icon.
   - Settings → Windows needs a macOS counterpart.
5. **Packaging:** a `.app` bundle with Info.plist, the icon and a version, in a DMG. No signing unless the owner sets up
   an Apple Developer ID; if not, document the Gatekeeper workaround (right-click Open, or `xattr -d`).
6. **Release:** extend the release scripts or add `tools/release-macos.sh`, then publish as a 0.x release. Bump the
   version only when the owner asks.

## Rules

These are the owner's standing instructions:

- **Git:** push only when the owner says "push". Commit on feature branches (`f/...`) in their own worktrees; merge
  into `f/g0-proto`.
- **Agents:** one builder per branch. Reviews are Opus at high effort and read-only. The same builder fixes the
  findings; run a second review only if one was high severity.
- **The G6:** never write to it unasked; `g6 --status` is fine. Never touch its firmware.
- **The OS:** builders don't change OS audio settings or play sound while they work. Tests never open a device;
  use fakes.
- **Dependencies:** none new without asking. That includes macOS crates such as `objc2`, `core-foundation` or
  `coreaudio-sys`, so propose them first. hidapi, winit and softbuffer are already in.
- **Files:** delete files only with the owner's OK.
- **CLI:** flags, values, defaults, `--json` keys and the profile format stay unchanged. Every GUI control maps to
  exactly one CLI flag.
- **Matching Command:** Sound Blaster Command is the behavioural reference. Use its preset names; never guess them.
  No Creative art, logos or binaries in the repo.
- **Design:** the owner will guide the GUI design later, so keep layout changes for macOS to what the platform
  needs.
- **Commits:** end every commit message with the `Co-Authored-By` line for the model that wrote it.

## References

- `doc/protocol.md`: the G6 protocol, from the owner's captures (`payloads/raw/`).
- `doc/parity.md`: behaviour of Sound Blaster Command, and how mdmix matches it.
- `doc/gui-audit.md`: the GUI on the toolkit, with the gaps listed.
- `doc/linux.md`: notes for the later Linux port.
- `CLAUDE.md`: repo rules for agents.

## Not verified on Windows

- Per-channel volume (`-channels Left/Right`) and monitoring volume through the CLI.
- The meter reconnecting after an unplug, and speaker-test cancelling.
- The tray grace period at sign-in.
- Audio Quality and default-device read-back on the real G6.
