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

- Every report is 64 bytes. On the wire the host puts a report ID `0x00` in front (65 bytes written); the notes and
  code below leave the ID out. Unused trailing bytes are zero. Transcripts store reports with trailing zeros removed.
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
  length / sub-code and the payload. The parsers check a fixed prefix of the answer and return nothing if it does
  not match, so a stale answer to a different query is not misread.
- A query is `5a <cmd> <sub> <arg...>`; the matching answer is `5a <cmd'> <len> ...` with the data after a fixed
  header. The fixed headers are in `g6-proto/src/status.rs` (`Q_*` for queries, `R_*` for answer prefixes).

## Control families (HID)

All values below are bytes in hex. "F32" is a little-endian float32.

### Output (speakers / headphones)

- Switch: `5a 2c05 00 <code>` with code `02` speakers, `04` headphones, then `5a 2c01 01 00`, then a block that
  zeroes the playback parameters `0x0a..0x14`, `0x09` (and `0x06` for headphones), each as a data and a commit report
  in group `01 96`. SBC sends this whole block; mdmix repeats it.
- Read: query `5a 2c01 01`, answer `5a 2c05 01 <code>`; `02` is Speakers, `04` Headphones.

### Playback: Direct mode and friends

Three switches share the form `5a 3903 00 <flag> <on:1>` followed by the commit `5a 3901 01 00`:

| `<flag>` | Setting |
|---|---|
| `05` | Direct mode |
| `0d` | S/PDIF-out Direct mode |
| `0a` | Apply headphone virtualisation to Line Out |

Read: query `5a 3901 01`, answer `5a 3905 01 <A> <B> ...` where (byte A, byte B): A bit `0x20` = Direct mode, B bit
`0x20` = S/PDIF-out Direct mode, B bit `0x04` = headphone virtualisation to Line Out, B bit `0x40` set = volume ring
light **off**. A second form of the query, `5a 02 0a 39 81 00`, is tried when the first gets no usable answer; its
answer starts `5a 3909 02`.

DAC filter: write `5a 6c03 00 <code> 00...` then `5a 6c01 01 00`. Read: query `5a 6c01 01`, answer
`5a 6c03 01 <code>`. Codes: `01` Fast roll-off / minimum phase and `02` Slow roll-off / minimum phase are seen in
`g6-sbc-startup-a` and `g6-sbc-startup-b`. The two linear-phase codes `04` and `05` are in the code but not yet
confirmed (**to confirm by capture**). The answer reads `00` while Direct mode is on.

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
a mode parameter `06` (Normal, Loud, Night); the values mdmix sends for Loud (F32 1.0) and Night (F32 2.0) are
**to confirm by capture**. Parameter `17` held 80.0 in every capture and is the bass crossover frequency in Hz; mdmix
never writes any other value.

SBX master switch and Scout Mode share a mode register: write `5a 2605 07 <which> 00 <on>` (`which` `01` = SBX,
`02` = Scout Mode), followed by the register read `5a 2603 08 ff ff`. The answer `5a 260b 08 ff ff <mask>` has bit
`0x01` = SBX, `0x02` = Scout Mode, `0x04` = Voice Clarity (no write of its own; it follows the recording effects).
SBX and Scout Mode exclude each other. SBC also re-sends the stored effect values right after a switch.

### Graphic equalizer

Same parameter scheme, group `01 96`: `09` enable (1.0 / 0.0), `0a` preamp, `0b`..`14` the ten bands at 31, 62, 125,
250, 500 Hz and 1, 2, 4, 8, 16 kHz. Gains are F32 in dB, limited to -12..+12. Presets are an SBC-side idea: SBC
writes the preamp and all ten bands, and the G6 stores no preset name (`g6-sbc-session-c` shows Rock and Hip Hop as
eleven writes). mdmix's presets are in `g6-proto::eq_presets`.

### Decoder

Parameter `02` in group `01 97`, F32: 2.0 Normal, 3.0 Night (both seen in `g6-sbc-startup-a` and
`g6-sbc-startup-b`), and 1.0 for Full. The write form is a `12 07` data report plus a `11 03` commit with the
`01 97` group. The Full value and the write packets for the decoder are **to confirm by capture**. Read: query
`5a 11 03 01 97 02`, answer `5a 11 08 01 00 97 02 <F32>`. It reads 0 while Direct mode is on, which is unexplained.

