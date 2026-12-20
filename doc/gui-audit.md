# g6-gui on the toolkit: audit and redesign (2026-12-07)

`rust/g6-gui` is built on `markdown-shared-rs` (`mdshared-ui`, `mdshared-app`, `mdshared-text`), pinned at `1d01634` (was `7613c96` when this audit was written).
This is an audit of where it drew or computed by hand what the toolkit at that pin already has, what was done about
it on branch `f/gui-toolkit`, and what the toolkit lacks. Line numbers under "was" are on `f/g0-proto` at `61e1f68`.

Read with the toolkit's `docs/CATALOGUE.md` at the pin. The earlier surveys in `docs/toolkit-suggestions-2026-12.md`
list pieces that need a newer pin; nothing here does.

## Verdict: a partial redesign

The drawing kit and the page layout were redesigned completely. The window loop, the write path and the device code
were left as they are.

Why not all of it:

- **The reinvention was concentrated in one layer.** `kit.rs` drew eight controls of its own and laid rows out
  with fixed numbers; `pages.rs`, `frame.rs` and `dial.rs` drew on top of it. Below that layer the design is sound
  and well tested: a typed `Setting` per control with one CLI flag (`intent`), pending values, throttle and
  read-back (`desk`), a worker thread (`worker`), an immediate-mode frame that records hit regions (`Hits`). That
  part does not duplicate the toolkit; it is the application.
- **The window loop cannot be checked without a window.** The toolkit has a window host (`host`, feature `host`)
  that would replace `app/mod.rs`'s winit loop, softbuffer present, wake-ups and tray hiding. Moving onto it is
  the other half of a complete redesign. This branch may not open the window on the desktop, and a loop, a tray
  icon and a one-instance hand-over that were only compiled are not a result. It is listed under "Left for a
  later branch" with what it takes.
- **The approved look had to survive.** The page set and order, the sidebar, one row per endpoint with its gear,
  tips, the dials with their switches, the speaker test and the tray options are all as they were. A rewrite of
  the layer that draws them was enough to put every one of them on the toolkit's widgets.

## What was reinvented, and what replaces it

Done on this branch unless the last column says otherwise.

### Widgets

