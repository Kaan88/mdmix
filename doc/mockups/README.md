# GUI mockups for the Rust rewrite

> Historical: the mockups are frozen, and the "Python GUI/app" and `src/g6_cli/...` mentions below refer to the Python
> version removed on 2026-12-07 (git history).

One static mockup of the G6 control app in the look of `mdshared-ui`
([markdown-shared-rs](https://github.com/Kaan88/markdown-shared-rs)): `01-sbc-sidebar.html`. `index.html` introduces it.

It is one app with the Sound Blaster Command layout: a device header (name, output, master volume, speaker setup) over
a page list, and the chosen page at the right. Pages: SBX Acoustic Engine, Equalizer, Playback and decoder, Mixer (a live
console of channel strips), Recording, Lighting, Signal chain (the sound's path as stages) and Settings.

- The file is self-contained (inline CSS and JS, system fonts, no network). Nothing talks to a real device.
- Sample state: firmware 2.1.250903.1324, Speakers, Direct mode on, EQ preset Rock. With Direct mode on, SBX and Scout
  Mode are shown bypassed and disabled; turn Direct mode off to try them.
- A link can set the look and the page: `01-sbc-sidebar.html#theme=Light&backdrop=Acrylic&corners=Small&wall=0&page=mixer`.

## Design rule: every change applies at once

The app works like Sound Blaster Command. There is no preview mode and no apply step anywhere.

- Switches, segmented choices, presets, colour picks and profiles take effect on the click.
- Sliders and EQ points take effect while they are dragged, throttled, and send the final value on release.
- Feedback is a small status line in the window: what changed, in words ("Output: Headphones, volume 34",
  "Direct mode on · SBX off, SPDIF-Out Direct off"), and an **Undo** button (also Ctrl+Z). A drag speaks once, on
  release. The matching CLI flag is the line's tooltip. It is not a command preview.
- Undo sends the settings as they were before the change, at once. One step per control: a drag, held arrow keys or a
  run through a dropdown go back to where they started.
- A volume never jumps: its knob is dragged from where it is, and a press beside the knob moves one step (10) towards
  the pointer. The End key does not send a volume to 100. Other sliders (effect levels, EQ) still go to the pointer.
- A refused write: the control springs back to the device's value and a short error shows ("The G6 did not take the
  change. Nothing was changed."). In the mockup: switch on "Writes fail" in the bottom bar, then change anything.
- The G6 away: a banner with "Try again" over the page, a "Not connected" badge in the title bar, the device controls
  disabled (not only dimmed), the meters stopped. Pages, the settings dialog and the appearance settings keep working.
  In the mockup: switch off "G6 connected" in the bottom bar.

For the Rust build this needs two things:

- **A throttle per control.** A drag produces far more values than the device should get. Each control keeps its
  latest value and sends at most one write per interval (the mockup uses 80 ms for the status; Sound Blaster Command's
  own rate is worth measuring from a capture), then always sends the last value on release. Writes for one control
  must not queue up behind each other; the newest value replaces a waiting one.
- **A read-back to reconcile the UI.** After a write (and after a failed one) the app reads the setting back
  (`g6_status` for HID settings, Core Audio for volumes, mutes and the speaker setup) and shows what the device
  reports. That is what makes the spring-back honest, and it also catches changes that pull others with them
  (Direct mode turning SBX and Scout Mode off) and changes made on the device itself (the volume knob, the SBX button).
  Settings without a read-back (RGB colour) can only show the last value sent.

## Speaker setup

Stereo / 5.1 / 7.1, kept per output (Speakers and Headphones) as in the Python GUI's Speaker Layout section, and
applied on the click like everything else.

- A compact control under the master volume, for the current output. The same on the Mixer page's lower row.
- A "Speaker setup" card with one row per output on the Playback and decoder page.
- The output stage of the Signal chain shows the current setup.
- Windows sets it through the speaker setup of the G6's playback endpoint (what Sound Blaster Command changes; the
  Python app reads it from `PKEY_AudioEndpoint_PhysicalSpeakers` in `src/g6_cli/g6_os_audio.py`). Linux is not covered.

## The Mixer page

Three groups of vertical strips, each strip with a level meter, a fader, its value and a Mute button. The groups wrap
under each other when the window is narrow.

- Monitoring: Line In, External Mic, SPDIF In, Mic monitoring.
- Recording sources: Line In, External Mic, SPDIF In, What U Hear, Mic recording.
- Playback: the master strip for the current output with left and right meters, and the "Mute mix" switch.
- A lower row with what belongs beside the faders: output, speaker setup, mic boost, Direct mode.

A muted strip shows no level. The meters in the mockup are sample movement scaled by the fader. The Python app has
no per-source metering (only the playback peak for the music lighting effect, through Core Audio's
`IAudioMeterInformation`), so real meters are new work and Windows-only at first.

## The Signal chain page

A page of the same app, in the sidebar above Settings. It draws where the sound goes and what each stage is doing now.

- Playback: PC audio → Decoder → SBX → Equalizer → DAC → the current output. Direct mode is a bypass
  drawn over the SBX stage; its button switches Direct mode.
- Microphone and inputs: Mic in → Mic boost → Voice Clarity → Recording and Monitoring → Mixer.
- Device: Lighting and the G6 itself (firmware).
- Each stage shows its state in a line (preset name, "Bypassed", "Muted", volume and speaker setup) and a lamp.
- **A stage opens its page**: Decoder, DAC and the output open Playback and decoder; SBX, Equalizer,
  Lighting open their own pages; Mic boost and Voice Clarity open Recording; Recording, Monitoring and Mixer open
  Mixer; G6 opens Settings. A page opened this way shows a "Signal chain" button in its header to go back; opening a
  page from the sidebar does not.
- Stages that have one switch carry it (SBX, Equalizer, Lighting; Voice Clarity has no write of its own, so its
  stage has none, and the noise reduction switch is on the Recording page). They and the Direct mode button
  apply at once, like every other control. The chain holds no settings of its own.
- Wide, a lane runs from left to right and its stages share the width. When the page area is narrower than 730 px,
  each lane is a column from top to bottom and the bypass runs down the right of the SBX stage. Nothing scrolls sideways.
- The keyboard follows: opening a stage puts the focus on the page's "Signal chain" button, and that button puts it
  back on the stage.

## The transparency settings of the toolkit

The toolkit has **one** transparency setting. There is no opacity slider, no blur amount and no per-surface option;
the mockups add none.

| Setting | Choices | Where it lives in markdown-shared-rs |
|---|---|---|
| **Window backdrop** | Off · Mica · Acrylic (default Off) | `crates/mdshared-app/src/backdrop.rs`: `Backdrop`, `TITLE`, `LABELS`, `HELP` ("Windows 11. Behind the bars and the side pane."), settings-file values `off` / `mica` / `acrylic` |
| Theme | System · Light · Dark | `crates/mdshared-ui/src/theme.rs` (`DARK`, `LIGHT`); the row `Row::choice(.., "Theme", &["System", "Light", "Dark"], ..)` in `settings.rs` and `specimen.rs` |
| Window corners | Square · Small · Round (0 / 4 / 8 px) | `crates/mdshared-ui/src/corners.rs`: `Corners`, `SETTING_LABEL`, `LABELS` |

How the backdrop works there, and how the mockups imitate it:

- `crates/mdshared-ui/src/frost.rs`: the chrome (title row, bars, side panes) is drawn in its flat colours, then one
  key colour is taken out again and becomes transparency (`key_colour`: the darkest of title, bar and pane in the dark
  palette, the lightest in the light one). The other two chrome colours stay as a faint lightening or darkening.
  `veil()` keeps part of the key colour over the backdrop: Off 255, Mica 0, Acrylic 150 of 255.
- Only chrome is frosted. Pages, cards, menus and dialogs stay opaque. Which regions are chrome is the application's
  choice: here the title row and the sidebar.
- The chrome is frosted only while the window has the keyboard (`Frost::sync`); otherwise it is flat.
- The system calls are `platform::set_backdrop` on Windows 11 and `blur.rs` (`org_kde_kwin_blur`) on KDE Plasma
  Wayland, where Mica and Acrylic are the same blur.

In the mockups (`_src/base.css`): the window gets `backdrop-filter` and the key colour with alpha; `.c-title`,
`.c-bar` and `.c-pane` get the leftover tints (dark: white at 3.7 %, 1.4 %, 0; light: black at 4.9 %, 0, 0.8 %,
worked out from the palette as `key_out` does). Mica is `blur(90px)` under 80 % of the key colour, Acrylic
`blur(28px)` under 62 %. These two alphas are estimates for the system's own tint plus the veil, not measured values.

The mockup has the three settings twice: in the app (the sliders button in the title bar opens the toolkit's
settings dialog; they are also on the Settings page) and in the bar at the bottom.
The bar also has four mockup-only switches: "Window focused" (to show the flat state), "G6 connected" (off: the app
without the device), "Writes fail" (on: a refused write) and "Wallpaper".

## Toolkit elements reused

| Element | Values | Source |
|---|---|---|
| Colours | Both palettes: page, title, bar, pane, text, muted, faint, hover, press, on, line, accent, on_accent, field, popup, popup_line, thumb, danger, warn, warn_bg | `theme.rs` |
| Fonts | `Segoe UI Variable Text, Segoe UI, Inter, Noto Sans, Cantarell, DejaVu Sans`; mono `Cascadia Mono, Consolas, Courier New` | `gfx.rs` |
| Title row | 40 high, caption buttons 46 wide with 10 px icons, close hover in `danger`; bars 44 high | `chrome.rs` |
| Window | corner radius 0 / 4 / 8; shadow extent 36, sigma 12, drop 6, peak 0.35 | `corners.rs`, `shadow.rs` |
| Toggle | 40 × 20 pill, knob 12 (13 hover, 14 pressed), accent when on | `settings.rs` `draw_toggle` |
| Segmented choice | 28 high, frame radius 6 in `field` / `line`, chosen segment radius 4 in accent, semibold | `settings/pages.rs`, `segments.rs` |
| Dropdown, stepper | 28 high, radius 6, `field` / `line` | `settings/pages.rs` |
| Buttons | radius 5; popup mixed 4 % with text, `popup_line` edge | `overlay.rs` `draw_dialog_button` |
| Rows | 34 high, 40 with a help line; label 13.5, help 11.5, control text 13; child indent 16 | `settings/pages.rs` |
| Side list | items 34 high, radius 6, `on` fill, accent mark 3 × 16 at 4 px | `settings/pages.rs` |
| Cards and dialogs | `popup` fill, `popup_line` edge, radius 10, header 40 with a ×, window dimmed 45 % dark / 28 % light | `settings/pages.rs`, `overlay.rs` |
| Focus ring | accent, 3 px out, 1.5 px of the ground between | `settings.rs` `ring` |
| Pane | head 40 with an 11 px semibold muted title | `pane.rs` |
| Notice bar, status line | warn colours; popup fill with `popup_line` edge | `notice.rs`, `overlay.rs` (toast) |
| Icons | path data on a 16 grid, stroke 1.25, round ends: close, minus, plus, right, warn, info, check, reload, save, folder, sliders, window buttons | `glyph.rs` |

Not in the toolkit, drawn new in its style (to be written for the Rust build):

- **Slider**, horizontal and vertical, with a centre zero for ±12 dB. `mdshared-ui` has a stepper but no slider.
  Drawn like the toggle: `field` track with the toggle's edge, accent fill, accent knob with a ring of the ground.
- **Channel strip** (vertical slider, level meter, mute button) and the strip groups of the Mixer page.
- **EQ curve** with draggable points, **colour swatches**, the **lighting ring** preview, the **stage boxes and
  wires** of the Signal chain page.
- Nine icons: speaker, muted, mic, bulb, wave, chip, mixer, chain, spark.
- Lit badges (SBX, SCOUT, DIRECT, "Not connected").

## Mapping to mdshared-ui for the Rust build

| Part | mdshared-ui |
|---|---|
| Window and chrome | `chrome` title row with `draw_win_button`; side pane (`pane::draw_head`, list rows as in `settings/pages.rs`); frost areas: title row and pane |
| Settings pages | Lists of `settings::Row`s grouped in cards: `Row::Toggle`, `Row::Choice` (segmented or dropdown), stepper, plus the new slider row. `Item::child` and `Item::disabled` (with the reason in the help slot) fit the "Direct mode is on" case |
| Mixer page | The new strip widget in three cards |
| Signal chain page | Stage boxes are cards used as buttons, wires are 2 px fills; a stage's click sets the page of the side list. No state of its own: it draws from the same values as the pages |

The settings dialog is `settings/pages.rs` (`Form`, `Page`, `Item`) with an Appearance and a Device page.
The status line is the toolkit's toast, kept to one short line.

## Mock behaviour that is not confirmed device behaviour

- Turning Direct mode off restores SBX to its earlier state. What the G6 does must be checked.
- Direct mode is drawn as bypassing only the SBX stage (Signal chain page). `doc/parity.md` leaves open whether the decoder mode and
  DAC filter apply while it is on.
- Profile names, mixer levels and the meters are invented samples.
- Picking a profile from the list loads it at once. "Load…" and "Save…" stand for the file dialogs.
- Direct mode and SPDIF-Out Direct turn each other off, as the Python GUI does it (`_set_direct_mode` in `gui/app.py`).
- Undo restores every device setting of the mockup's state table. The Rust build has to decide what it re-sends: the
  one changed setting and the ones it pulled with it.
- "Try again" in the banner always fails here.

## Aligned toggles and the Smart Volume mode (2026-12-09)

`toggles-smartvol/index.html` compares five variants for two pieces of feedback on the running app: toggles staggered
after labels of different lengths (Signal path, Voice Clarity), and the Smart Volume mode that belongs under the
Smart Vol knob (Acoustic Engine). Unlike `01-sbc-sidebar.html` these are drawn from the Rust app's own tokens and
sizes (`rust/g6-gui/src/kit/metrics.rs`, the toolkit's dark palette); `now-*.png` are `g6-gui --shot` crops of the app
today, and `variant-*.png` are headless-Chrome renders of `index.html#only=a` … `#only=e`. Self-contained: inline CSS
and JS, system fonts, no network.

## Editing

The mockups are **frozen** (2026-12-07): `01-sbc-sidebar.html` was generated by a Python script (`_src/build.py`) that
was removed with the rest of the Python code (it is in the git history, with the EQ preset source it read). `_src/`
keeps the sources it was built from. Edit the HTML file by hand if a mockup must change; the running app
(`rust/g6-gui`) is now the reference for the look.
