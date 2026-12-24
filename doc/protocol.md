# G6 protocol notes

What mdmix sends to a Creative Sound BlasterX G6 and what it reads back. Sources: the Rust code in `rust/g6-proto`
(packet builders and parsers) and `rust/g6-device` (the HID transport), the captures and notes in `payloads/raw`
(`g6-sbc-*`, recorded with `tools/capture_g6.ps1`), the query lists `doc/queries-startup*.txt`, and the checklist in
`doc/parity.md`. The code is the record of facts: where this text and the code disagree, the code wins, and so does the
unit test with the captured bytes.

Section "To confirm by capture" at the end lists what no capture in this repository shows yet. Never send bytes that
Sound Blaster Command (SBC) was not seen to send.

## Device and transports

- USB vendor ID `0x041e`, product ID `0x3256`.
- Two kinds of traffic, on different interfaces:
  - **HID** on USB interface 4: 64-byte vendor reports. Settings that live in the device (SBX, EQ, decoder, DAC
    filter, output, lighting, mic boost and effects). Interface 3 also exists, but data sent there is ignored; the
    code looks for interface 4 explicitly.
  - **USB Audio Class control requests** to the AudioControl interface (interface 0): volumes and mutes of the
    playback path, the monitoring mixer and the recording sources.
- On Linux the kernel driver owns the UAC interface; its controls are to be read and written through ALSA, with the driver loaded (`doc/linux.md`); the HID
  traffic does not.

## HID framing

- Every report is 64 bytes, sent as a HID SET_REPORT control transfer (`wValue 0x0200`, `wLength 64`). The leading
  `0x00` (a 65-byte buffer) is only the report ID that hidapi wants; it is not on the wire. The notes and code below
  leave it out. Unused trailing bytes are zero. Transcripts store reports with trailing zeros removed.
- Every report starts with `0x5a`. The generic layout used by almost every write is

  ```
  5a  <mode:2>  <group:2>  <id:1>  <value:4>  <extra...>
  ```

  `<mode>` selects the kind of operation and the meaning of the following bytes, `<group>` and `<id>` pick the
  parameter, `<value>` is usually a little-endian float32 (or a small code) and is zero in commit reports. Some
  families (output, direct modes, DAC filter, lighting) use their own fixed shapes; they are listed below.
- Two modes carry the "parameter" family: `12 07` writes a value and `11 03` commits it (and, with no value, asks
  for it, see readback). The groups are `01 95` (recording / microphone), `01 96` (playback: SBX and graphic EQ)
  and `01 97` (decoder).
- A write is normally two reports: the data report, then a commit report with the same group and id and a zero
  value. Several families end with a read-style report instead (a `5a ..01 01 00` report); the builders in
  `g6-proto` are the authority on the exact sequence.

## Requests and responses

- **Writes** are sent and not acknowledged by the code. The device does answer some of them (a short `5a 02 0a ..`
  report); nothing relies on it.
- **Reads (queries)** are short reports, padded with zeros to 64 bytes. The host opens the HID interface, writes the
  query, waits up to 500 ms for one report and closes it. The answer echoes a command byte pair and carries a
  length / sub-code and the payload. Most parsers check a fixed prefix of the answer and return nothing if it does
  not match, so a stale answer to a different query is not misread; the output parser (`parse_output`) checks no prefix
  and just reads byte 4.
- A query is `5a <cmd> <sub> <arg...>`; the matching answer is `5a <cmd'> <len> ...` with the data after a fixed
  header. The fixed headers are in `g6-proto/src/status.rs` (`Q_*` for queries, `A_*` for answer prefixes); the
parameter reads come from the same table as the writes (`g6-proto/src/params.rs`).

## Control families (HID)

All values below are bytes in hex. "F32" is a little-endian float32.

### Output (speakers / headphones)