| Was (hand-drawn) | Toolkit API now used | Note |
|---|---|---|
| `kit::toggle`, `toggle_at`, `Env::toggle` (`kit.rs:497-506`, `651-694`): a copy of the toolkit's switch, pixel for pixel | `toggle::draw_toggle_animated`, `Toggle`, `toggle::Look` | Gains the hover and pressed knob and the focus ring |
| `kit::draw_seg_with`, `seg_width`, `SegKind` (`kit.rs:696-865`): a segmented choice with its own sliding fill and hover fades, 170 lines | `segments::draw_selector_animated`, `segments::bar_width` | The 24 px "small" kind and the equal-halves kind are gone (see gaps) |
| `kit::slider` (`kit.rs:869-894`) and `pages::vslider` (`pages.rs:724-748`): a groove, a fill and a knob, flat and upright | `slider::draw_animated`, `Slider::vertical`, `slider::Look` | The window already dragged with the toolkit's `Slider` and corrected for the 2 px difference in travel (`app.rs:69`, `travel_rect`); that correction is gone |
| `Env::glide` (`kit.rs:510-520`): a slider's thumb gliding to a new reading | `slider::draw_animated` does it | |
| `kit::dropdown` (`kit.rs:902-914`): a closed dropdown | `dropdown::draw_dropdown_animated`, `Dropdown`, `dropdown::Look` | The open list was the toolkit's `menu::Menu` already |
| `kit::button`, `button_fill_of`, `Env::button` (`kit.rs:584-588`, `922-934`) | `controls::button::draw` (`Kind::Secondary`, `Kind::Primary`), `button::width`, `button::Look` | |
| `draw_gear`, `draw_mute` (`kit.rs:1683-1741`), the sidebar's mute and the title row's settings button (`frame.rs:292-300`, `421-440`): an icon on a hand-mixed hover box | `controls::icon_button::draw`, `Look::open` for an open gear | |
| `kit::badge`, `badge_w`, `Tone` (`kit.rs:937-960`) | `controls::display::draw_badge`, `badge_width`, `BADGE_H` | A pill, 22 high, as the toolkit draws it |
| The card's frame and header line, a sub-heading's line, the strips' dividers (`kit.rs:1875`, `1889`, `1829`; `pages.rs:1201`) | `controls::display::draw_card`, `draw_divider` | |
| `kit::wrap` (`kit.rs:971-991`): word wrap by measuring | `Painter::paragraph`, `paragraph_height` | Notes, the page's description, a chain stage's second line |
| `Env::focus_ring`, `tone_ring`, `button_ring`, `ring_for` (`kit.rs:528-556`): an accent frame behind a control | each widget's `Look::focused`; `focus::draw_ring` for a chain stage | |
| `dial::arc` (`dial.rs:33-56`): an arc built from small quads | `Painter::arc` (inside `knob::draw_knob`) | |
| `dial::draw`, `dial::track` (`dial.rs:26-31`, `60-100`): a 270° dial, and a 200 px upright track placed under the pointer so a drag does not jump | `knob::Knob` (`press`, `drag(.., fine)`, `release`) and `knob::draw_knob` | Same sweep, same 200 px travel; Shift now turns ten times finer. The number stays in the middle, drawn over the knob |
| The connection banner and the pages' notices (`frame.rs:546-583`, `654-665`): two boxes with a glyph, one line cut short, a 24 px Retry | `infobar::InfoBar` (`Severity::Info` / `Warning`, `action`), `draw_infobar`, `height`, `parts` | The long "not connected" text wraps instead of being cut |
| `frame::caption_button` (`frame.rs:314-349`): the toolkit's caption button redrawn to add a hover fade | `chrome::draw_win_button_animated` | |
| A tip on one line (`frame.rs:222`, `Bubble::tip`) | `overlay::Bubble::tip_wrapped` | Needed once a row's help is a sentence |
| `icons::SLIDERS`: a copy of the toolkit's path | `glyph::SLIDERS` | |

### Layout

| Was | Toolkit API now used |
|---|---|
| `layout_row`, `RowLay`, `LABEL_COL = 220`, `ROW_MAX_W = 680`, `COL_SLIDER_W`, `MUTE_W` kept by every slider "with or without one" (`kit.rs:1355-1470`): three fallbacks in arithmetic | `layout::Flex::row` over four cells (label, leading icon, control, trailing icon), `Flex::column` for a stacked row. The label column is measured: the longest label of the card and a gap |
| `inline_lines`, `inline_height` (`kit.rs:1072-1092`): wrapping labelled controls by hand | `Flex::row().wrap(true)`, `cross_extent` |
| `flow`, `grid_cols` (`kit.rs:1966-2022`): the cards' grid, three cases in a loop | `Flex` with wrapping: `Item::fixed(COL_MIN).grow(1.0)` for a column, a fixed cell for a spanning card or a mixer group |
| The card header's `tx -= ...` chain (`kit.rs:1894-1909`), the sidebar's volume row (`frame.rs:420-470`), a slider and its reading (`kit.rs:1588-1594`), the quick-pick swatches (`kit.rs:1650-1665`) | `Flex::row` each |
| Type sizes and control heights as local numbers (`kit.rs:623-643`) | `tokens::Sizes::DEFAULT`, `toggle::TOGGLE_W/H`, `segments::SEGMENT_H`, `dropdown::DROPDOWN_H`, all named in `kit/metrics.rs` |

### Window glue

| Was | Toolkit API now used |
|---|---|
| `App::clicks` (`app.rs:1277-1291`): double clicks counted against a fixed 4 px square | `clicks::ClickCounter`, `clicks::click_slop`, `platform::double_click_size` |
| `App::update_cursor` (`app.rs:1236-1260`): a match from resize edge to winit icon, set on every move | `cursor::pick`, `cursor::of_window_edge`, `cursor::CursorState` |

