# GUI implementation plan (Rust, on mdshared-ui)

This is the plan for building `doc/mockups/01-sbc-sidebar.html` as the real GUI. The mockup and the
"Usability pass" section of `doc/mockups/README.md` are the spec. It extends phase 6 of
`doc/rust-port.md`: the GUI is built on the user's `mdshared-ui` toolkit
(github.com/Kaan88/markdown-shared-rs), not on egui.

Written 2026-11-24. Steps G2, G3 and the G4 pages are built (see their notes under Order of work); the shared slider was
not needed as a new branch (the toolkit's `slider` at the pinned rev is used). The rest has not been built or run yet.

## Rules this plan keeps

From this repository (`CLAUDE.md`, `doc/rust-port.md`):

- Every click and tap writes to the device at once, as SoundBlaster Command does. There is no dry run in the GUI.
  `--dry-run` stays a CLI flag.
- Only command bytes the original Python code sent (now removed, in the git history), checked against `tests/vectors/`. No guessed bytes.
- Device writes during development happen only with the user's permission, one change at a time, read back and
  restored. Reads are always fine.
- The Linux claim/release and the audio-service reload never run on their own. The GUI's Linux USB path asks first.

From markdown-shared-rs (`docs/PLAN.md`, `docs/CI.md`, `docs/next/*`):

- **The G6 app pins a commit** (`rev = "…"`) like mdview and mdedit do. Work that touches both sides goes through a local
  `[patch]` in `.cargo/config.local.toml`, which git ignores.
- **Every addition to the shared crates is opt-in.** Existing callers compile and behave as before, and nothing the
  G6 app needs is linked into `mdview.exe` (the viewer's size, memory and launch-time budget).
- **G6-specific code stays in the G6 repo.** That covers device widgets, pages and icons, among others. Only generic
  widgets go to the shared crates: a slider, and a press-and-hold repeat. Each goes on its own `f/…` branch with
  a `docs/next/<name>.md` entry in the house format: **Built**, **Public API added**, **What each app does**,
  **Run**, **Not verified**, **Release note**.
- **The code is our own:** our own drawings and code, MIT. No bundled fonts, no DLLs beyond the system's, `unsafe`
  only in a `platform` module (here: `g6-osaudio` and `g6-device`'s OS glue).
- **Checks:** `cargo fmt --all --check`, `cargo clippy --release --workspace --all-targets -- -D warnings`, and
  `cargo test --release --workspace` pass before a push, on toolchain 1.99.1. Dependencies are pinned with `=`, the
  way the toolkit pins winit 0.30.13.
- **Report results plainly**, including what was not run. Nothing counts as working on Windows until it has run on
  Windows. The user approves the interface by using it; screenshots and tests don't stand in for that.
- Linux comes after Windows.

## Shape

One Cargo workspace in this repository (`rust/`), (the Python package that stood next to it was removed on 2026-12-07; see G11):

| Crate | Holds | Depends on |
|---|---|---|
| `g6-proto` | Builders, parsers, EQ presets, lighting effects (phase 1 of `rust-port.md`) | nothing |
| `g6-device` | HID through `hidapi`, USB Audio Control through `rusb`, the status query loop | g6-proto |
| `g6-osaudio` | Windows Core Audio: volumes, mutes, meters, the speaker setup. Linux `amixer` later | `windows` |
| `g6-cli` | The `g6` binary | the three above |
| `g6-gui` | The window, the pages, the device worker | the four above, mdshared-ui, mdshared-app |

`g6-gui` uses mdshared-ui for its painter, palettes, chrome, frost, settings form, segments, toast, tooltip,
menu and glyph renderer. mdshared-app gives it the settings file and single-instance hand-over. The window
loop is the app's own, as the editor's is: the shared frame (step 4 of the shared `PLAN.md`) isn't built yet.
When it is, the G6 app is a third real user for its design.

## Page layout: Sound Blaster Command's structure (2026-12-07)

The pages follow SBC's grouping (from the owner's SBC screenshots), in this app's own look; no SBC art.

- Sidebar order: Playback (the first page, and the one a new install opens on), SBX Acoustic Engine, Equalizer, Recording (`Page::Microphone`, key `mic`), Mixer,
  Lighting; then Signal chain and Profiles after the rule. There is no separate Scout Mode or Decoder page.
- Profiles (key `profiles`; `system` and `settings`, its old names, still open it): a Profiles card with Save… and
  Load… (`intent::ProfileFile`, the CLI's `--profile-save` / `--profile-load` through `g6_cli::profile`; the file in
  the toolkit's `platform::pick_save_async` / `pick_files_async`, opened on the data folder's `profiles`, `.json`;
  where no chooser opens it says so), and the Device status card. The theme and the window's look are the settings
  dialog's alone; the dialog has a Profiles page with the same two buttons. A load checks the whole file first, then
  sends its values as clicks would (`Desk::load_profile`: pending, read back, a setting kept per output only on the
  output in use), skips what the G6 already reports, says the profile once when the last value is answered, and
  leaves no Undo step.
- SBX: a Profile dropdown (SBC's 31 SBX profiles, `--sbx-profile` for the output in use; shows the profile whose settings are on the G6, else "Custom") in the Acoustic Engine card. A Scout Mode card with its own switch (a sound mode beside SBX; each turns the other off), then the
  Acoustic Engine card with the SBX master switch in its header and one row of five dials (Surround, Crystalizer,
  Bass, Smart Vol, Dialog+; `g6-gui/src/dial.rs`), each with its effect switch and name under it, then the Smart
  Volume mode (Normal / Loud / Night) as a segmented row. A dial is a slider underneath (same `Setting`, same flag,
  keys, focus ring, desk throttle, read-back, spring-back, Undo); it is dragged up and down from where it stands,
  200 px for the whole range, and never jumps on a press. The wheel scrolls the page, as over the sliders.
- Equalizer: master switch in the header, preset, a smooth curve, Bass and Treble, preamp and ten bands. Bass and
  Treble are views of the 62 Hz and 8 kHz bands (`g6-sbc-mit-d`), not settings of their own: same setting and flag,
  moved in whole dB, each with its own keyboard focus apart from its band's upright slider.
- Playback: Output (output, volume, mute, speaker setup per output: the row of the output in use sets Windows' speaker setup of the G6 playback endpoint, `Setting::SpeakerSetup`, the other row is read only since Windows keeps one setup); Signal path (Direct Mode | SPDIF-Out Direct
  Mode side by side, Filters = DAC filter, headphone virtualization to Line Out); Decoder (Dolby DRC Normal / Full /
  Night). No Audio Quality: not supported.
- Recording: Microphone (mic recording volume and mute, microphone boost, mic monitoring volume and mute); Voice
  Clarity (Noise reduction switch with its level beneath, echo cancellation, Smart Volume, Mic EQ and its preset
  "Preset N - <SBC's name>", and a read-only line with the Voice Clarity state); Other Input (SPDIF In, What U Hear,
  Line In recording volume and mute: the same Windows controls as the Mixer's strips); Voice Morph (its switch in
  the card header, as SBC, and a Voice dropdown with SBC's 18 voices, inert with "Needs Voice Morph." while the switch
  is off; values that are none of the voices show as "Custom"), and a Test button (`Job::VoiceTest`: 3 s from the External Mic played back through the G6, on its own thread; Windows).
- Mixer: Playback, Monitoring (Line In, External Mic, SPDIF In), Recording (External Mic, SPDIF In, What U Hear,
  Line In); the plain "Mic" endpoint, which SBC doesn't list, last in each.
- Balance and Set Default (Windows): each endpoint (the playback master, External Mic, Line In, SPDIF In, What U
  Hear, Mic) has a centred Balance slider (`Setting::Balance`, Windows' channel volumes) and two switches, Default
  device and Default communication device (`Setting::DefaultDevice`/`DefaultComm`, `IPolicyConfig::SetDefaultEndpoint`;
  a switch that is on is inert, since Windows has no "not default"). They sit under the endpoint's own rows on
  Playback and Recording, and all together in the Mixer's "Balance and default devices" card (in place of a gear on
  each strip).
- Lighting: master switch in the header, colour, quick picks, the saved colours with Save colour / Remove colour, effects as a segmented control, and a Lighting profiles card (saved as "Profile N", each with Apply and Delete; `g6_device::lighting_store`, shared with the CLI's `--lighting-profile`).
- Playback also has a Speaker test card: the speakers of Windows' setup round the listener, a click plays noise on one (`Job::SpeakerTest`, WASAPI on its own thread), and Test all speakers.
- Settings dialog, Windows page: "Start with Windows" (the `mdmix G6` value under
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, running `g6-gui --tray`; turning it on turns the icon on)
  and "Icon in the notification area" (`Prefs::tray`). With the icon on, closing the window hides it; a left click on
  the icon shows or hides the window, its menu has Speakers, Headphones, Open and Quit; the device worker and a running
  lighting effect keep going while hidden. The tray icon is `g6-gui/assets/mdmix-tray.ico` (the size Windows asks for, `SM_CXSMICON`) and the window's
  `mdmix.ico` (`WM_SETICON`, small and large), both built in with `include_bytes!`; their 1024 px PNG sources sit
  beside them. The exe has no icon resource yet (that needs a resource compiler in the build); the glue is `g6_osaudio::desktop` (`Shell_NotifyIconW` on a message-only window of its own
  thread). Not handled yet: Explorer restarting (the icon is not re-added on `TaskbarCreated`).
- Desktop notifications are off by default on the Windows and Linux desktop pages. While
  hidden in the tray or detectably minimized, mdmix reports G6 output changes it didn't
  request, connection changes confirmed by another USB listing after two seconds, and
  lighting effect errors once the G6 has settled as present. A short replug can stop
  an effect without a connection notice. A long gap between listings restarts the
  settling period. Direct mode re-enumeration and recovery after resume may still
  produce a disconnect and reconnect if the G6 stays absent for two seconds of
  fresh checks. Those hardware timings have not been measured. Output changes
  from `g6` update the window quietly. Delivery uses the toolkit's notifier on a separate
  thread, with a shared replacement tag and a click routed to the tray's window restore.
  The first eligible notice opens the Linux notification service or saves the notification
  icon in the Windows user data folder and registers `Kaan88.mdmix` in HKCU. Turning the
  setting off closes the notice through the toolkit and keeps an already opened notifier
  until quit. Linux delivery and failure reporting are asynchronous. The Windows registration remains.
  The uninstaller removes the invoking user's registration, including for an all-users
  install. Other users' registrations remain. The installer and zip share the identity,
  so uninstall can also clear a portable copy's registration for that user. The portable
  copy re-registers when it next initializes notifications.
- Footer: there is no footer bar; the sidebar is the global area (output switch, playback volume and mute, speaker
  setup). A mic volume there is not added yet.

A control may be drawn on more than one page (the output switch, the Windows volumes); each `Setting` still maps to
one CLI flag.

## Architecture

```
 UI thread (winit loop, draws)          device worker thread             audio thread (COM MTA)
 ─────────────────────────────          ─────────────────────            ───────────────────────
 Model  ◄── Event::Readback ─────────── owns HID handle, rusb             owns IMMDevice*,
   │                                    applies Write, reads back         IAudioEndpointVolume,
   └─ Intent ─► Throttle ─► Write ────► (g6_status query for that key)    IAudioMeterInformation
                                        lighting effect loop (music)  ◄── meter levels (30 Hz)
```

- **`Model`** is the last state read from the device, field for field, the same struct as `DeviceStatus`.
  Next to it sits each control's `Pending` value, so the UI shows what was asked for until the read-back
  arrives. Drawing reads only the model.
- **`Intent`** is one user action: a typed `Setting` key and a value, for example `Setting::SbxSurround(Level(62))`.
  Every control maps to exactly one CLI flag. The flag is also the control's tooltip, as in the mockup.
- **Throttle, per control:** the newest value replaces a waiting one; at most one write per 80 ms (the mockup's
  figure, to tune on the device); the final value is always sent on release. A drag never queues more than one
  write.
- **The worker** turns a `Write` into reports through `g6-proto` and calls the same function the CLI calls, so the
  bytes are the ones `writes.json` checks. Write order for combined changes, such as a preset, comes from
  `device_set_audio_effects`' order, kept in one place in `g6-proto`. After each write it reads back what the write
  touched:
  - `g6_status` queries for HID settings;
  - Core Audio for volumes, mutes and the speaker setup;
  - nothing for RGB, which has no read-back: the model keeps the written value and the tooltip says so.
- **Reconcile:** a read-back equal to the pending value clears it. A refused or different value springs the
  control back, with an error in the status line, as in the mockup.
- **Undo** (button and Ctrl+Z) is one step per control: the value from before the write, sent as a new write. What
  Undo re-sends for a preset or an output switch is an open device question (below); until it's answered, Undo
  covers single settings only. It is unavailable for presets, output, Direct mode, Smart Volume mode and the
  default device and communications choices. An output-specific step can only be used on the output it came from.
- **Disconnected:**
  - The worker polls for the device every 2 s without opening it.
  - On loss it shows a banner with "Try again" and a "Not connected" badge, and disables the device controls
    (`Item::disabled` with the reason).
  - Pending writes are dropped, not queued.
  - On return it does one full status read.
- **The status line** is the toolkit's toast (`overlay::Bubble::toast`), worded as in the mockup ("SBX Surround
  set to 62 %"), with Undo.

## Mapping the mockup to the toolkit

| Mockup | Toolkit piece | New? |
|---|---|---|
| Title row, frost, window buttons | `chrome`, `frost`, `window`, `platform::set_backdrop` | No |
| Sidebar: device header and page list | `pane::draw_head`, `rows::Rows` for the list, `pane::draw_row_fill` | No |
| On/off switches, choices | `settings::draw_toggle`, `segments::draw_segments` | No |
| Cards of rows | `settings::Row` drawing, laid out in cards by g6-gui | Layout only |
| Settings dialog: Appearance (theme, backdrop where offered, corners), Device, Profiles and the desktop page | `settings::Form` and `pages` with mdshared-app's `Backdrop` and settings layer | No |
| Dropdowns (profile, filter) | `menu` | Enter-to-commit, see below |
| Tooltips with the CLI flag, status line | `overlay::Bubble::tip`, `Bubble::toast` | No |
| Horizontal and vertical slider with a centre zero | **new**: `mdshared-ui::slider` (generic) | Shared, opt-in |
| Press beside the knob moves 10, hold repeats | **new**: part of `slider` | Shared |
| Channel strip (meter, fader, value, Mute) | g6-gui `widgets::strip` on top of the slider | G6 |
| L/R meters with peak hold | g6-gui `widgets::meter` | G6 |
| EQ curve with ten band handles | g6-gui `widgets::eq_curve` | G6 |
| Colour swatches, lighting ring | g6-gui `widgets::lighting` | G6 |
| Signal chain stages, wires, bypass arc | g6-gui `widgets::chain` | G6 |
| Lit badges ("Direct", "SBX", "Not connected") | g6-gui `widgets::badge` | G6 |
| Nine icons (speaker, muted, mic, bulb, wave, chip, mixer, chain, spark) | g6-gui `icons.rs`, drawn new in `glyph`'s format (16 grid, 1.25 stroke, strokes only) | G6 |

The slider goes to the shared crate because both apps could use one: mdedit for zoom, the settings form for a
number. If the user would rather keep the toolkit untouched for now, it lives in g6-gui first and moves later.

Toolkit issues the usability pass found. They're proposals for markdown-shared-rs, each its own opt-in change, and
none is needed to start:

1. **Dropdown should commit on Enter.** Proposed as `menu`'s keyboard path, which is opt-in.
2. **Dark + Acrylic over a bright wallpaper measures 3.5–4.3:1 for secondary text.** Proposed as a darker
   veil for Acrylic, or a secondary-text colour per backdrop. This changes how mdview and mdedit look, so the user
   decides, and it would be off by default.

## Device-side work that's new

1. **Speaker setup (Stereo / 5.1 / 7.1) on Windows.** It's in scope per the user. Reading it already works:
   `PKEY_AudioEndpoint_PhysicalSpeakers`. Writing it needs research before any code:
   - How does SoundBlaster Command change it? Find out with a read-only trace on the user's PC, or by watching
     the property store while the user changes it in SBC.
   - Candidate: the endpoint's property store through `IPolicyConfig`. That's undocumented, used by the
     Sound control panel, and may need admin rights, which would mean a UAC prompt the user approves.
   - Candidate: the driver's own interface.

   Nothing is written until the method is known and the user approves a test. Linux: not covered, the control
   shows disabled with the reason.
2. **Per-source meters for the Mixer.** Today there's only the playback meter (`IAudioMeterInformation`). For
   the recording sources, try the capture endpoints' meters, and the `IDeviceTopology` parts if the driver exposes
   them. Windows only at first. A source without a meter shows a flat, labelled "no meter" strip rather than a
   fake one.
3. **The music lighting effect** becomes a thread fed by the audio thread's level. It's a loop in the worker that
   owns the HID handle, so stopping it is clean and the static colour needn't be rewritten after a kill.
   `effects.json` checks the frames.
4. **Remember the last page.** Settings go through mdshared-app's settings file: page, window place, appearance.

## Order of work

Each step ends with the checks above and a short "Run / Not verified" note in this file.

| Step | Work | Done when | Needs the device? |
|---|---|---|---|
| G0 | `rust-port.md` phases 1–2: `g6-proto` and `g6-cli` with a recording transport | All of `writes.json`, `effects.json`, `eq_presets.json` and `status_live.json` pass | No |
| G1 | `g6-device` on Windows (HID) and `g6-osaudio` reads: volumes, mutes, speaker setup, playback meter | `g6 --status --json` matches Python's on the real G6 | Read only |
| G2 | g6-gui skeleton: window, chrome, frost, sidebar, page switching, settings dialog (Appearance, Device), the model fed by a full status read. No writes yet: every control shows the device's state | The user opens it and sees their device's real state on every page | Read only |
| G3 | The write path: intents, throttle, worker, read-back, reconcile, spring-back, toast, Undo, disconnected banner. Tested against a fake device that records writes and can refuse | UI-state tests pass (below). Then one write the user picks, read back and undone | One write, with permission |
| G4 | Shared `slider` (on `f/slider` in markdown-shared-rs with its `docs/next` entry), then the pages that need only toggles, segments and sliders: SBX, Playback and decoder, Microphone, Settings (now Profiles) | Each page drives the fake device; the user tries each page on the G6 | Writes, with permission |
| G5 | Equalizer: EQ curve, presets (43 from `eq_presets.json`), preamp, band handles | Same | Same |
| G6 | Mixer: channel strips, meters, the lower row, speaker setup read-only first | Same; meters move with real audio | Same |
| G7 | Lighting: swatches, ring, effects thread, music effect | Same; the effect stops cleanly | Same |
| G8 | Signal chain page: lanes, stage switches, focus hand-over both ways, column layout below 730 px | Same | Same |
| G9 | Speaker setup writing, once the method is known | One change the user asks for, read back, restored | With permission, maybe UAC |
| G10 | Linux: the volumes and mutes through the ALSA mixer the kernel driver provides (no driver detaching), HID permission (udev rule); see `doc/linux.md` | Runs on the user's Linux machine | The user present |
| G11 | Release builds (MSVC), then retire `src/g6_cli/gui/` or keep it until parity is agreed | The user approves | — |

G2 and G3 can overlap with G4's shared slider branch, since they don't touch the same files.

### G2: Run / Not verified (2026-11-24, Windows, cargo 1.99.1)

**Built:** `rust/g6-gui` (binary `g6-gui`, a workspace member, not a default member). The window, the title row, the
sidebar, the eight pages and the Settings dialog (Appearance, Device) on `mdshared-ui` at `0984eed`. The model is
a full status read by a worker thread through `g6-device` and `g6_proto::status::collect_status`; the UI thread never
waits for HID. **It writes nothing:** the worker's only command is `Read`, no device control has a hit region, and
the only settings that change are the app's own (theme, backdrop, corners, the page, the window's size, in
`%LOCALAPPDATA%\g6-gui\settings.ini`). Controls are drawn as the device has them, in a faded palette; a page says
"Device read only" in its header. A value the G6 didn't give is "—", a choice with no answer has nothing chosen.
The G6 away: a banner with Retry, a "Not connected" badge, the last status kept on screen.

**Round 2 (mixer and review fixes):** `f/g0-proto` is merged. The worker also calls `g6_osaudio::read_mixer()` (Core
Audio reads only; no Set\* call, no change of Windows' volume, mute or default device) after each HID read, on the
same thread, and `model::MixerView::from_os` maps it by name onto the strips: the master is the default playback
endpoint, recording strips use Windows' percent and mute, monitoring strips only have a level in dB (no fader
position), and Windows' speaker setup of the output in use selects Stereo, 5.1 or 7.1 (any other name is said in
the caption). They fill the sidebar volume and speaker setup, the Playback, Mixer and Microphone pages and the chain's
Recording, Monitoring and Mixer stages. No mixer (Windows gave none): "—" as before. The output meter is not opened.
A raw zero decoder mode or filter while Direct mode is on reads "Not reported in Direct mode". Review fixes: page
hit regions are clipped to the page's view and the title row's drag sits above them; ThemeChanged re-syncs the frost;
closing while minimised keeps the saved size; the dialog's Device page follows a read starting; the toast is drawn over
the dialog; a read carries whether a person asked, so its toast describes that read.

**Run:**

- From `rust/`: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` and
  `cargo test --workspace` pass (34 tests in `g6-gui`); `cargo build --release -p g6-gui` gives a 3.5 MB exe. No test
  opens a device.
- `cargo run --release -p g6-gui -- --shots target/g6-gui-shots` renders 50 PNGs without a window or a device: every
  page in both themes from the recorded G6 (`tests/vectors/status_live.json`, which a test re-parses to check
  `sample::live_status`), every page again from invented "busy" values (EQ on, SBX on, mixer values), the G6 away,
  Mica and Acrylic simulated over a sample wallpaper, the dialog's two pages, and the smallest window (760 x 600).
  `--shot <page> <light|dark> [--sample] [--backdrop] [--dialog] [--out] [--size] [--scale]` renders one. They are for
  review; `target/` is ignored by git.
- Round 2: the release window was started once more with `--page mixer` (no click, killed after 9 s): the master
  volume read 96 with Speakers and Stereo chosen, the recording strips 68, External Mic monitoring +8.1 dB muted. Those
  are Windows' values as the window showed them; they were not compared with Windows' own mixer by hand.
- The real window was started twice on this PC with the G6 connected (no click, no key, killed after 9 to 12 s):
  no error output, and a capture of the window showed the Equalizer page with the G6's own firmware
  (2.1.250903.1324), Speakers, EQ off, its ten bands and the preset they match (HipHop), in the system's dark theme.

**Not verified:**

- Everything that needs a hand on the window: the pointer (page switching, the settings button, Retry, Read again,
  the appearance choices), the keyboard, the wheel, dragging and resizing the frameless window, the caption buttons,
  double-click to maximise, the dialog opened from the title row. Only drawn pictures and the unit tests cover them.
- Backdrops on Windows 11 (Mica, Acrylic) and the focus-dependent frost: the shots only simulate the keyed chrome.
  `platform::set_backdrop` was never called in this step's runs. Rounded corners and the shadow likewise.
- The disconnected state live (unplugging the G6, Retry after it returns), and a read where the G6 answers only
  in part. The shots draw the banner from a fixed state.
- The Light theme and any display scale other than 1 in the running window; shots at scale 1.5 are only in a test.
- Linux and macOS: `Cargo.toml` has the toolkit's winit and softbuffer features for Linux, and nothing was built
  there. The blur path (`BlurSystem`) is written, not run.
- The mixer on other machines or with other G6 endpoint names (a name Windows spells differently is "—"), the
  speaker setup of the output that isn't in use (not read), and `read_mixer` while the G6 is away.
- The Live shots have no mixer: no real Core Audio read is kept in the repository. Only the Busy shots show mixer values,
  and those are invented.
- The look. Nothing here counts until the user opens it.

**Differences from the plan, so nobody is surprised:** the sidebar list is plain geometry (eight fixed entries and a
rule), not `rows::Rows`; the sidebar has no Profile dropdown yet; the Signal chain lanes wrap into more rows when the
page is narrow instead of becoming columns (that is G8, with the bypass over SBX drawn only when SBX and its
neighbours share a row); there are no tooltips with the CLI flag and no status line (G3); the pointer shape on the
resize bands is set, nothing else is hovered but the live buttons.

**Toolkit gaps met (built in `g6-gui` for now):** the switch (`settings::draw_toggle` is private), a closed
dropdown, a horizontal and a vertical slider, a button with hover look outside a dialog, badges; cards of rows in a
grid; a line (the EQ curve is stroked quads through `Painter::polygon`); a disabled look for `segments::draw_segments`
(done by passing a faded `Palette`); a read-only value row in the paged settings form (done with disabled text
rows, whose reason line holds the explanation); a shared `--shot` harness and a way to see the frosted chrome in a
shot (`shot.rs` keys the frame with `frost::key_out` over a sample wallpaper); and the window loop itself, as for
mdedit. `#![forbid(unsafe_code)]` holds: the platform calls (`style_window`, `set_backdrop`, the corners) are the
toolkit's, and the window handle comes from `raw-window-handle` without `unsafe`.

### G3/G4: Run / Not verified (2026-11-24, Windows, cargo 1.99.1)

**Built:** the write path and the pages that need only switches, segments, sliders and dropdowns. **Not run on the
G6:** no write in this step went to a device; everything below was checked against a fake device in the tests.

- **What writes** (HID only, each control one `g6` flag, through `g6_proto::plan::Action::batches`, so the reports are
  the CLI's; `intent.rs`): SBX (`--sbx`), Scout Mode (`--scout-mode`), each effect's switch and level
  (`--sbx-surround`, `--sbx-surround-value`, and so for Crystalizer, Bass, Smart Volume, Dialog+), Smart Volume's Loud
  and Night (`--sbx-smart-volume-special-value`); the output (`--set-output`; sidebar, Playback, Mixer), Direct mode
  (`--playback-direct-mode`; Playback, Mixer), SPDIF-Out Direct (`--playback-spdif-out-direct-mode`), headphone
  virtualization to Line Out (`--playback-line-out-headphone-virtualization`), the decoder's dynamic range
  (`--decoder-mode`), the DAC filter (`--playback-filter`); EQ on/off (`--eq`), the preset for the output in use
  (`--eq-preset ID --eq-preset-output OUT`), the preamp (`--eq-preamp`) and the ten bands (`--eq-band FREQ DB`), in
  half-dB steps; mic boost (`--recording-mic-boost-db`; Microphone, Mixer), the noise reduction switch, its level (steps of
  20), echo cancellation, Smart Volume, Mic EQ and its preset (`--recording-voice-clarity*`); Voice Morph and its voice (`--recording-voice-morph`,
  `--recording-voice-morph-voice`); lighting off
  (`--lighting-disable`), a static colour from eight (`--lighting-rgb R G B`, which also turns the light on; the
  switch turns it on again in the colour set last), the volume ring (`--lighting-volume-ring`).
- **What stays read only, with the reason in the control's tip** (`kit::Why`): Windows' volumes and mutes, the
  master volume and every mixer strip (Core Audio stays read only, and the Rust port has no USB Audio Control writes);
  the speaker setup (how SBC writes it is unknown, step G9); the lighting effects (they need the effects thread, step
  G7); Smart Volume's Normal (the CLI has no write for it). With the G6 away or not read yet, every device control is
  inert and says so.
- **Design.** `intent::Setting` and `Val` are one user action. `desk::Desk` keeps the pending value per setting, drawn
  over the model until a read-back answers it (`Desk::shown`; the controls glide to it like a read). A dragged slider
  (the toolkit's `slider::Slider` does the press, drag and release arithmetic; the pointer is held until release, the
  look is the kit's) sends at most one write per 80 ms; the value in between waits and is sent when its time comes;
  the release always sends the last value. The worker (`worker.rs`) merges what waits in its channel (a newer write of
  a setting replaces the waiting one and goes last), sends the writes, then reads the whole status and hands back one
  result. Reconcile: read-back equal, the pending value clears with a toast ("SBX Surround set to 62 %. Ctrl+Z undoes
  it."); a refused write or another value read back drops it, so the control springs back, with an error toast. A
  change the G6 makes to another setting (the last SBX effect off turns SBX off) is just the read-back. Undo (Ctrl+Z,
  no toast button) re-sends the value from before the last confirmed change as a new write, one step, not for the
  output, Direct mode or a preset. A turn whose read fails drops every pending value and shows the away banner. The
  colour can't be read, so the one written is kept for the session and the toast says it wasn't read back.
- **Run:** `cargo fmt --all --check`, `cargo clippy --release --workspace --all-targets -- -D warnings`,
  `cargo test --release --workspace` (76 tests in `g6-gui`, 121 in the workspace), `cargo build -p g6-gui --release`,
  `python -m pytest -q` (1302 passed). `--shots` renders 56 pictures as before. The tests: every setting's reports equal
  `writes.json` for every case one setting stands for; a click on a drawn switch sends exactly the CLI's reports; a
  drag of 100 moves sends at most 6 writes over 400 ms and the release sends the last value; read-back clears the
  pending value; a refusal and a different read-back spring back with a toast; the G6 gone drops pending writes and
  shows it away; Undo re-sends the old value; the mixer strips, the speaker setup and the effects stay inert; nothing
  writes while the G6 is away or not read.
- **Not verified:** any write on the real G6, and so everything about the device's side: the read-back after each
  write (the worker reads the whole status, about 55 queries, after every turn; while dragging that may make the
  turns slower than 80 ms, which the merging absorbs), the 80 ms figure, what Direct mode off restores, an output
  switch's own EQ rewrite (the CLI's `--set-output` sends 28 to 30 reports). Nothing was clicked in a window: the
  pointer capture, the dropdown lists (the toolkit's `menu`, Esc, arrows, Enter, the wheel), Ctrl+Z and the timer that
  sends a waiting drag value were only exercised through their parts in tests. The
  EQ curve's handles aren't draggable (G5 changes that, below); the band sliders under it are.

### G8: signal chain columns (2026-12-07, Windows, cargo 1.99.1)

**Built:** `rust/g6-gui/src/chain.rs` (the chain moved out of `pages.rs`, which only keeps `lighting_bind` shared with the
Lighting page). Under 730 px of page width (`chain::COLUMN_BELOW`, page area with its padding) each lane is a column and
the Direct mode rail runs down the right of the SBX and EQ stages; wider, a lane runs left to right with the stages sharing the
width (each as wide as its title needs, 88 to 170 px, the state text wrapping to two lines; a lane that cannot hold one row wraps and the Direct mode button then sits at the right of the lane's title). The SBX, Equalizer and Lighting switches and the
Direct mode button on the rail (a pill with its own small switch, the same size in every state, with the Playback page's help as its tooltip) are live: the same `Setting`s and `Bind`s as their pages (`Hit::Set` through `toggle_hit`),
so they use the desk (80 ms coalescing, read-back, spring-back, toast, Undo) and are inert, with the reason, while the G6
is away or not read; Lighting stays inert until a colour is known, as on its page. A switch's region is added after its
stage's, so it beats the stage's "open page" click. The rail is drawn always (lit while Direct mode is on). A stage's hit is `Hit::Stage(page, id)`: it opens the page like `Hit::Nav`, but hover and press belong to that stage alone (the sidebar entry and the other stages sharing the page stay still).

**Run:** fmt, clippy `-D warnings` and `cargo test --workspace` pass (`chain` has 17 tests:
model to stages, flow threshold, column and wide arrangement, bypass geometry, hit regions at six widths, inert
states in both layouts, per-stage hits, titles not cut, the button's size and tip). Shots looked at: 760 x 900 (columns) and 1180 x 780 (wide), live and busy samples.

**Not verified:** nothing clicked in a window, and no write on a G6. The Recording and Monitoring stages are two stacked stages, not the mockup's split box; the cold wire
before the Mixer is not drawn. The 730 px rule uses the page area, as the mockup's container query does; checked in unit
tests and shots, not by resizing the live window.

- **Screen readers:** Windows serves the window through the toolkit's AccessKit tree. The frame records control
  names, states and whole rectangles alongside its hits when UI Automation first asks. Card and page labels give
  stable node IDs. Scrolled controls stay in the tree with clipped bounds. Windows keeps the adapter active after
  the first request. Frames prompted only by meter values leave the tree alone.
  Requests use the same focus, hit and intent paths as keyboard and pointer input. The connection live region
  stays quiet while the window is hidden or minimized, when desktop notifications can be delivered.
  The tree also builds in
  headless tests on macOS and Linux. Narrator and NVDA still need a hands-on check.

- **Focus model and back button (branch `f/focus-model`, 2026-12-07):** one focus for the keyboard, `kit::Focus`
  (`Slide(setting)`, `Stage(page, id)`, `Switch(setting)`, `Back`), replaces `slider_focus`; a switch is named by its
  setting alone, since its hit carries the value the next click writes. `Hits::add_focusable` records a chain stage,
  a stage's switch, the Direct mode pill and the back button whole (like a slider's rect); `Hits::focus_order` is
  every slider and focusable in drawing order, each once (sidebar slider still last). Tab / Shift+Tab go through it
  (`App::focus_next`, scrolled into view as before); Enter / Space on a button call `activate_hit`, the click's path
  (`Hit::Set` -> `App::intent`, `Phase::Click`), once per press: key repeats are swallowed (`KeyEvent::repeat`), so a
  held key doesn't flip a switch per repeat or ping-pong pages, and a held Enter that closed the dialog or a menu
  presses nothing. A stage and the back button map straight to their hits (no frame needed); a switch must be drawn
  live, and writes the opposite of the value shown at the press (`desk.shown`, pending included). Between a page
  switch and its first frame the hits are stale (`hits_fresh`): Tab doesn't walk the old order and no focus is
  dropped then. Escape lets any focus go. Inert
  regions are not focusable, and after each frame a button focus whose region is gone or inert (G6 away / not read,
  gated) is dropped (`App::settle_focus`); a slider's focus keeps its own rules. The slider gesture rules are
  untouched: `release_keys` / `end_gesture` act only on a `Focus::Slide`, and every focus move still ends the gesture
  first. A page opened from a stage (click or Enter) has a "Signal chain" button (`Hit::Back`, the BACK glyph, left of
  the title on the header line, first in the Tab order; the title gets what is left of the width). Opened by the
  keyboard, the focus is on it, and pressing it by the keyboard returns to the chain with the focus on that stage;
  by the pointer either way leaves no focus (the first Tab then lands on the back button). A page reached any other way has no back button. Rings: `Env::button_ring`, the slider's
  accent ring drawn behind the stage, switch, pill or back button. Tests: Tab order and wrap on the chain, Enter and
  Space writing what a click writes (one write, the focus following the flipped switch), hand-over on open and back
  (keys and pointer), focus dropped on a gated switch and kept on a stage, held Space/Enter acting once, keys before
  the next frame, the switch value taken at the press, no focus after a click (first Tab on the back button), and the back button and title
  fitting at the narrowest window (760 px, every page, both themes; a unit test, not a shot).
  **Unverified:** nothing was run in a window or on a G6: the ring's look on stages and switches (light, dark,
  Mica/Acrylic), the back button's look (no shot draws it; `shot.rs` has no back-button option), and that winit marks
  key repeats with `repeat` on every platform. The other pages' controls came with `f/keyboard-access`, below, which
  also changed the order (the sidebar first).
- **Keyboard access (branch `f/keyboard-access`, design item #25, 2026-12-20):** everything the pointer can do in the
  window can be done with the keyboard.
  - **What has a stop.** `Hits::add` makes a stop of every region that acts, named by `Focus::of`, which has no
    wildcard: a new kind of `Hit` doesn't compile until it says how the keyboard gets to it. A test presses Tab and the
    arrows through every page (each sample, system, gear, saved lighting, opened from a stage) and checks every
    acting region against what they reached. Left out on purpose: the caption buttons (the system's Alt+F4, Win+Up,
    Win+Down), the empty title row and window edges (the system's window keys), and the EQ curve's handles (the band's
    slider under the curve is the same value). An `Inert` region is no stop, so its tip is the pointer's alone.
  - **Order.** The sidebar (output, mute, volume, pages), the banner's Retry, the page as drawn, the title row's
    Settings button, then round (`kit::Zone`). A setting drawn in the sidebar and on the page is two stops
    (`Focus::Side`), each with its own ring. With nothing focused Tab goes on from what the pointer pressed last, or
    what Escape let go; after a change of page, from the page's first control.
  - **Groups.** The pages' list, a row of swatches and the effect's Faster/Slower are one stop each; the arrows
    (Up/Down, or Left/Right), Home and End move the focus in them and press nothing. Tab enters the list at the page
    shown and a row of swatches at the colour set.
  - **Segmented choices.** One stop, the ring round the whole bar. Left and Right are a click on the segment beside;
    one per press (repeats do nothing) and not round at the ends, so a held key is one write and the output can't flip
    back and forth. Up, Down, Home, End and the page keys still scroll: a person who means to look further down must
    not change the output. Enter and Space do nothing there, unless no segment is the value shown (the decoder mode isn't
    reported in Direct mode): then the arrows write nothing and Enter or Space picks the first.
  - **Dropdowns.** Enter or Space opens with the current choice highlighted; Up/Down/Home/End move, Enter or Space
    picks, Escape or Tab closes. The focus stays on the dropdown, also when it was opened with the pointer and closed
    with a key. The colour picker and the settings dialog give the focus back the same way; their own keys are the
    toolkit's. The Enter held on what opened one of them presses nothing inside it.
  - **Ring.** `focus::draw_ring`, where the keys go: a button that was clicked has neither focus nor ring, a slider that
    was taken with the pointer has both, as the arrow keys move it. Hidden in a window that isn't in front, and under the dialog
    and the picker. In full accent on a dimmed card too (the controls there still work). The sidebar's entries and the Faster/Slower segments have it inside their edge, since they touch
    their neighbours.
  - **Focus kept.** A control that goes inert under the keyboard (a read, Direct mode's reconnect, G6 unplugged) loses
    the focus (a slider's key gesture ends first), so no key presses it, and gets it back when it is live again unless a
    key or a press was used for anything else meanwhile (`App::settle_focus`): the page scrolled, a shortcut, Escape. One that is gone for good leaves its place: Tab goes to what took it. A
    window that loses the focus keeps the control's when Tab went there, and lets go of a slider that was clicked
    (`App::leave_keys`), also when it hides in the tray. What has the focus is scrolled into view, also when a key uses it
    after the wheel took it away; the sum is done on where a scroll under way will end (`App::landed`).
  - **No write that wasn't meant.** A key's repeats move a slider only in a gesture that a press of it began there
    (`App::slider_key`), so a key held to scroll never takes over a slider that has the focus again. Keys already down
    when the window gets the focus (winit's synthetic presses) press nothing, and their next press counts as a repeat
    until they come up, since X11 reports the first repeat as a press. With Alt, the Windows key or a Mac's Control held
    nothing is picked, pressed or scrolled; in an open list also with Ctrl. A saved lighting profile's buttons are named
    by the profile (`kit::Saved`), not by its place, so Enter twice on Delete deletes one. A lighting effect is refused
    while the G6 is away, like any other write.
  - Not the toolkit's `focus::Focus`: see `doc/gui-audit.md`. Wanted in the toolkit: a `focused` look for
    `segments::draw_selector*`, with its corner radius public (the ring is drawn here, `widgets::segmented`), and a way
    to open `settings::Form` with its ring showing when a key opened it.
  - `g6-gui --shot <page> <theme> --focus <n>` draws the ring where Tab pressed n times takes it.

  **Not verified:** not run in a window. The keys' feel, the ring over Mica and Acrylic on a real desktop, the system's
  window keys on this frameless window, and that Linux and macOS mark repeats and synthetic presses.
- **Keyboard nudge (branch `f/slider-keys`):** a slider has the keyboard after a press on it, or Tab / Shift+Tab (next
  or previous slider of the page in drawing order, scrolled into view); Escape, a press elsewhere or a page switch
  lets it go. Left/Down are one step down, Right/Up one up (the slider's own step: 1 for percents, 0.5 dB for the EQ,
  20 for noise reduction), PageDown/PageUp a tenth of the travel (at least a step), Home/End the ends; clamped, and
  nothing is written where nothing moves (`Setting::nudged`, tested). Each key is `Phase::Drag` through
  `App::intent`, so it is the drag's write path: first value at once, the rest coalesced to one per 80 ms with the
  newest last, read back, spring back on refusal, Undo. A key adds to the value shown (pending included), so a held
  key accumulates before the G6 answers. The focused slider is ringed in the accent (`Env::focus_ring`, drawn behind
  the slider; the generic row slider, the EQ bands and preamp, and the mixer faders all use it). With the colour
  picker open its keys were already the toolkit's (arrows move the marker, Shift for more, Tab between parts); they
  now go as `Phase::Drag` instead of `Click`, so a held arrow is coalesced, and accept or close sends what waited.
  The keys' gesture ends on key-up of a nudge key (`Desk::end_gesture`): a value still waiting goes as the release;
  otherwise nothing is written again (a tap is one write), and the last write is settled by its read-back, or by a
  follow-up read when it hasn't come. A slider another control displaces gets the same, and its answer never takes
  the Undo step from the control that displaced it. The sidebar's Master volume slider is in the Tab order (last) and
  rings too. Any press, including a chain stage or the Direct mode pill, takes the keyboard off the slider. The
  gesture also ends when focus moves (press, Tab, Escape, page switch, window focus lost), so the write is read
  back, settled (toast, spring back) and undoable; the
  desk sends a coalesced value that was waiting when another control takes over (`Desk::flush`). Accepting the picker
  after keys sends the colour as the release. Tab order and scrolling use the sliders' unclipped rects
  (`Hits::slides`), so a slider scrolled out of view is reached and scrolled to. Arrows don't scroll the page while
  the pointer holds a slider; focus leaves a slider when the G6 isn't connected. Fine dB steps (under 0.1) move by a
  tenth. There is no idle timeout for a key gesture: a missed key-up (not through a focus loss) leaves it open until
  the next focus change.
  **Unverified:** nothing was run in a window or against a G6. Whether 80 ms feels right for key repeat, the ring's
  look in light and dark and under Mica/Acrylic, Tab reaching a slider that is scrolled out of view (the scroll
  amount, and that key-up events arrive for every nudge key on every platform), the picker's step sizes (they are the toolkit's, not read here), and that the final write after the last
  key reads back on the real device. Home/End on the Mixer faders and monitoring levels use the range Windows
  reported. Shift does not change a slider's step.

## Motion (step G3, written 2026-11-24)

Built on the toolkit's `anim` module (`docs/ANIMATION.md` of markdown-shared-rs), pinned to its pushed `feat/anim`
(`6064dfb`, which carries the review's fixes; only `PageTransition::apply` needed changing here). At the current pin
(`6017fcd`) the toolkit also has `tooltip::Tooltip`, `anim::Stack` and `settings::pages::Form::draw_animated`, which
the app uses as written below. **Run:** the user ran
the release build on Windows on 2026-11-24 and judged the motion good. The tests move a clock by hand and `--shots`
shows rest only. Reduced motion was not tried live.

- **The loop (`app.rs`):** an `Animator` on a `SystemClock` lives in `fx::Fx`. A frame is drawn between `begin_frame`
  and `end_frame`; the deadline that gives (the toasts' own times and the tooltip's delay join it through `wake_at`,
  folded into `end_frame` by `Fx::wake`) becomes `WaitUntil`, and `ResumeTimeReached` requests the redraw. With
  nothing moving, `Fx::wake` is `None` and the loop is `Wait`, as before: an idle window uses no CPU. The frame
  interval follows the monitor's refresh rate when winit reports it. `about_to_wait` ticks the toasts and asks for a
  frame again when one went; the tip's showing is decided in the frame.
- **Timings (`anim::fluent`):** hover and press fades 83 ms linear; a control's change (knob, selection fill, slider
  glide, nav highlight) 167 ms point-to-point; the page 250 ms decelerating; the toast and the tooltip enter in 167 ms
  decelerating and leave in 167 ms and 83 ms; the tooltip waits 500 ms (`anim::document::TIP_DELAY`) from the pointer
  coming to rest.
- **Pages:** the page area (below the banner, not the sidebar or the title) slides up 20 px and fades in over 250 ms
  while the old page fades out (`PageEffect::SlideFade` from the bottom). Cross-fade was the alternative; SlideFade
  was kept because its edge repeat is invisible here (the page's top row is its own background). The choice was
  judged on frames rendered offline from a test, not in a window. A click during a switch starts the next from what is
  on screen. The scroll returns to the top on a switch, with no glide.
- **Sidebar:** the selected row's fill and accent mark slide between rows (kept relative to the list, so a sidebar that
  reflows does not set them sliding); hover fades in nav rows, the caption buttons (the close button's red and white
  glyph together) and the settings button; text and icon colour fade with the selection.
- **Controls (`kit.rs`):** the segmented choice (Theme, Backdrop, Corners, the output and the speaker setup) slides its
  fill and fades its hover; the switch slides its knob and fades its fill; sliders (horizontal, EQ and mixer faders,
  the master volume) glide to a new reading; Retry, Refresh and card buttons fade their fill. Widgets are named by
  page and draw order, so a value seen for the first time (start, a page's first draw, the first read) is drawn at
  rest with no motion. A layout that changes (a row appears) makes the widgets after it start fresh, which is never wrong.
- **Overlays:** the toasts are the toolkit's `anim::Stack` (`Fx::toasts`, `with_max_drawn(3)`): several stand at once,
  the newest at the bottom and the ones above lifting by `fluent::MOVE` as one goes; each has its own 3.5 s timer, and
  a second toast about the same setting (`desk::Toast::setting`) replaces that toast in place instead of stacking. The
  tip is `tooltip::Tooltip`: it shows after 500 ms counted from the pointer coming to rest (`hover_at`, called on each
  move and each frame), at once over a neighbour while one shows, never on a control just pressed until the pointer
  leaves it (`press`), and it fades in and out. The settings dialog is drawn with `pages::Form::draw_animated` (its
  switches and chosen segments slide, its list's hover fills fade) inside the app's own open/close fade; at rest, and
  under `Policy::Never`, it draws exactly what `Form::draw` draws (`dialog.rs` holds the two pixel for pixel). The
  dialog still fades as one picture: the form draws its own dimming, so the dimming cannot be separated from the card.
- **Frosted lists (2026-12-20):** a dropdown's open list takes the toolkit's `menu::Glass` while a backdrop is in effect
  (`App::frosted`: Mica or Acrylic chosen, the system shows it, the window has the focus), decided as it opens
  (`fx::choices`). The page under it is blurred once, at the list's first draw, and again only after a device read
  (`Menu::under_changed`), not per frame. The toolkit lays the highlight on thinner over glass, so `fx::list_pal` gives
  it a stronger colour: the row under the pointer stands out as in the plain list, by its fill alone; the keyboard's row
  also gets the toolkit's line where the fill would not show. Still plain: a choice list inside the Settings dialog (the
  toolkit's `settings::pages::Form` keeps its menu to itself and takes no look for it; every choice there is drawn as
  segments today) and the colour picker's card (the toolkit has no frosted card for a `flyout`). `--shot --menu` follows
  `--backdrop`.
- **Scrolling:** wheel and keys move a `SmoothScroll` target and the page glides on a spring. There is no thumb drag in
  the window yet; when there is, it uses `jump_to`.
- **Reduced motion:** `platform::motion_reduced()` (on Windows, Settings, Accessibility, Visual effects, "Animation
  effects") is read at start, on `ThemeChanged`, when the window gains focus, and when the wake given once at start to
  `platform::watch_motion_reduced` arrives (a `UserEvent::Motion` sent through the loop's `EventLoopProxy`), so a
  switch made while the window runs reaches the animator. When on, every value is its target at once and no frame is
  asked for. `--shot` and the tests that draw a frame use `Fx::still()` (`Policy::Never`, and a tooltip delay of zero),
  so they do not depend on time; all 58 `--shots` came out byte-identical to the build before this step.
- **Left:** the scrollbar does not animate (no hover state yet); a toast showing when a page switches is part of the
  old page's picture and fades with it. The toast stack does not use `with_wait_for_lift`, so a new toast enters while
  the ones above lift into place.

### G7: the colour picker (2026-11-26, Windows, cargo 1.99.1)

**Built:** the Lighting page's Colour row is the toolkit's `colour_picker` in a `flyout`, not the eight-swatch
dropdown; a row of the eight swatches stays beside it as quick picks (one click each, `--lighting-rgb`).

- **The row** (`kit::Ctl::Colour`) draws a swatch of `Model::colour` — the colour written last in the session, since
  the G6 can't be asked — and its hex, `#1a2b3c`; a click opens the picker (`Hit::Open(Setting::Colour)`).
- **The picker** (`pick.rs`, `ColourPick`) is anchored to that row and placed inside the window every frame
  (`colour_picker::flyout`, `Layout::new`, `Cache`); it is drawn over the page and the chrome with
  `draw_card_animated` (it fades and rises from the row; at rest under `Policy::Never`), and under the settings dialog
  and the toast. While it is open its card is one `Hit::Blocked` region, so nothing under it can be hit; a press
  anywhere else closes it as a cancel and is not passed on.
- **Writes:** every colour the picker lands on goes through `Desk` as `Setting::Colour` — a press or a key at once, a
  drag throttled at the sliders' 80 ms, the release's value always — and through `Action::LightingRgb`, so the reports
  are the CLI's `--lighting-rgb R G B` (checked against `writes.json`, which has 0 0 0, 12 34 56, 17 34 51, 255 0 0
  and 255 255 255). The value is the colour as 0xRRGGBB in `Val::Int` (`intent::rgb_val` / `rgb_of`).
- **Escape, or a press outside,** goes back to the colour the row showed when the picker opened, written back only if
  something was written during this open. Enter accepts, sending the last colour if it did not go. Undo is one step:
  the colour before the gesture.
- **The ring** follows the pending value (`Desk::shown`), so it moves with the picker.
- Away or not read: the row and the quick picks are inert with the reason, as before.

**Run:** `cargo fmt --all --check`, `cargo clippy --release --workspace --all-targets -- -D warnings` and
`cargo test --release --workspace` pass (81 tests in `g6-gui`, 126 in the workspace). `--shots` renders 58 pictures,
two of them the picker open over the Lighting page (`busy-picker-lighting-{light,dark}.png`). New tests, all on the
fake device (none opens the G6): a drag in the picker's square sends at most one write per 80 ms over 400 ms of
dragging and the release sends the last colour; every report sent is the CLI's for that colour; Escape after a drag
writes the colour from before the open back; a press away from the card closes it and writes nothing; the open card's
whole rectangle is `Hit::Blocked` and stays inside the window; a quick-pick swatch is the CLI's write for its colour,
and 12 34 56 is the CLI's write for `--lighting-rgb 12 34 56`.

**Not verified:** anything with a hand on the window — the press, the drag, the keys (Tab, the arrows, Enter, Escape),
the hex field's caret, the fade in — and the G6 in the new colour. The picker shots are drawn offline. The colour is
still not read back, so the row shows "—" until something is set in the session, and a cancel with nothing known
before the open keeps the picked colour, because there is none to put back.

### G6 meters: Run / Not verified (2026-11-26, Windows, cargo 1.99.1)

**Built:** the Mixer page's live playback level (device-side item 2, the playback part of step G6), from Windows'
`IAudioMeterInformation`.

- **The thread** (`rust/g6-gui/src/levels.rs`, named `g6-meter`) is the only place the meter is opened: it calls
  `g6_osaudio::open_output_meter()`, which is the G6's own playback endpoint (the first active render endpoint whose
  name matches "BlasterX G6"), not Windows' default render endpoint. It reads `GetChannelsPeakValues` — left and right
  for a stereo endpoint, the one reading twice for a mono one — at 30 Hz (33 ms), and hands each reading to the window
  through the winit proxy (`UserEvent::Levels(MeterEvent)`: `Opened`, `Peaks`, `Unavailable`). It is neither the HID
  worker nor the UI thread, and the meter's COM pointers never leave it.
- **When it runs:** `levels::should_run(page, visible)` (a pure function) is true only on the Mixer page of a window
  that is there to see: after its first frame, not minimised, not occluded. A page switch and a minimise/restore start
  or stop it (on Windows a minimise comes as a resize to 0 x 0; `Occluded` is handled too, though Windows does not
  report it); `LevelsHandle` sends one command per change, and the thread is joined on exit. A failed open says
  `Unavailable` and is retried every 2 s while the page stays open (the G6 may be plugged in).
- **Frames:** `Meters::apply` feeds the toolkit's two `LevelMeter`s and reports whether the picture changes; a silent
  reading once both are at rest changes nothing, so no frame is asked for. While they are moving, `Meters::next_wake`
  (33 ms) joins the animator's deadline in the loop's `WaitUntil`. The thread keeps polling silence; the window sleeps.
- **Drawing:** `mdshared_ui::meter::draw_meter` (upright) in the Playback strip's two 5 px tracks, so the peak hold and
  zones are the toolkit's; `draw_stereo` is not used because the strip's tracks are 5 px wide with a 5 px gap rather
  than the toolkit's split of one rectangle. Every other strip (Line In, External Mic, SPDIF In, Mic, What U Hear)
  keeps its flat tracks with "no meter" under them for now, and so does Playback when the meter can't be opened: no
  fake levels.
- **`--shot` and tests:** no thread and no audio. The busy sample draws `Meters::busy(now)` — a held peak (0.8 and
  0.6) 300 ms before `now` and a quieter level (0.45 and 0.3) at it, all fixed instants — so the shot is the same
  every time and shows the hold line above the bar; the live and away samples have no source and say "no meter".
- **Reduced motion** does not stop the meter: a level is data, not decoration. Its deadline is independent of the
  animator's `Policy`.
- **`g6-osaudio`** gained `OutputMeter::peaks()` (the endpoint's first two metering channels; a failed read gives
  zeros). `peak()` is unchanged, so the CLI's music effect still reads what it did.

**Run:** `cargo fmt --all --check`, `cargo clippy --release --workspace --all-targets -- -D warnings` and
`cargo test --release --workspace` pass (93 tests in `g6-gui`, 138 in the workspace). `--shots` renders the same 58
pictures; the busy Mixer shot shows a level with its held peak in the Playback strip, the live one shows "no meter" on
every strip. New tests, none of which opens a device or starts the thread: the handle sends Start then Stop once per
change; `should_run` is the Mixer page of a visible window only; readings through `Meters` then silence leave no
deadline once at rest; the Mixer's picture changes only below the page's header when there is a source, and the
caption's words are "no meter".

**Not verified:** no level has ever been read from a real endpoint (the window was not run in this step), so the
channel count and order, the meter following the G6's actual output, the 30 Hz pace in the window, the
minimise/occlusion transitions and the join on exit are all unconfirmed. An unplugged endpoint's failed read reads as
0, which shows a flat meter rather than "no meter". The look of the meter in the strip was judged from the offline
shots only.

### Startup from the last status and settling a silent read-back (2026-11-26, Windows, cargo 1.99.1)

**Built:** the window opens on what the G6 said last time, and a write the G6 doesn't answer for is asked about again
instead of being called refused.

- **The cache** (`rust/g6-gui/src/cache.rs`) is `status-cache.json` beside `settings.ini` in
  `%LOCALAPPDATA%\g6-gui\`, written atomically with the same `settings::write_atomic` the preferences use after every
  successful full status read, and read at start. It holds the whole `DeviceStatus` and the mixer view; the JSON is
  written and read by hand (a `"version": 1` guard, no derives and no I/O in `g6-proto`). `serde_json` moved from
  `g6-gui`'s dev-dependencies to its dependencies, already pinned in the workspace: no new third-party code.
- **Startup:** `Model::cached` puts the cache on screen as `Conn::Cached` on the first frame. Every device control
  draws its value but is inert with the reason "Reading the G6…"; the sidebar's device line says the same and the page
  head carries a quiet "Reading…" badge (`Tone::Quiet`), with no banner. The first read replaces the cache
  (`Conn::Connected`, the animator glides changed values). A failed first read falls back to the away banner with the
  cached values still shown and inert. With no cache the window is `Conn::Reading` as before, but its controls are now
  inert with the same "Reading the G6…" reason rather than "Not read from the G6 yet.".
- **Settling** (`desk.rs`): a write whose read-back leaves a readable setting unanswered (`confirmed` is `None`)
  keeps the requested value pending — the pending value is drawn over the model, so it wins over the stale value the
  model keeps — and schedules reads at 1 s, 3 s and 7 s after the write. `Desk::follow_up` sends one worker
  `Cmd::Read { user: false }` when one is due, `Desk::settle_due` joins the loop's `WaitUntil` deadline (and is `None`
  when nothing settles). An answer confirms with the ordinary toast or springs back; no toast is made from silence.
  At 8 s `Desk::timed_out` drops the pending value and says once `"<Label>: the G6 hasn't confirmed the change
  yet."`, keeping what the device last reported (or the requested value when it never reported one).
- **The output rule:** `Model::output_unanswered` records a successful read that left the output out. The model still
  shows the output from before, but `Setting::confirmed` answers `None` for it then instead of `false`, so a switch
  waits for a real answer rather than springing back to the old output.

**Run:** `cargo fmt --all --check`, `cargo clippy --release --workspace --all-targets -- -D warnings` and
`cargo test --release --workspace` pass (103 tests in `g6-gui`, 148 in the workspace). `--shots` renders 62 pictures;
the new ones are `cached-playback-{light,dark}.png` and `reading-playback-{light,dark}.png` (the samples are `cached`
and `reading`). New tests, none opening a device or a window: busy and live `DeviceStatus` caches with and without the
mixer round-trip equal to the original; a damaged, foreign-version, empty-status or missing file is no cache; a save
and load on disk round-trips and a damaged file reads as no cache; the cache sample's values are drawn and every
device control is inert with `Why::Reading` until a read, after which the read's values are live; a silent output
keeps the requested value pending with `confirmed` `None` and follow-up reads due at 1 s, 3 s and 7 s, then the
confirmation toast when the G6 answers; a G6 that never answers gives exactly one "hasn't confirmed" toast (never
"was not set") and leaves the last reported output shown.

**Not verified:** no run on the G6, so the cache on a real start, the first frame's look in the window, and the 1/3/7 s
schedule against the device's real settling time are unconfirmed; the cached and reading pictures are offline shots.
Writing the cache beside the preferences was not tried with a read-only directory or a full disk (a failure is only a
missing cache next time). Several settings left unanswered at once would clear them together but show one toast.

### Mixer writes: Run / Not verified (2026-11-26, Windows, cargo 1.99.1)

**Built:** the Mixer page's Windows controls write Windows' own values through Core Audio, as the Windows volume mixer
does. This supersedes the "Windows' volumes and mutes … stay read only" line of G3/G4 for the strips named below.

- **`g6-osaudio`** (`win.rs`) writes next to its reads, each joining the MTA for the call and using a null event
  context: `set_endpoint_volume` (`IAudioEndpointVolume::SetMasterVolumeLevelScalar`, 0..100 % clamped) and
  `set_endpoint_mute` (`SetMute`) on the G6 endpoint found by the same short name the read uses (`None` is the
  default, or first, playback endpoint — the read's master); `set_monitoring_mute` (`IAudioMute::SetMute`) and
  `set_monitoring_level` (`IAudioVolumeLevel::SetLevelUniform`, clamped to the live `GetLevelRange`) on the topology
  part `group_monitoring` labels. A part without a range has no level write. Other platforms return an error.
  `MonitoringEntry`/`TopologyControl` now carry `LevelRange` (`GetLevelRange`), so a part without one no longer fails
  the whole mixer read; it just stays read only.
- **The write path** (`intent.rs`, `worker.rs`, `desk.rs`): `Setting` has `MasterVolume`, `MasterMute`,
  `RecordingVolume(i)`, `RecordingMute(i)`, `MonitoringMute(i)` and `MonitoringLevel(i)`; `Write` carries a `Target`
  (`Hid(Action)` as before, or `Os(OsWrite)`), and `serve` sends an OS write through `Device::os_write`
  (`RealDevice` calls `g6_osaudio`; the fakes record it). The rest of the desk is unchanged for them: pending value
  drawn at once, 80 ms drag throttle with the release always sent, read-back reconcile against `Model.mixer`,
  spring-back with a toast on refusal or a different value, Ctrl+Z, and the confirmation toast. `Setting::current`,
  `confirmed` and `put` read and write the `MixerView` strips; for a mixer setting `confirmed` answers `None` when the
  read brought no mixer (`Model.heard` is a `DeviceStatus`, so "unanswered" is `mixer: None`).
- **Pages:** the sidebar volume and its speaker-icon mute, Playback's Volume and Mute, the Mixer master and every
  recording strip's fader and Mute, and each monitoring strip's Mute are `Bind::Live`; a monitoring fader is live only
  where Windows reported its range (its position comes from `db_fraction`). A strip with no endpoint is inert with
  `Why::NoEndpoint`, a monitoring level without a range with `Why::NoRange`; "Mute mix" and the speaker setup stay
  read only (`Why::Windows`'s text now says this window doesn't change that one). The Microphone page's Recording
  volume/Mute and Monitoring volume/Mute write the External Mic's strips. `Why::Windows`'s tip no longer claims Core
  Audio is read only.
- **Cache:** `Strip` gained `db_range`, written as `[min, max, step]`; an older cache without it parses as `None`.

**Run:** `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` pass
(113 tests in `g6-gui`, 11 in `g6-osaudio`, 161 in the workspace). No test calls a real Core Audio write: the fakes
record `OsWrite`s and update their own mixer view. New tests: the mixing strips all write while "Mute mix" stays
inert; a master volume drag of 100 moves sends at most 6 writes over 400 ms, the release sends the last value, nothing
goes to HID and the read-back clears it; a mute click is reconciled from the Windows read-back, toast and Undo
included, in the Mixer and from the sidebar's speaker icon; a refused OS write springs back with a toast; a Windows
mixer that keeps another value springs back saying
"Windows has"; a `Target::Os` write reaches `Device::os_write` and not `send`; percent ↔ scalar (with clamping) and
dB clamping/fraction are pure unit tests. `--shot mixer dark` and `--shot mixer light` render without a window; the
default (live) sample has no mixer and shows "—" strips, the Busy sample shows every fader, reading and mute, with
the sidebar's volume knob at 34. Both pictures were looked at: nothing is clipped or overlapped.

**Not verified:** no write ran against a real G6 or this PC's Windows volume (the rule for this step), so the
`Set*` calls, the G6 endpoint names Windows actually reports, whether the monitoring parts exist and report a range,
whether Windows' mixer shows the change at once, and the 80 ms throttle against COM latency are all unconfirmed.
Nothing was clicked in a window: the drag, the Mute buttons, Undo and the tips were only exercised through their
parts in tests. A monitoring level's fader assumes `GetLevelRange` is linear in dB; a part whose range is unusual is
clamped in code but was never seen.

### Lighting effects: Run / Not verified (2026-11-26, Windows, cargo 1.99.1)

**Built:** the Lighting page's Effects card is live: Off, Pulsate, Cycle and Music, the CLI's `--lighting-effect`
set, streamed from the device worker (device-side item 3). This replaces `Why::Effects`.

- **The worker** (`worker.rs`): `Cmd::Effect(EffectRun)` starts or replaces an effect and `Cmd::StopEffect { restore }`
  stops it. While one runs the loop waits with `recv_timeout` until the next frame. That frame is the CLI's
  `effect_frame` turned into `lighting_frame` reports, sent every `FRAME_INTERVAL_S` (1/30 s) on a HID handle held
  open between frames, the way `hold_hid_open` works. Music's level is the CLI's
  `LevelFollower.update(level_to_brightness(peak, MUSIC_FLOOR_DB), FRAME_INTERVAL_S)`. Frames and effect commands
  cause no status read. Writes still go through the queue: an effect change is applied before that turn's writes, and
  a waiting command goes before a frame that is due. A late frame skips the ones it missed instead of bursting. The
  bytes are only `lighting_frame` and `lighting_enable_set_rgb`; g6-proto and g6-cli are unchanged, so the vectors
  were not re-exported.
- **Stopping:**
  - **Off:** the worker puts the colour back with `lighting_enable_set_rgb`, as the CLI does at its end. That is
    the colour set from this window, or the CLI's red when none was set. The model then shows that colour, lit.
  - **A static colour or the light off:** the effect stops first, with no colour put back, then the desk's own write
    goes. A click on the colour already set writes nothing, so the effect puts that colour back itself.
  - **Closing the window:** `Worker::stop` hangs up and waits at most 1 s; the worker puts the colour back first.
  - **A failed frame (unplug):** the worker ends the effect without putting a colour back. It reads the status and
    delivers it with `effect_ended`, and the window shows that reason in a toast.
  - **The window dropping the effect:** whenever it does (a failed read, `effect_ended`, the worker gone), it also
    sends `StopEffect { restore: false }`, so the window and the worker never disagree.
- **The effect itself is session-only** (`Model.effect`, `Model.music_wheel`, never cached, nothing read back); only its
  kind and period are kept in the prefs, to start it again (see the decisions below).
- **Music** reads `worker::Peak`, an atomic holding the louder channel's playback peak. The meter thread writes it,
  and 0 when the meter is stopped or can't be opened. `levels::should_run(page, visible, music)` keeps the meter on
  while Music runs, on any page and when minimised. Those readings ask for no frame unless the Mixer page is on
  screen.
- **The page:**
  - The Effect segment is live: a new effect takes the colour the window shows, a pending pick included.
  - Period shows the effect's own default (2, 6 or 12 s; "—" when Off).
  - "Music: cycle colours" is live only while Music runs (`Why::NeedsMusic`). On, it cycles the wheel; off, it
    uses the colour set here.

**Run:** `cargo fmt --all --check`, `cargo clippy --release --workspace --all-targets -- -D warnings` and
`cargo test --release --workspace` pass (131 tests in `g6-gui`, 179 in the workspace). New tests, all on fakes, use
channels with timeouts and no sleeps:
- each effect's frames match `lighting_frame(effect_frame(…))`;
- Music follows the peak and fades;
- late frames skip ahead;
- a waiting command goes before a due frame;
- an effect sends frames and never reads the status;
- a stop with restore sends exactly `lighting_enable_set_rgb` after the last frame;
- a write during an effect is served and the frames resume;
- hanging up puts the colour back and ends the thread;
- a failing frame ends the effect and says why;
- the queue keeps the last effect change;
- the commands for each choice (the run, Off, a static colour, the Music switch) and the shown colour;
- the page's live and inert bindings;
- `should_run` with Music.

DeepSeek Flash wrote it in two halves (worker; page and app). `cc-reviewer` reviewed the combined change, and its six
findings are fixed:
- re-clicking the current colour left the light on the last frame;
- a pending colour was ignored by a new run;
- the window and the worker could disagree after `effect_ended`;
- Off's colour was missing from the model;
- frames due back to back could starve commands;
- with the worker gone, Music kept the meter running.

Not every fix has a test: the three in `App` (the first, third and sixth) were checked only by reading the code,
because `App` isn't built in tests.

**Not verified (never tried on the real G6, and the window was not run):**
- whether the G6 keeps up with 30 frames a second from the GUI, and what a frame costs on Windows hidapi;
- how Music follows real playback (the meter has never read a real endpoint);
- that Off, a colour pick, closing the window and unplugging each leave the light as described;
- whether the 1 s wait on close is enough;
- review fixes (2026-12-07), none run on Windows or the G6: that closing mid-read now puts the colour back within
  the 1 s wait (the read stops at its next query); that real quantised read-backs (37% as 36%, dB steps) fall inside the
  new tolerance; that a part reachable from both endpoints is now listed once and the first one is the one written;
  that Windows ever reports an unusable level range (treated as none);
- how much a status read (a write's read-back, or the 1/3/7 s settle reads) stalls the frames; a read can take
  seconds, and frames pause meanwhile.

**Decisions (2026-12-07):**
- **Period is adjustable** for Pulsate and Cycle: a Speed row with Faster and Slower, which halve and double the
  period. Each effect starts on the CLI's default (2 s and 6 s; Music keeps 12 s with no control). The CLI's
  `--lighting-effect-period` takes any finite number above 0 (0 means the default; `g6-cli` `run.rs`, the Python
  `_seconds`), and has no upper end, so the buttons never cut that range off and refuse a step that would leave it.
  Choosing another effect resets the period to that effect's default.
- **Stop conditions are unchanged:** a static colour, Off, closing the window and an unplug stop an effect (the light
  switched off does, as before). The volume ring and turning the light on do not. A test pins each.
- **An effect restarts:** the running effect is kept in the prefs: kind and period (`effect`, `effect_period`), the
  colour the window had (`effect_colour`, absent when none was set) and Music's colour source (`effect_wheel`). It
  starts again when the app opens and its first read finds the G6, in that colour, which is also the one put back when
  it ends (red only when none was set). A static colour, Off or the light off clears it; closing the window and an
  unplug do not. If that first read says the light is off (a G6 that powers up dark), nothing starts but the saved effect is kept; only a static colour or Off chosen by the user clears it. A saved
  period the CLI would refuse, or a colour that can't be read, starts nothing. The restart runs after the status cache
  is saved, so the light it turns on is not cached.
- **Quiet reads wait during an effect:** only the desk's refresh re-read (`Cmd::Read { user: false }` after a read that
  left values out) is held, and the window's timer has nothing to wake for. Reads a person asked for, a write's own
  read-back, and the 1/3/7 s settle reads and 8 s give-up after the user's own writes still go. When the effect stops,
  a refresh that was waiting is read once.
- **Faster and Slower keep the effect's place in its round** (the worker moves the start back by the elapsed time
  scaled by the ratio of the periods; only the place in the current round, so a long run can't reach back past the clock's start), so a bright Pulsate does not blink dark.

**Run / Not verified (2026-12-07, Windows, cargo):** `cargo fmt --all --check`, `cargo clippy --release --workspace
--all-targets -- -D warnings` and `cargo test --release --workspace` pass (150 tests in `g6-gui`, 201 in the
workspace). New tests: the period steps and bounds; the stop table (ring, light on, period, Music's switch leave an
effect; colour, Off, light off end it); what the prefs remember and clear; the prefs round trip and their refusal of
bad periods; the restart's run with its colours; the prefs' colour and Music source; phase kept across a period change; a write's
settle and give-up during an effect; the Speed buttons live only for Pulsate and Cycle; the follow-ups waiting and one read
on stop; a write during an effect keeping its read-back. No new command bytes: the frames are still
`lighting_frame(effect_frame(...))` with another period.
- Not run: the window, the real G6, a real restart. `App`'s resume wiring is now tested through `test_app` (resume after the first good read, skipped on a dark G6, the forced light kept out of the cache; prefs and cache paths are None under test, so nothing real is written). Still read-checked only: saving the prefs on a choice,
  `hold_reads` called from `sync_meter`) is read-checked only, as `App` isn't built in tests.
- Not verified: how the buttons look and feel (Faster and Slower are coarse: 2 s goes to 1, 0.5, 0.25 s and so on, and
  a period near one frame, 1/30 s, is allowed as in the CLI); that the G6 takes the restart soon after it is found;
  that a skipped refresh's one read on stop does not stall the light.
- A restart when the G6 is missing at open waits for the first read that finds it; if the user acts first, the
  saved effect is replaced or cleared by that action.

### G11: Run / Not verified (2026-12-07, Windows, MSVC)

**Built:** `tools/release.ps1` builds `g6.exe` and `g6-gui.exe` with `cargo build --release --locked --target
x86_64-pc-windows-msvc`, and packs `dist/mdmix-<version>-windows-x64.zip` (both exes, LICENSE, NOTES.txt with SHA-256s).
The profile was already `lto = "fat"`, `codegen-units = 1`, `strip = "symbols"`, `opt-level = 3`; `panic` stays unwind.
`g6-gui` has `windows_subsystem = "windows"` in release builds (PE subsystem 2; `g6.exe` stays console, 3), so no console
opens; the cost is that `--help`, argument errors and the `--shots` summary print nowhere in a release build (the PNGs are
still written). Sizes: g6.exe 1.41 MB, g6-gui.exe 4.51 MB.
**Not done:** an icon and version resource (decided 2026-12-07: none for now; it would need `winres`/`embed-resource` or an `rc.exe` step plus an
`.ico` that does not exist yet); code signing; the Linux build; the Python GUI was retired the same day (see the follow-up below). Not verified: the GUI exe
launched (not started, to stay away from the device).

**G11 follow-up (2026-12-07): Python removed.** `src/g6_cli` (CLI and GUI), the Python tests, `pyproject.toml`,
`requirements.txt`, `g6_gui.pyw`, `legacy/`, `tools/export_vectors.py`, `tools/rust_fixtures.py`,
`tools/split_by_markers.py` and `doc/python.md` are gone (git history keeps them). Kept as frozen data: `tests/vectors/`,
`payloads/`. (The CLI's `python_output.json` and `tests/parity.rs` were later replaced by `tests/cli.rs` and `tests/snapshots`.) Two Rust tests that read Python source were dropped
(`udev_rule_matches_python`, `version_matches_python`). CI is now `.github/workflows/rust.yml` (Windows: fmt, clippy,
test; macOS and Linux: clippy, test). Release review fixes: the script needs a clean tree and records the commit, writes THIRD-PARTY-LICENSES.txt, the
C runtime is linked statically (`rust/.cargo/config.toml`), and the GUI appends panics and startup errors to
`%LOCALAPPDATA%\g6-gui\g6-gui.log`. The winit licence (Apache-2.0) question is settled by the MIT relicense.

## Tests

- **Protocol:** the vectors, as in `rust-port.md`.
- **UI state, no window:**
  - Model and intent tests against a fake device: the throttle (a drag of 100 moves sends at most one write per
    interval, plus the last one), spring-back on refusal, Undo, and dropping writes on disconnect.
  - Every control maps to one flag, and each flag appears once.
- **Drawing:** a `--shot <page> <theme> <backdrop>` mode that renders a page to PNG, as mdview has. Each page has
  shots in both themes, plus Acrylic. They're for review and regression; byte-compare them only within one build.
  The user approves the look in the running app.
- **Device:** only reads run unattended. Each write test is one change the user agreed to, read back and
  restored. `tests/conftest.py`'s rule carries over: no test touches a real device unless it's marked as a
  hardware test.

## Open device questions (from the mockup README)

Answering each needs one read-back test with the user's permission. Until then the UI does the safe thing noted.

| Question | Until answered |
|---|---|
| What does Direct mode off restore? | Read everything back after the toggle |
| Does Direct mode bypass the decoder and the DAC filter? (More than SBX: answered, see below) | The signal chain draws the bypass over SBX and the EQ only |
| What should Undo re-send for a preset, an output switch or Direct mode? | Undo is disabled for these, with the reason |
| What does "Mute mix" (`--mixer-playback-mute`) do, compared with `--playback-mute`? | Both are shown, labelled with their flags |
| Can an output switch fade inside the write? | No fade; switch at once, as SBC does |
| How does SBC write the speaker setup? | Read-only control |
| Does turning an effect on while SBX is off bring SBX back on? | Show what the read-back says |

Answered on the real G6 (2026-11-24, test UI): turning off the last SBX effect makes the G6 turn SBX off itself,
and SBC shows the same. The SBX switch shows the read-back; this is an expected side effect, not a refusal, so it
must not spring back or show an error.

Answered on the real G6 (2026-12, owner, with a HID capture; bytes in `doc/protocol.md`, "SBX and the EQ"): turning
the EQ on makes the G6 turn SBX on, and turning SBX off makes it turn the EQ off. Direct mode bypasses the EQ as well
as SBX and Scout Mode (by ear). Toggling Direct mode makes the G6 re-enumerate on USB. The window shows the linked
switch from the write's own read-back (a whole status read), notes the link under the SBX and EQ switches, greys the
Equalizer card with the Direct mode banner, and draws the chain's bypass over SBX and the EQ.

### G5: Run / Not verified (2026-12-07, Windows)

**Built:** the ten band handles on the EQ curve are draggable (`Hit::Handle`, `pages::handle_column/handle_track`,
`App::grab_handle`). A press within 14 px of a handle takes it; the pointer's height goes through the toolkit's upright
slider over a track shifted by the preamp (the curve draws band plus preamp, the write is the band alone, in 0.5 dB
steps, clamped to the range). From there it is the band slider's own path: `Capture`, `Desk::intent` with
`Phase::Drag`/`Release` (one write per 80 ms, newest wins), read-back, spring-back on refusal, Undo, and the same
gating (away, reading, no status). No new write, command bytes or throttle. The preamp has no handle: it moves the
whole curve, so its slider (the "Pre" column) stays its control. New tests: handle height to dB (with preamp offsets),
clamping and half-dB rounding, a handle drag coalescing writes through the desk and the fake device, ten handles drawn.

**Review fixes:** a handle is taken where the toolkit's thumb stands (`slider.press` at `thumb_center`), never jumped:
the press keeps the band wherever on the handle it lands (up to 14 px), and also when the preamp has pushed the handle
past the plot's end (drawn clamped); `Capture::dy` makes the drag move the band by the pointer's travel. The handle's
arithmetic reads the plot as drawn (`Hits::add_whole`/`whole_of`), not the region the scrolled view cut. Gated or unread
bands put `Hit::Inert` over their column, as the band sliders do.

**Not verified / known:** nothing was dragged in a real window, and nothing was written to the G6; the held-handle look,
the cursor over a handle and the feel of the 14 px reach are unchecked. The track is fixed at the press, so a preamp
read-back that changes mid-drag shifts the mapping only at the next press. The same scroll problem exists, from before
G5, for `Hit::Slide` and `travel_rect` (they take the cut region as the slider's track); not fixed here.

### Fixes after 0.6.0: Run / Not verified (2026-12-08)

**Built:**

- An output switch is a part of its own in the worker's queue, and the parts after it wait for it. A switch counts as
  made only when a read-back shows its output. A switch that failed, or that the G6 still contradicts, stops the parts
  after it ("not sent: the output switch before it failed", "not sent: the G6 still reports …").
- A per-output write (EQ, its preset, SBX and its profile) meant for the output the G6 was last read not to be on is
  refused, across turns: "not sent: the G6 reports …". A per-output value still waiting goes before a switch, and a
  read from before the switch does not drop it.
- A failed read-back no longer calls a sent write unmade. The drop notice is said over a confirmation, below an error.
- Lighting: picker writes stop a running effect; Cancel restarts the effect in its own colour (or the colour it
  restarts in, when none is known); an abandoned drag puts its pending value back and settles with a read; lighting
  profiles keep their effect speed; a failed save puts the store back and does not say Saved; swatches save and
  remove the colour the page shows.
- A window hidden in the tray stops the meter, unless the Music effect follows the level.
- The OS-audio side's warning about two G6s reaches the GUI's log. The HID side picks its own first G6; nothing ties
  the two to the same unit.
- macOS: one running copy per user, through a lock file in the data folder (`flock`). A second start ends; run from
  the .app bundle, it first reopens the running app with `open`. A lock that can't be taken for another reason lets the start go on and is
  logged.

**Not verified:** none of this has been run on a real G6 or in a real window. The macOS code has not been compiled.

**Deferred design items:** none.

### After 0.7.0: the output switched outside the window (#31, 2026-12-20)

**Built** (`watch.rs`, `worker.rs`, `desk.rs`): the G6 follows its headphone jack by itself (`doc/protocol.md`,
"Output"), and the window only read it on a command.

- The worker asks for the output alone, one query, every second when it is idle and between an effect's frames. It asks
  once more after 300 ms when the answer differs from the last read, then reads the whole status. Nothing else polls:
  the path comes from the last lookup, so the G6 is listed every 3 s as before. While an effect runs the query uses the
  frames' open handle, waits at most 15 ms, and goes out only when that fits before the next frame.
- No answer is neither a switch nor an unplug; the next query then waits 3 s. At most 20 such reads a minute.
- A read in a turn that wrote to the G6 can show a wrong output, so it settles nothing (`watch::Known`).
- The per-output memory hears of the switch at once (`g6_device::note_output`): the left output's entry is dropped as
  stale. A switch made by `g6` through the same memory is told apart by its last target, and a switch of the window's
  own that shows late keeps the entry it just made.
- The window says "The G6 switched to Speakers.", lets go of a slider of the output left without writing or judging it,
  ignores a held arrow key until it is pressed again (the desk ends the slider's gesture, and a key's repeats only go on
  with one), and drops an Undo step of that output.
- Right before a write that belongs to one output (the EQ, SBX, its levels) the worker asks for the output, and refuses
  the write when the G6 is on the other one: the last read can be a second old. No answer: the last read stands.

**Not verified on the G6:** the polling itself. The figures (1 s, 300 ms, 15 ms) are chosen, not measured.

### After 0.7.0: playback muted while the output is switched (#30, 2026-12-20)

**Built** (`quiet.rs`, `worker.rs`, `g6_osaudio::playback_mute`): switching the output during playback could make a loud
jump. The worker now mutes the G6's playback endpoint (the mute of the window's own Mute button) right before the switch
goes out (30 ms before it), asks for the output until the G6 reports the new one (1.5 s at most), waits 150 ms and
sends the saved EQ and SBX before unmuting only if a fresh query still names the target. The same confirmation
applies with muting disabled when there are values to restore. Silence or another output releases the mute
before the full read-back, which can still confirm the target and allow one restore. A skipped or failed
restore is reported and leaves the saved settings intact.

- Playback that is muted already, or whose mute can't be read, is left alone. A mute that fails doesn't stop the switch,
  and nothing is owed for it when the endpoint then reads unmuted.
- The unmute is made on every way out: a failed or unconfirmed switch, the window closing (before a lighting effect's
  colour is put back), a panic of the worker or of the window. It is tried three times, then said ("Playback is still
  muted: …", kept until the window is in sight) and tried every 3 s, so a G6 unplugged half way is unmuted when it is
  back.
- `muted-for-switch.txt`, next to the settings file, names the endpoint from before the mute until the unmute is made, or
  until the person's own mute is written. A start that finds it unmutes, whenever the G6 is there and also with the
  option off, so a killed process, a logoff or a power cut leaves nothing muted for good. Where the file can't be
  written nothing is muted. A damaged one is removed.
- A debt whose endpoint isn't found three times in a row, over 6 s or more, while another endpoint of the G6 answers (it
  was renamed or disabled) ends: that is said once, and switches are muted again. A note that can't be deleted is
  emptied, and tried again while the worker idles and as it ends.
- Closing waits 1 s for the worker as before, and up to 5 s only while the unmute is still to be made. An `amixer` call
  is given 2 s.
- A mute the person asks for in the window meanwhile wins: the worker looks at the commands waiting before it unmutes.
  Asked for, taken back and closed, the last one counts. One that goes to another endpoint (the default moved) leaves
  ours to be undone.
- The mixer is read after the unmute, and a mute still held for the person's own write is shown unmuted until that write
  is made, so the window never shows or saves ours as the person's.
- A switch whose first read is cut short by the window closing is not sent.
- Settings dialog, Device: "Mute while switching output", on by default (`mute_switch` in the settings file). The `g6`
  command line is unchanged.
- Windows (`IAudioEndpointVolume`), macOS (Core Audio) and Linux (`amixer`, the Speaker switch) all read and write it.
  Elsewhere there is no playback mute, and the option is not shown.

**Not verified on the G6:** whether the jump is gone. The 30 ms (`MUTE_LEAD`) and 150 ms (`UNMUTE_SETTLE`) are not measured.

**Limits:** a mute made in the system's own mixer or with a media key during the switch can't be told from mdmix's and is
undone; so is one made there between a kill and the next start.

## Small window and device facts (branch `f/small-window`)

- **Mixer at 760 x 600 (design item #27).** A mixer group's height follows the page's view: `kit::rack_h(avail, lines)`
  is the view's height below the page header divided over the lines of groups, between `RACK_MIN_H` (220 px, the
  fader keeps about 60 px, 80 with a level meter) and `RACK_H` (340 px, as before). Groups that would need another
  line with every strip as wide as the widest name (`strip_w`) are placed with each strip as wide as its own name
  (`strip_widths`, at least 60 px, the master 92 px, and wide enough for "no meter"), but only where that saves a
  line (a window a little wider keeps the uniform strips, so the width does not jump). Playback and Monitoring share a
  line at 760 px and Recording goes under them. Strips never leave their card: where even the narrow ones don't fit they
  are scaled down. Names are measured, so a wider font (Linux CI, DejaVu Sans) gets wider strips, or wraps the group onto
  the next line, and a name is never cut. The bottom card (Output, ...) may still need a scroll. Compared with
  before: the default window (1180 x 780) now has all three groups on one line (Recording used to wrap), and the
  "no meter" words no longer sit over the fader's end.
- **Device facts in Settings (design item #26).** Firmware, Connection and Transport are plain information: label and
  value in the text's ink, a muted help line, no field. The toolkit's paged form has no such row at this pin
  (`settings::Form::show_as_value` is on its inline form only), so the three rows stay disabled rows (their place, no
  focus, no pointer) and `dialog::paint_facts` draws over them in the same picture (the toolkit's row offsets for the 40 and 45 px rows, the value cut with an ellipsis so the label keeps its room, the dialog's border untouched). The right fix is a toolkit
  `pages::Item::value()` mirroring `show_as_value`; then `paint_facts` goes.
- The window's title row no longer shows the firmware version.

### Input across controls and overlays

A slider accepts key repeats only from the key driving its gesture. Settings and the colour picker check where the
press began before accepting repeats. Settings also checks whether horizontal arrows began in its page list or in
the form. Opening Settings releases a pointer slider and requests a frame immediately. A sync with identical
Settings pages preserves a pointer press in progress.

Windows accessibility uses endpoint-specific IDs for the controls behind each endpoint's gear. The colour
picker exposes Brightness for vertical square adjustments and Saturation for horizontal ones. Cancelling a colour
preview clears its Undo step even when the preview already settled. A mouse press on a slider first finishes any
pending reader slider gesture.

## In-app updates

Settings → Updates holds the app version, automatic checks and Check now. The update banner sits below the title
row and above the page and sidebar. It uses the toolkit's InfoBar with the same keyboard focus handling as the
page's buttons. A disabled Update button keeps its accessible name and bounds during a check. `--shot playback light --size 760x600 --update available` renders it without a window or device.
`download` and `installing` show the manual-download and busy states. See [Updates](update.md) for the release
contract and the order in which the device worker, installer and restart run.