### Recording (microphone)

Group `01 95`, F32 values with the same data / commit pair (`12 07`, `11 03`):

| Id | Meaning |
|---|---|
| `04` | Noise reduction switch (SBC calls it that; mdmix's `--recording-voice-clarity` writes this) |
| `05` | Noise reduction level, 0 / 20 / 40 / 60 / 80 / 100 % as 0.0 .. 1.0 |
| `00` | Acoustic echo cancellation |
| `2c` | Mic smart volume |
| `13` | Mic EQ switch |
| `14`..`1b` | The eight mic EQ band gains in dB |

Mic boost is its own family: write `5a 3c04 00 00 02 <dB as a 4-byte little-endian integer>` then `5a 3c02 01 00`, with dB one of 0, 10, 20, 30;
read: query `5a 3c02 01`, answer `5a 3c04 01 00 02 <dB>`. The boost values come from the `g6-sbc-startup-*` queries
and the code.

Mic EQ presets are eight F32 gains written to ids `14`..`1b`; the presets (1..10 and dm1) are in the code table
`g6-proto::tables::MIC_EQ_PRESETS`. The byte values of those presets, including dm1, are **to confirm by capture**,
apart from the gains SBC wrote in `g6-sbc-session-c` and read in the startup captures.

### Lighting

- Off: `5a 3a02 06 00`.
- Volume ring (LED indicator): `5a 3903 00 0e <flag>` where the device takes `00` for on and `01` for off, then
  `5a 3901 01 00`.
- On, with a static colour: three times the sequence `5a 3a02 06 01`, `5a 3a06 04 00 03 01 00 01 00`,
  `5a 3a09 0a 00 03 01 01 <brightness> <blue> <green> <red>`. The colour report's brightness byte is `ff` at full
  brightness.
- Effects (pulsate, cycle, music reactive) are done by the host: it streams colour reports at about 30 frames per
  second; the G6 stores no effect.
- Read: only on/off. Query `5a 3a 02 07 01` (alternate: `5a 02 0a 3a 00 06 01 00`) answers `5a 3a02 07 <on>`. The
  colour is not readable; neither does SBC read it.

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
- The speaker layout (stereo, 5.1, 7.1) is sent as the same request to every layout; the layout itself is a driver
  setting.

The unit IDs for the Line-In and S/PDIF monitoring paths (`09`, `0c`) and the recording paths (`03`, `05`, `06`) are
**to confirm by capture**; the External Mic (`0a`, `04`) and playback (`01`) ones are the best known.

## Readback

- The HID side is described above: `g6-proto::status` holds the queries and parsers and
  `g6-proto::status::collect_status` asks for everything in a fixed order (firmware, output, mode flags, decoder,
  DAC filter, RGB, ring, the SBX / EQ / recording parameters, mic boost, processing mode).
- A parameter is read with `5a 11 03 01 <group> <id>`, answered by `5a 11 08 01 00 <group> <id> <F32>`; the value is
  rounded to four decimals, and NaN means unknown.
- Firmware: query `5a 07 01 02`, answer `5a 07 <length> <ASCII version>`, e.g. `2.1.250903.1324` in the captures.
- Not readable from the device: lighting colour and effect, speaker layout, and the UAC volumes and mutes (those are
  read through the operating system's audio stack: Core Audio on Windows, ALSA on Linux, see `doc/parity.md`).
- A readback the captures show but the code does not use (for example the startup burst's many parameter reads)
  is listed in `doc/queries-startup.txt` and `doc/queries-startup-b.txt`.

## To confirm by capture

These facts are in the code but the only known source for them is another project's work, and no capture in this
repository shows them. A capture session (files `payloads/raw/g6-sbc-mit-*`) is meant to settle them.

1. Mic EQ preset bytes: the eight gains of every preset 1..10 and dm1, as written when SBC selects each preset.
2. Decoder mode packets: the write for Normal, Full and Night (the Full value 1.0 in particular).
3. Monitoring wIndex values for S/PDIF In and Line In (and by the same capture the recording ones for S/PDIF In, Line
   In and What U Hear).
4. DAC filter IDs for the linear-phase filters (`04`, `05`); `01` and `02` are already seen.
5. SBX smart volume special values: Loud and Night written to parameter `06`.