Already on the toolkit before this branch, checked and left: the settings file layer (`mdshared_app::settings`),
the one-instance mutex (`single_mutex`), the settings dialog (`settings::pages::Form`), the dropdown's list
(`menu::Menu`), the colour picker in a `flyout`, the tooltip's timing (`tooltip::Tooltip`), toasts
(`overlay::Bubble::toast`), the level meters (`meter`), page transitions and every animated value (`anim`), the
scrollbar (`scroll`), key names and modifiers (`keys`), window edges (`window::edge_at`), corners, frost and the
backdrop, palettes (`theme`, `tokens`).

## Structural problems, and what was done

| Problem | Done |
|---|---|
| `kit.rs` 2349 lines: regions, frame state, eight widgets, row layout, cards and the grid in one file | `kit/`: `hit`, `env`, `metrics`, `widgets`, `bipolar`, `row`, `card`. No file draws a control the toolkit has |
| `pages.rs` 1988 lines: eight pages | `pages/`: one file per page, plus `endpoint` (the gear panel Playback and Recording share) and `speakers` (the speaker test) |
| `app.rs` 3019 lines | `app/`: `mod` (state, drawing, the loop), `pointer`, `keyboard`, `device`, `settings`, `tray` |
| `desk.rs`, `intent.rs`, `worker.rs`, `frame.rs`, `chain.rs`: half of each was tests | Tests beside each file (`<name>_tests.rs`), the toolkit's own convention |
| The 220 px label column and its exceptions | Gone: a measured column per card. A label longer than a third of the row, or than 220 px (now the most the column may be, not what it always is), does not widen the column: its control follows it. The rows under a gear are a grid of their own, so opening a gear moves nothing above it |
| "May it write, and what does a click do" written out as the same `match` at eight call sites | `Env::slide_hit`, `Env::open_hit`, beside the `toggle_hit` there was |
| Hover, pressed, focused and disabled worked out differently per control | One rule each in `Env` (`over`, `is_pressed`, `focused`, `held`), turned into the widget's `Look` in `kit/widgets.rs` |
| The sidebar's volume region was the whole row, 30 px wider than the track the slider was drawn in, so the thumb sat off the pointer in a drag | The region is the track |
| Two long printed notes on Playback | Tips: Direct Mode and SPDIF-Out Direct Mode on their labels and switches, the speaker setup on its heading and rows. A line is printed there only when Windows' setup is none of the three or unknown |

Not done: `intent.rs` is still 1645 lines. It is one table (a `Setting`, its flag, its range, its text, its action)
and splitting it by page would spread the "one control, one flag" check over eight files.

## What the toolkit lacks (candidates)

Kept in g6-gui behind a module of its own, or worked round as noted.