- Switch: `5a 2c05 00 <code>` with code `02` speakers, `04` headphones, then `5a 2c01 01`. Right after it SBC writes
  back what it keeps for the output it switched to (`g6-sbc-mit-a` "Output ... with EQ on", `g6-sbc-mit-b` block 6):
  the SBX switches in the order `00 07 18 04 02`, the SBX master (`5a 26 05 07 01 00 <on>`, then `5a 26 03 08 ff ff`),
  the preamp and bands `0a`..`14`, and the EQ switch `09` twice. Never the SBX levels, `06` or `17`. The values are
  SBC's own memory per output; they can differ from the dump the G6 pushes after the switch (`5a 11 32 ...`). SBC
  does not always send the whole SBX part (twice none, once only `00` and `07`); mdmix always sends what it kept.
  mdmix keeps the same memory (`g6-proto::memory`): it reads the G6 before switching, keeps the left output's values
  and writes back the target's in a separate batch after a fresh answer confirms the switch and a 150 ms wait.
  If the target is never confirmed, none of its saved settings go out. CLI and GUI share one file,
  `output-memory.txt` in the per-user data folder
  (`g6_device::output_memory_path`: `%LOCALAPPDATA%\g6-gui`, `~/Library/Application Support/g6-gui`,
  `$XDG_DATA_HOME/g6-gui`, or `~/.local/share/g6-gui` when `XDG_DATA_HOME` is not set). It also records the last switch target: when the G6 is found on another output, the
  entry of the output left outside mdmix is dropped as stale. A dry run reads nothing and writes nothing back.
