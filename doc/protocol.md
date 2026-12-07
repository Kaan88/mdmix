# G6 protocol notes

What mdmix sends to a Creative Sound BlasterX G6 and what it reads back. Sources: the Rust code in `rust/g6-proto`
(packet builders and parsers) and `rust/g6-device` (the HID transport), the captures and notes in `payloads/raw`
(`g6-sbc-*`, recorded with `tools/capture_g6.ps1`), the query lists `doc/queries-startup*.txt`, and the checklist in
`doc/parity.md`. The code is the record of facts: where this text and the code disagree, the code wins, and so does the
unit test with the captured bytes.

Everything marked **to confirm by capture** is in the code and works as far as is known, but no capture in this
repository shows it yet. Section "To confirm by capture" at the end lists them all. Never send bytes that Sound Blaster
Command (SBC) was not seen to send.

## Device and transports

- USB vendor ID `0x041e`, product ID `0x3256`.
- Two kinds of traffic, on different interfaces:
  - **HID** on USB interface 4: 64-byte vendor reports. Settings that live in the device (SBX, EQ, decoder, DAC
    filter, output, lighting, mic boost and effects). Interface 3 also exists, but data sent there is ignored; the
    code looks for interface 4 explicitly.
  - **USB Audio Class control requests** to the AudioControl interface (interface 0): volumes and mutes of the
    playback path, the monitoring mixer and the recording sources.
- On Linux the UAC requests need the kernel audio driver detached from the interface (`doc/linux.md`); the HID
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
  header. The fixed headers are in `g6-proto/src/status.rs` (`Q_*` for queries, `R_*` for answer prefixes).

## Control families (HID)

All values below are bytes in hex. "F32" is a little-endian float32.

### Output (speakers / headphones)

- Switch: `5a 2c05 00 <code>` with code `02` speakers, `04` headphones (`5a 2c05 00 04` / `5a 2c05 00 02` in
  `g6-sbc-session-c`), then `5a 2c01 01 00`. In `g6-sbc-session-c` SBC then re-sends the **stored** values of the
  playback parameters (the SBX levels, `17` = 80.0, the EQ preamp and bands such as the Hip Hop curve; no `06`), not
  zeros. mdmix instead sends a block of zeroed parameters; see "Open code questions". The output switch with the EQ
  on and non-flat is **to confirm by capture**.
- Read: query `5a 2c01 01`, answer `5a 2c05 01 <code>`; `02` is Speakers, `04` Headphones.

### Playback: Direct mode and friends

Three switches share the form `5a 3903 00 <flag> <on:1>` followed by the commit `5a 3901 01 00`:

| `<flag>` | Setting |
|---|---|
| `05` | Direct mode |
| `0d` | S/PDIF-out Direct mode |
| `0a` | Apply headphone virtualisation to Line Out |

Read: SBC sends the query `5a 3901 01` and gets `5a 3905 01 <A> <B> ...`, where (byte A, byte B): A bit `0x20` = Direct mode, B bit
`0x20` = S/PDIF-out Direct mode, B bit `0x04` = headphone virtualisation to Line Out, B bit `0x40` set = volume ring
light **off**. Direct mode, S/PDIF-out Direct mode and the
writes for them are **to confirm by capture** (no owner capture has them; bit B `0x20` was never seen set; the frozen `tests/vectors/status_live.json` has one answer with Direct on, `5a 39 05 01 20 40 00 04`, A = `0x20`).