| Needed here | Where it lives now | What the toolkit would need |
|---|---|---|
| A slider filled from its middle (balance, EQ gains, Bass and Treble) | `kit/bipolar.rs` (toolkit sizes and colours; a test checks only the fill differs) | `Slider::bipolar()` as `Knob::bipolar()` has, drawn by `slider::draw` |
| A slider or a knob with no value (a level not read yet) | `kit::bipolar::track`; `dial.rs` draws the knob's track alone | A "not known" look on `slider` and `knob` |
| A switch with no value | A dash drawn in `kit::widgets::switch` | A third, indeterminate look for `toggle` |
| A reading in the middle of a knob | `dial.rs` draws the number over `draw_knob` | `draw_knob_with(.., label)`; the pointer line then starts outside the label |
| A control that is out of use but still works (an effect that is bypassed) | `kit::widgets::dimmed`, a palette mixed towards the ground | A `Look::quiet` beside `disabled`, on every control |
| The speaker test: speakers round a listener, each a button | `pages/speakers.rs` | A surround diagram is audio-specific; at least a "buttons on an ellipse" layout |
| The signal chain: stages joined by wires, wrapping lanes, a bypass rail | `chain.rs` | A node-and-wire strip; `Flex` places boxes but draws no connectors |
| The EQ curve with handles | `pages/equalizer.rs` | A response-curve plot (the toolkit has `spectrum` and `waveform`, not this) |
| A segmented choice with equal segments (the sidebar's output switch) | Unequal now: the last segment takes the rest | `segments` option: equal widths |
| A compact segmented choice (24 px) | The ordinary 28 px one is used | A size on `segments`, as `BadgeSize` on badges |
| A disabled segmented choice | Drawn as enabled; the pointer and the tip say it is read only | `segments::Look { disabled }` |
| A warning badge | The emphasized badge with the palette's `warn` as its accent | Tones on `draw_badge` |
| A toggle button (a mixer strip's Mute) | `Kind::Primary` while muted, `Kind::Secondary` otherwise | `button::Look::checked` |
| A button with an icon and a label (the "Signal chain" back button) | An empty secondary button with the icon and text drawn over it | `button::draw_with_icon` |
| A dropdown's natural width | `kit::widgets::dropdown_w` repeats the field's 10 + 26 px | `dropdown::width(p, labels)` |
| A card whose ground its controls are drawn for | `kit::widgets::card` calls `draw_card` with `pane` set to `popup` | `draw_card` fills `pane`, while a disabled switch is washed with `popup` and a slider's thumb is filled with it |
| A labelled-row form outside a dialog | `kit/row.rs` on `Flex` | At this pin `settings::Form` draws its rows only as a dialog card over the window; a later toolkit draws a form inline (`docs/toolkit-suggestions-2026-12.md`), which would take over most of `kit/row.rs` |
| Icons: speaker, muted speaker, microphone, cog, and the pages' marks | `icons.rs` | `glyph` additions |
| A side list whose selection slides | `frame.rs` (the pixels of `pane::draw_row_fill`, animated) | `pane::draw_row_fill_animated` |
| A tray icon that can take the one-instance hand-over while the window is hidden | `g6_osaudio::desktop::Tray` (its hidden window is what `single_mutex` publishes) | `tray::Tray` exposes no window handle |

## Left for a later branch

Each of these is a reinvention too, and each needs the window on a desktop to check.

- **The window loop** (`app/mod.rs`, about 900 lines) against `mdshared_ui::host` (feature `host`): the winit
  loop, softbuffer present, damage, wake-ups, `Event::PressLost`, hide to tray, Mica and frost. The host is "one
  window", which is this app. The feature should add no crate (softbuffer is already a dependency here; not
  built to check). It is the largest remaining piece.
- **The tray icon** (`g6-osaudio/src/win_desktop.rs`, `Shell_NotifyIconW` by hand) against `mdshared_ui::tray`.
  Blocked on the hand-over gap above; with it, `g6-osaudio` loses its tray and keeps only the autostart entry,
  which the toolkit has no call for.
- **Focus** (`kit::Focus`, `Hits::focus_order`, `app/keyboard.rs`) against `mdshared_ui::focus::Focus`: Tab order
  declared each frame, rings on keyboard use only, scopes for the dialog and the menu. Not taken up with the keyboard
  access of `f/keyboard-access` (`doc/gui-plan.md`): it gives a gone widget's focus to its neighbour, which here could
  write to the G6 on the next Enter, and it has no way to give a control its focus back once it is live again.
- **The page's scrolling** (`frame.rs`, `App::scroll_by`) against `scrollarea::ScrollArea`: clip, wheel, keys and
  bringing the focused control into view in one model.
- **The window's saved place** (`prefs.rs`, `place_on`) against `window_state`. It changes two keys of the
  settings file, so it needs a migration.
- **The log file** (`log.rs`) against `mdshared_app::crash`, which also offers the report at the next start.
- **The Settings page** built the Appearance rows a second time beside the dialog's `Form` (already noted in
  `docs/toolkit-suggestions-2026-12.md`). Resolved: the page is now Profiles, and the Appearance rows are the
  dialog's alone.

## What was run

`cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`
on Windows. Every page, the gear panel and the Settings dialog were rendered offscreen (`g6-gui --shot`) in both
themes and looked at. The window was not opened: the pointer's shape, click counting, the knob's Shift-fine drag
and tips over a live pointer are covered by the toolkit's own tests and by this crate's model tests, not by a run.
Nothing was written to a G6 and no Windows audio setting was touched. Not seen by the owner.