- Read: query `5a 2c01 01`, answer `5a 2c05 01 <code>`; `02` is Speakers, `04` Headphones.
- The G6 follows its headphone jack by itself (owner's G6, firmware 2.1.250903.1324, 2026-12-20). Unplugging the
  headphones switches it to Speakers, plugging them in to Headphones, and it says so unasked: `5a 2c 05 01 <code>`,
  `5a 1a 02 02 00`, then its `5a 11 32 ...` dump of that output's values. A switch an app commands is also
  acknowledged with `5a 02 0a 2c 00 00 <code>`; a switch at the jack is not. What `5a 1a 02 02 00` means is unknown (it was
  the same for both directions), and nothing relies on it. `5a 2c 01 02` answered `5a 2c 0a 02 82 02 00 00 00 04`
  with the headphones in and out, so it is not the jack's state. No query for the jack is known.
  The window asks for the output alone about once a second (`g6-gui::watch`) and reads everything when it has
  changed. The dumps of the two outputs differ in the SBX levels as well: Surround (`96 01`) was 0.50 on Headphones and
  0.64 on Speakers, Smart Volume's level (`96 05`) 0.74 and 0.49. So the G6 keeps the levels per output, and the window
  treats them so. The Smart Volume mode (`96 06`) read 0.0 on both: whether it is per output is unknown.
  The per-output memory then treats the switch as one made outside mdmix: the left output's entry is dropped,
  and the G6's own values stand. Nothing is written to the G6.

### Playback: Direct mode and friends

Three switches share the form `5a 3903 00 <flag> <on:1>` followed by the commit `5a 3901 01 00`:

| `<flag>` | Setting |
|---|---|
| `05` | Direct mode |
| `0d` | S/PDIF-out Direct mode |
| `0a` | Apply headphone virtualisation to Line Out |

Read: SBC sends the query `5a 3901 01` and gets `5a 3905 01 <A> <B> ...`, where (byte A, byte B): A bit `0x20` = Direct mode, B bit
`0x20` = S/PDIF-out Direct mode, B bit `0x04` = headphone virtualisation to Line Out, B bit `0x40` set = volume ring
light **off**. Only this answer carries the flags: `5a 39 01 02` is answered `5a 39 09 02 ...`, another layout.
The writes are confirmed by `g6-sbc-mit-a`. The two Direct modes exclude each other: S/PDIF-out Direct on is
followed by Direct off (`5a 39 03 00 0d 01`, `5a 39 01 01`, `5a 39 03 00 05 00`, `5a 39 01 01`). mdmix sends the
Direct off only when a status read just before says Direct mode is on (a dry run does not read and does not send it).
After Direct mode goes off SBC writes again `96 09`, `95 00`, `95 04`, `95 2c`, `95 13` with the values it keeps and
`95 0a` (the Voice Morph switch, see Recording) = 0.0; mdmix does not, because the only values it could send come from a read taken while Direct mode was on
(open question below).

What Direct mode bypasses (owner, on the real G6, by ear, 2026-12): SBX, Scout Mode **and the graphic EQ**. This answers
the old question whether it bypasses more than SBX. Whether it also bypasses the decoder or the DAC filter is not
known. mdmix shows SBX, Scout Mode and the EQ as bypassed while Direct mode is on.

Direct mode also stops recording (owner's G6 on Windows, 2026-12): the External Mic and What U Hear are silent. Line In
and SPDIF In were not tried; they share the one recording stream (`PCM Capture Source` in ALSA), so mdmix puts all
recording out of use while Direct mode is on. Whether monitoring stops too is not known; it stays in use.

Toggling Direct mode, on or off, makes the G6 drop off USB and enumerate again (owner's G6, 2026-12: the kernel logs a
USB disconnect in the same second as the Direct mode write's ack, and the G6 comes back with a new device number).
Presumably its USB audio descriptors and rates change with the mode. This is the device's normal behaviour, not a
fault: audio streams and HID handles opened before the toggle are gone after it.

DAC filter: write `5a 6c03 00 <code> 00...` then `5a 6c01 01 00`. Read: query `5a 6c01 01`, answer
`5a 6c03 01 <code>`. Codes: `01` Fast roll-off / minimum phase and `02` Slow roll-off / minimum phase were seen only in readback
(`g6-sbc-startup-a` and `g6-sbc-startup-b`); all four writes, including the linear-phase codes `04` and `05`, are in
`g6-sbc-mit-a`. Whether the answer reads `00` while Direct mode is on is unconfirmed (the
frozen `tests/vectors/status_live.json` contradicts the older claim that it does).

### Playback volume, mute

These are UAC requests, not HID; see the next section.

### SBX (surround, crystalizer, bass, smart volume, dialog+)

Parameters in group `01 96`. Each effect has a switch and a level, both F32, set as data (`12 07`) then commit
(`11 03`):

| Effect | Switch id | Level id |
|---|---|---|
| Surround | `00` | `01` |
| Dialog+ | `02` | `03` |
| Smart Volume | `04` | `05` |
| Crystalizer | `07` | `08` |
| Bass | `18` | `19` |

A switch is 1.0 or 0.0. A level is the percentage divided by 100 as F32 (0..100 in steps of 1). Smart Volume also has
a mode parameter `06`: Normal 0.0, Loud 1.0, Night 2.0 (`g6-sbc-mit-b`). After Normal SBC also writes the level
`05` = 0.5; mdmix does the same. The GUI offers all three; so does the CLI's `--sbx-smart-volume-special-value`; a
profile saves Normal only when the level is known too. Parameter `17` held 80.0 in every capture and is the bass
crossover frequency in Hz; mdmix never writes any other value.

SBX master switch and Scout Mode share a mode register: write `5a 2605 07 <which> 00 <on>` (`which` `01` = SBX,
`02` = Scout Mode), followed by the register read `5a 2603 08 ff ff`. The answer `5a 260b 08 ff ff <mask>` has bit
`0x01` = SBX, `0x02` = Scout Mode, `0x04` = Voice Clarity (no write of its own; it follows the recording effects).
SBX and Scout Mode exclude each other. SBC also re-sends the stored effect values right after a switch.

#### SBX and the EQ

The SBX switch is in effect the sound processor's master switch, and the G6 runs the graphic EQ on it. Both of these
were seen on the owner's G6 with a HID capture of mdmix (2026-12); mdmix sent only the one write each time:

1. **EQ on turns SBX on.** After mdmix's EQ write (`96 09` = 1.0, the data report `5a 12 07 01 96 09 0000803f`),
   the G6 pushes the mode register unasked, `5a 26 0b 08 ff ff 01` (SBX bit on), and only then
   acks the `0x12` write and dumps its settings.
2. **SBX off turns the EQ off.** After the SBX-off write (`5a 26 05 07 01 00 00`, then the register read
   `5a 26 03 08 ff ff`, as `commands::mode_switch` sends it), the register reads `00`, and the G6 announces
   `5a 02 0a 12` and `5a 11 0e 02 00 96 09 00 00 00 00 ...`: the EQ switch `96 09` = 0.0.

Whether SBX on turns the EQ back on is **not** confirmed. mdmix writes neither side effect itself: the read-back
after a write is a whole status read (`96 09` and the mode register both), so the window shows the other switch's new
state with the write's own read-back. The SBX and Equalizer cards and `--sbx` / `--eq` say how the two are tied.

### Graphic equalizer

Same parameter scheme, group `01 96` (the EQ runs on the SBX processor: see "SBX and the EQ" above): `09` enable (1.0 / 0.0), `0a` preamp, `0b`..`14` the ten bands at 31, 62, 125,
250, 500 Hz and 1, 2, 4, 8, 16 kHz. Gains are F32 in dB, limited to -12..+12. Presets are an SBC-side idea: SBC
writes the preamp and all ten bands, and the G6 stores no preset name (`g6-sbc-session-c` shows Rock and Hip Hop as
eleven writes; startup-b shows SBC re-sending the stored curve). mdmix's presets are in `g6-proto::eq_presets`.

SBC's Bass and Treble sliders are views of two bands, nothing of their own (`g6-sbc-mit-d`): Bass writes only band
`0c` (62 Hz) and Treble only `13` (8 kHz), -12..+12 dB in 1 dB steps, as the same data / commit pair as a band
(`5a 12 07 01 96 <band> <f32 LE>`, then `5a 11 03 01 96 <band>`). mdmix's Bass and Treble sliders write those bands.

### Decoder

Parameter `02` in group `01 97`, F32: 2.0 Normal, 3.0 Night (both seen in `g6-sbc-startup-a` and
`g6-sbc-startup-b`), and 1.0 for Full. The write form is a `12 07` data report plus a `11 03` commit with the
`01 97` group; all three writes are in `g6-sbc-mit-a`. Read: query
`5a 11 03 01 97 02`, answer `5a 11 08 01 00 97 02 <F32>`. An older claim was that it reads 0 while Direct mode is on;
`tests/vectors/status_live.json` contradicts that, so treat it as unconfirmed.

### Recording (microphone)

Group `01 95`, F32 values with the same data / commit pair (`12 07`, `11 03`):

| Id | Meaning |
|---|---|
| `04` | Noise reduction switch (SBC calls it that; mdmix's `--recording-voice-clarity` writes this) |
| `05` | Noise reduction level, 0 / 20 / 40 / 60 / 80 / 100 % as 0.0 .. 0.5 in steps of 0.1; read back as percent × 200 |
| `00` | Acoustic echo cancellation |
| `2c` | Mic smart volume |
| `13` | Mic EQ switch |
| `14`..`1b` | The eight mic EQ band gains in dB |
| `0a` | Voice Morph switch (1.0 on, 0.0 off; `g6-sbc-mit-d`, `g6-sbc-mit-e`) |
| `0b`..`12` | The eight values of a Voice Morph voice, always written as one block in this order |

Mic boost is its own family: write `5a 3c04 00 00 02 <dB as a 4-byte little-endian integer>` then `5a 3c02 01 00`, with dB one of 0, 10, 20, 30;
read: query `5a 3c02 01`, answer `5a 3c04 01 00 02 <dB>`. All four writes are in `g6-sbc-mit-a` (SBC sends each
write twice, with four reads after each; mdmix sends it once).

Mic EQ presets are F32 gains in dB written to ids `14`..`1b`; the presets (1..10 and DM-1) are in
`g6-proto::model::MicEqPreset`, all confirmed by `g6-sbc-mit-a`. Preset 4 writes seven bands: SBC leaves `18` as it
was, and the status match ignores that band for preset 4.

SBC's names for the presets (from the owner's SBC screenshots; the GUI shows them as "Preset N - <name>", the CLI
values stay `PRESET_1`..`PRESET_10`, `PRESET_DM_1`):

| Preset | SBC shows |
| --- | --- |
| 1 | Reduce Bass, harshness, improve clarity |
| 2 | Reduce Bass, improve vocal and clarity |
| 3 | Reduce harshness, improve vocal |
| 4 | Reduce Bass, improve vocal |
| 5 | Improve vocal, reduce harshness |
| 6 | Reduce Bass, improve clarity |
| 7 | Reduce vocal, improve bass/clarity |
| 8 | Reduce harshness, improve vocal/clarity |
| 9 | Reduce harshness, improve clarity |
| 10 | Improve clarity |
| DM-1 | Improve vocal and clarity |

Voice Morph (`g6-sbc-mit-e`; `-d` has the switch and two voices): picking a voice writes `95 0b`, `0c`, .. `12` in that
order, each a data report and its commit; the switch is `95 0a`. The G6 answers each commit with
`5a 11 08 01 00 95 <id> <F32>`, and the commit is the same report as the parameter query, so status reads the switch
and the eight values back with the existing query and matches them to a voice (`CUSTOM` when they are none). A standalone status read of `95 0a`..`12`
(nothing written before it) was confirmed against SBC on the real G6 on 2026-12-07: it answered `95 0a` =
`00 00 80 3f` (on) and the Neutral values while SBC showed Voice Morph on with Neutral. SBC can turn Voice Morph
back on by itself after it was turned off. The exact F32 bytes of every voice are in
`g6-proto::model::VoiceMorphVoice` and its test. SBC sends no name: the names below were inferred by order and **confirmed** on 2026-12-07 (Robot picked in SBC, `g6 --status` read `ROBOT`). In
`mit-e` the owner picked the voices top to bottom from Male, then Neutral, then turned Voice Morph off, so blocks
1..17 are Male..Robot and block 18 is Neutral (17 blocks for the 17 names after Neutral). CLI values are the names in
upper case with `_` (`DEEP_VOICE`, `FROM_UP_NORTH`).

| Voice (SBC's order) | `0b` | `0c` | `0d` | `0e` | `0f` | `10` | `11` | `12` |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Neutral | 400 | 1400 | 2000 | 1 | 1 | 1 | 0 | 0 |
| Male | 400 | 1400 | 2000 | 0.6 | 1.05 | 1 | 0 | 0 |
| Female | 400 | 1400 | 2220 | 2.37 | 0.92 | 1 | 0 | 0 |
| Kid | 400 | 1400 | 2000 | 3 | 0.66 | 1 | 0 | 0 |
| Elderly | 713 | 1500 | 1800 | 1.4 | 1.45 | 1 | 0.1818 | 0 |
| Deep Voice | 339.544 | 1362.5 | 2046 | 0.429119 | 1.20132 | 1 | 0 | 0 |
| From Up North | 400 | 1400 | 2000 | 1 | 1 | -0.2066 | 0 | 0.264461 |
| Unstable | 400 | 1400 | 2000 | 2.37 | 0.92 | 2.5 | 0 | 0 |
| Emo | 400 | 1400 | 2000 | 1 | 1 | 0.2 | 0 | 0 |
| Elf | 398 | 1395 | 2451 | 1.11 | 0.96 | 1 | 0 | 0 |
| Dwarf | 294 | 1527 | 2055 | 0.77 | 0.97 | 1 | 0 | 0 |
| Demon | 453 | 1544 | 2600 | 0.69 | 2 | 1 | 0 | 0 |
| Infiltrator | 200 | 1370 | 2000 | 1.24 | 1.06 | 1 | 0.13 | 0 |
| Brute | 383 | 1428 | 2550 | 0.65 | 1.31138 | 1 | 0.03 | 0 |
| Orc | 468 | 1321 | 2200 | 0.66 | 1.5 | 1 | 0 | 0 |
| Marine | 388 | 1155 | 1848 | 0.8 | 1.08 | 0.54 | 0 | 0 |
| Chipmunk | 400 | 1400 | 2000 | 1 | 0.601627 | 1 | 0 | 0 |
| Robot | 400 | 1400 | 2000 | 1.394 | 1 | -0.00824 | 0 | 0 |

(Rounded here; the code holds the captured bytes.) The meaning of each of the eight values is not known.

### Lighting

- Off: `5a 3a02 06 00`.
- Volume ring (LED indicator): `5a 3903 00 0e <flag>` where the device takes `00` for on and `01` for off, then
  `5a 3901 01 00`. Off also stops the Scout Mode button's light from flashing, which the G6 does while
  Direct mode is on, with mdmix or with Sound Blaster Command (owner's G6, 2026-12). No command for only one of the
  two is known. Not tried: the button's steady light while Scout Mode is on.
- On, with a static colour: three times the group `5a 3a02 06 01`, `5a 3a06 04 00 03 01 00 01`,
  `5a 3a09 0a 00 03 01 01 <brightness> <blue> <green> <red>`, brightness `ff` (`g6-sbc-mit-b` block 7: every colour
  change is three groups about 15 ms apart; red is `ff 00 00 ff`). When the light is switched on SBC first streams
  about two seconds of black groups; mdmix does not.
- Effects (pulsate, cycle, music reactive) are done by the host: it streams colour reports (mdmix at `FRAME_INTERVAL_S`, about 30 frames per
  second; SBC sends the three-report group about every 15.6 ms, roughly 64 per second: 642 frames in 10.1 s, of
  which the colour changes about 19 times a second while pulsating at the default speed, about 57 at the fastest and about 24 at the slower one); the G6 stores no effect.
- Read: on/off only. SBC asks `5a 3a 01 07` and gets `5a 3a02 07 <on>`; for the ring it asks `5a 3a 01 10` and gets
  `5a 3a02 10 <on>`. mdmix asks the same. Whether the colour can be read is unresolved: SBC's startup sends `5a 3a 06 0b 01 00 01 01 01`
  (listed in `doc/queries-startup.txt`), but the answer has not been decoded as a colour.

## USB Audio Class control requests

All use a SET_CUR (`bRequest 0x01`) with `bmRequestType 0x21` (host to device, class, interface). The fields are:

- `wValue` = (control selector << 8) | channel: `0x0100` is Mute (master channel); Volume is `0x0201` for the left
  and `0x0202` for the right channel.
- `wIndex` = (unit ID << 8) | interface number, and the interface is always 0 (AudioControl). The unit IDs the code
  uses:

  | Unit | Meaning |
  |---|---|
  | `01` | Playback (output) |
  | `03` | Recording: Line In |
  | `04` | Recording: External Mic |
  | `05` | Recording: S/PDIF In |
  | `06` | Recording: What U Hear |
  | `09` | Monitoring: Line In |
  | `0a` | Monitoring: External Mic |
  | `0c` | Monitoring: S/PDIF In |

- Data: mute is one byte (0 or 1). Volume is a signed 16-bit little-endian value in 1/256 dB, set per channel, left
  then right (moving one channel in SBC's balance sends only that one). The curves are tables in
  `g6-proto/src/curves.rs`:
  - playback (unit `01`): all 101 steps from `g6-sbc-mit-b` (0 % = `0xc000`, -64 dB; 100 % = `0x0000`);
  - recording (units `03`..`06`): 0 % = `0xd000` (-48 dB) .. 100 % = `0x0900` (+9 dB) in steps of 10; 68..100 % per
    percent and the +9 dB top are in `g6-sbc-mit-c` (units `04`, `06`); units `03` and `05` matched `04` at every
    point `g6-sbc-mit-a` has; below 68 % no capture;
  - monitoring (units `09`, `0a`, `0c`): the top differs per unit: `0x0900` (+9 dB) for the mic `0a`, `0x0020`
    (+0.125 dB) for line in `09` (`g6-sbc-mit-a`); S/PDIF in `0c` was not seen at the top and keeps `0x0000`. The
    points below the top still follow the playback taper, which no capture confirms.
- Speaker layout (stereo, 5.1, 7.1): SBC sends the G6 nothing but the current playback volume again on unit `01`
  (`g6-sbc-mit-a`, "Speaker config"); the layout is set on the computer's side. mdmix's layout options send nothing.
  Speaker type (Desktop, Bookshelf, ...) sends nothing either.

`g6-sbc-startup-b` and `g6-sbc-session-c` do contain UAC2 requests, but only for the sample rate (unit `0f`, 48 kHz as
`80 bb 00 00`) and the clock selector (unit `11`, value `01`). The audio-class volume and mute requests above are in `g6-sbc-mit-a`, `-b` and `-c`.

SBC's "Audio Quality" (Playback, and Recording > Microphone) sends the G6 nothing but a `5a 3c 02 01` query
(`g6-sbc-mit-d`): it is the Windows endpoint's default (shared mode) format. mdmix sets it through Windows
(`g6-osaudio::set_device_format`, `IPolicyConfig::SetDeviceFormat`), not the G6.

The Rust port does not send these requests itself: the HID transport and the worker refuse them
(`HidTransport::send_usb` in `g6-cli`, `reports_with` in `g6-gui/src/worker.rs`). The builders only feed dry-run output and tests. On Windows the GUI reads and
sets volumes through Core Audio (`g6-osaudio`).

## Readback

- The HID side is described above: `g6-proto::status` holds the queries and parsers and
  `g6-proto::status::collect_status` asks for everything in a fixed order: firmware, output, mode flags,
  decoder, DAC filter, RGB, ring (only if the flags gave none), then SBX, Smart Volume mode, EQ, mic boost, processing
  mode, and last the recording parameters and mic EQ gains.
- The device also sends reports nobody asked for (seen as `5a 11 32 08...`, `5a 11 0e`/`14`/`1a...`, `5a 26 0b...` and
  `5a 6e 02 01`). A read that takes the first report that arrives (single-report reads, and `parse_output`, which
  checks no prefix) can pick one of these up instead of its answer.
- SBC's `5a 6c 01 02` is answered `5a 6c 0e 02 05 85 00 01 00 02 00 03 00 04 00 05`, which looks like a list of
  filter ids and includes `03`; the meaning is unconfirmed.
- A parameter is read with `5a 11 03 01 <group> <id>`, answered by `5a 11 08 01 00 <group> <id> <F32>`; the value is
  rounded to four decimals, and NaN means unknown.
- Firmware: query `5a 07 01 02`, answer `5a 07 <length> <ASCII version>`, e.g. `2.1.250903.1324` in the captures.
- Not readable from the device: lighting colour and effect, speaker layout, and the UAC volumes and mutes (those are
  read through the operating system's audio stack: Core Audio on Windows, a Linux reader is not built yet, see `doc/parity.md`).
- A readback the captures show but the code does not use (for example the startup burst's many parameter reads)
  is listed in `doc/queries-startup.txt` and `doc/queries-startup-b.txt`.

## To confirm by capture

The `g6-sbc-mit-a`, `-b` and `-c` captures settled the earlier list (mic EQ presets, decoder and DAC filter writes,
Direct modes, mic boost, noise reduction levels, Smart Volume modes, the output switch with EQ and SBX on, the
audio-class units and the speaker layout). Still open:

1. Monitoring curves below the top (units `09`, `0a`, `0c`), and the top of S/PDIF-in monitoring (`0c`).
2. The recording curve below 68 %, and the top of units `03` and `05`.
3. When SBC sends the SBX part of its output-switch re-send, and when only part of it.
4. The re-send after Direct mode goes off (`96 09`, `95 00`, `95 04`, `95 2c`, `95 13`, then `95 0a` = 0.0, which
   turns Voice Morph off): where SBC's values come from and whether a readback taken while Direct mode is on is
   meaningful. mdmix sends none of it until this is known.
5. Whether switching "Apply headphone virtualisation to Line Out" (`5a 39 03 00 0a <on>`) makes SBC re-send the
   SBX switches and the EQ, as the output switch does. mdmix sends the switch alone.

## Open code questions

- `--toggle-output` in the CLI toggles from the output the G6 reports (one `5a 2c 01 01` query); its state file is only a fallback when the G6 can't be read, and is written only after a real switch was sent.
- Settled: the GUI's "Voice Clarity" switch showed mode bit `0x04` but wrote the noise reduction switch `95 04`.
  The GUI now has a "Noise reduction" switch (SBC: Noise Reduction) beside the level slider that reads and writes `95 04` (still
  `--recording-voice-clarity`); Voice Clarity has no switch and is shown as a status line, since the G6 sets the bit
  itself while any mic effect is on.