DAC filter: write `5a 6c03 00 <code> 00...` then `5a 6c01 01 00`. Read: query `5a 6c01 01`, answer
`5a 6c03 01 <code>`. Codes: `01` Fast roll-off / minimum phase and `02` Slow roll-off / minimum phase were seen only in readback
(`g6-sbc-startup-a` and `g6-sbc-startup-b`), never in a write. All four writes, including the linear-phase codes `04`
and `05`, are **to confirm by capture**. Whether the answer reads `00` while Direct mode is on is unconfirmed (the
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
a mode parameter `06` (Normal, Loud, Night); mdmix sends only Loud (F32 1.0) and Night (F32 2.0) for it; Normal (0.0)
appears only in readback. The written values are **to confirm by capture**. Parameter `17` held 80.0 in every capture and is the bass crossover frequency in Hz; mdmix
never writes any other value.

SBX master switch and Scout Mode share a mode register: write `5a 2605 07 <which> 00 <on>` (`which` `01` = SBX,
`02` = Scout Mode), followed by the register read `5a 2603 08 ff ff`. The answer `5a 260b 08 ff ff <mask>` has bit
`0x01` = SBX, `0x02` = Scout Mode, `0x04` = Voice Clarity (no write of its own; it follows the recording effects).
SBX and Scout Mode exclude each other. SBC also re-sends the stored effect values right after a switch.

### Graphic equalizer

Same parameter scheme, group `01 96`: `09` enable (1.0 / 0.0), `0a` preamp, `0b`..`14` the ten bands at 31, 62, 125,
250, 500 Hz and 1, 2, 4, 8, 16 kHz. Gains are F32 in dB, limited to -12..+12. Presets are an SBC-side idea: SBC
writes the preamp and all ten bands, and the G6 stores no preset name (`g6-sbc-session-c` shows Rock and Hip Hop as
eleven writes; startup-b shows SBC re-sending the stored curve). mdmix's presets are in `g6-proto::eq_presets`.

### Decoder

Parameter `02` in group `01 97`, F32: 2.0 Normal, 3.0 Night (both seen in `g6-sbc-startup-a` and
`g6-sbc-startup-b`), and 1.0 for Full. The write form is a `12 07` data report plus a `11 03` commit with the
`01 97` group. The Full value and the write packets for the decoder are **to confirm by capture**. Read: query
`5a 11 03 01 97 02`, answer `5a 11 08 01 00 97 02 <F32>`. An older claim was that it reads 0 while Direct mode is on;
`tests/vectors/status_live.json` contradicts that, so treat it as unconfirmed.

### Recording (microphone)

Group `01 95`, F32 values with the same data / commit pair (`12 07`, `11 03`):

| Id | Meaning |
|---|---|
| `04` | Noise reduction switch (SBC calls it that; mdmix's `--recording-voice-clarity` writes this) |
| `05` | Noise reduction level, 0 / 20 / 40 / 60 / 80 / 100 % as 0.0 .. 0.5 in steps of 0.1 (`VOICE_CLARITY_LEVEL`) |
| `00` | Acoustic echo cancellation |
| `2c` | Mic smart volume |
| `13` | Mic EQ switch |
| `14`..`1b` | The eight mic EQ band gains in dB |

Mic boost is its own family: write `5a 3c04 00 00 02 <dB as a 4-byte little-endian integer>` then `5a 3c02 01 00`, with dB one of 0, 10, 20, 30;
read: query `5a 3c02 01`, answer `5a 3c04 01 00 02 <dB>`. Only the 0 dB answer (`5a 3c04 01 00 02 00`) is in the owner's startup
and session-c captures; no boost write and no non-zero readback has been captured here.

Mic EQ presets are eight F32 gains written to ids `14`..`1b`; the presets (1..10 and dm1) are in the code table
`g6-proto::tables::MIC_EQ_PRESETS`. Only PRESET_1's gains appear in the owner's captures (written and read in `g6-sbc-startup-a` and `g6-sbc-startup-b`); presets
2..10 and dm1 are **to confirm by capture**.

### Lighting

- Off: `5a 3a02 06 00`.
- Volume ring (LED indicator): `5a 3903 00 0e <flag>` where the device takes `00` for on and `01` for off, then
  `5a 3901 01 00`.
- On, with a static colour (the code's sequence; in `g6-sbc-session-c` at the Solo marker, 1795480345.238, SBC sends one coloured group ending `5a 3a 09 0a 00 03 01 01 ff 00 00 ff`, brightness `ff`, red, after about 0.35 s of zero-brightness groups): three times the sequence `5a 3a02 06 01`, `5a 3a06 04 00 03 01 00 01 00`,
  `5a 3a09 0a 00 03 01 01 <brightness> <blue> <green> <red>`. The colour report's brightness byte is `ff` at full
  brightness.
- Effects (pulsate, cycle, music reactive) are done by the host: it streams colour reports (mdmix at `FRAME_INTERVAL_S`, about 30 frames per
  second; SBC sends the three-report group about every 15.6 ms, roughly 64 per second: 642 frames in 10.1 s, of
  which the colour changes about 19 times a second while pulsating at the default speed, about 57 at the fastest and about 24 at the slower one); the G6 stores no effect.
- Read: on/off only. SBC asks `5a 3a 01 07` and gets `5a 3a02 07 <on>`; for the ring it asks `5a 3a 01 10` and gets
  `5a 3a02 10 <on>`. Whether the colour can be read is unresolved: SBC's startup sends `5a 3a 06 0b 01 00 01 01 01`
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

- Data: mute is one byte (0 or 1). Volume is a signed 16-bit little-endian value in 1/256 dB. The code has one
  table for playback and monitoring (0 % = `0xc000`, i.e. -64 dB, up to 100 % = `0x0000`, 0 dB, in steps of 10 %) and
  a second for recording (0 % = `0xd000`, 100 % = `0x0900`, +9 dB). Volumes are set per channel, left then right.
- The speaker layout (stereo, 5.1, 7.1) is sent by the code as a volume SET_CUR with data `00 f4` (0xf400, -12 dB)
  on both playback channels, identical for every layout (`playback.rs`). Whether SBC does that, and how the layout
  really changes, is **to confirm by capture**.

`g6-sbc-startup-b` and `g6-sbc-session-c` do contain UAC2 requests, but only for the sample rate (unit `0f`, 48 kHz as
`80 bb 00 00`) and the clock selector (unit `11`, value `01`). None of the owner's captures contains an audio-class volume or mute
request (each of the two has 11 SET_CUR/GET_CUR on units `0f` and `11` only), so every unit ID and curve in this section comes from the code alone and is **to confirm by capture**.

The Rust port does not send these requests itself: the HID transport and the worker refuse them
(`HidTransport::send_usb`, `worker.rs:185`). The builders only feed dry-run output and tests. On Windows the GUI reads and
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

The code carries these facts, but no capture in this repository shows them: the owner's `g6-sbc-startup-a`,
`g6-sbc-startup-b` and `g6-sbc-session-c` hold no audio-class requests and none of the writes below. A capture session
(files `payloads/raw/g6-sbc-mit-*`) is meant to settle them.

1. Mic EQ presets 2..10 and dm1 (only PRESET_1 was seen, written and read by SBC in startup-a/b).
2. Decoder writes: Normal, Full, Night.
3. DAC filter writes, all four filters.
4. Direct mode and S/PDIF-out Direct mode on and off, plus readback (bit B `0x20` was never seen set).
5. Mic boost writes at 0, 10, 20 and 30 dB, and a non-zero readback.
6. Noise reduction level, 0 to 100 in steps of 20.
7. Smart Volume mode (parameter `06`): Normal, Loud, Night.
8. The output switch with the EQ on and a non-flat curve.
9. The whole audio-class side: playback volume curve left/right and mute (unit `01`); recording curve and mute (unit
   `04`); mic monitoring level and mute (unit `0a`); monitoring and mute on units `09` and `0c`; recording and mute on
   units `03`, `05` and `06`; and whether monitoring uses the playback curve.
10. Speaker layout Stereo, 5.1 and 7.1 (what SBC sends, if anything).

## Open code questions

These are questions about the Rust code, not facts about the device:

- `rust/g6-proto/src/lighting.rs:46` says SBC sends the colour group three times; in `g6-sbc-session-c` SBC sent it once.

- mdmix sends readback queries that SBC never sends: `5a 02 0a 39 81 00` (mode flags), `5a 02 0a 3a 00 06 01 00` and
  `5a 3a 02 07 01` (RGB), `5a 02 0a 3a 00 0e 01 00` and `5a 3a 02 10 01` (ring). SBC's equivalents are `5a 39 01 01`
  (answered `5a 39 05 01 ...`), `5a 3a 01 07` (answered `5a 3a 02 07 <on>`) and `5a 3a 01 10` (answered
  `5a 3a 02 10 <on>`). The `5a 02 0a 39 81` shape is really the device's rejection reply to `5a 39 01 04/05`, and in
  `status_live.json` both `5a 02 0a` queries get no answer.
- `parse_mode_flags` (`status.rs:34`, `:148`) also accepts the prefix `5a 39 09 02`, which is SBC's answer to
  `5a 39 01 02`, a different layout; it would misread that as Direct, S/PDIF Direct and Line Out virtualisation all
  on, and the ring off.
- `rust/g6-proto/src/playback.rs` (lines 24-41): `toggle` sends zeroed parameters `0a..14` and `09` (twice), which
  likely flattens or turns off the EQ on every set or toggle of the output, whereas SBC re-sends the stored values.
- `status.rs` `percent()` may read a 100 % noise reduction level back as 50 (the table tops out at 0.5).
