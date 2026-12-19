# Parity with SoundBlaster Command

Goal: everything SoundBlaster Command (SBC) can set or show on the G6, this project can too.

Key: ✅ done · 🟡 partly / evidence exists · ❌ missing · ❓ check whether SBC has it

Transport: **HID** = 64-byte reports on interface 4. **UAC** = standard USB Audio Class requests to the
AudioControl interface (Windows and macOS through Core Audio; Linux through the ALSA mixer the kernel driver provides, with `amixer`, see
`doc/linux.md`). **Windows** = a setting of the computer, not the G6, built for Windows first; which systems have it is in the
README's "What each system gets" table.

## Checklist

| Feature | Set | Read back | Transport | Notes / next step |
|---|---|---|---|---|
| Output speakers / headphones | ✅ | ✅ | HID | the G6 also switches by itself at its headphone jack (owner's G6, 2026-12-20); the window asks for the output about every second and shows it. The window mutes playback (the computer's mute) while it switches; `g6` doesn't |
| Direct mode | ✅ | ✅ | HID | flags byte A bit 0x20. Bypasses SBX, Scout Mode and the EQ (owner, by ear); toggling it makes the G6 re-enumerate on USB (see `doc/protocol.md`). Linux: the ALSA control 'Speaker Clock Source' follows it (Stereo Direct / DSP Clock), so 352.8 and 384 kHz play; changed only after Direct mode reads back and with exactly one G6, repaired when a read finds it apart (owner's G6) |
| SPDIF-out direct mode | ✅ | ✅ | HID | flags byte B bit 0x20 |
| DAC filter | ✅ | ✅ | HID | confirmed Fast→Slow min. phase in g6-sbc-startup-a/b (a note that it reads `0x00` while Direct mode is on is unconfirmed: `status_live.json` contradicts it) |
| Decoder mode (Normal/Full/Night) | ✅ | ✅ | HID | confirmed Normal→Night in g6-sbc-startup-a/b |
| SBX Surround on/off + level | ✅ | ✅ | HID | `5a110301 96<id>` float32, ids = `AudioFeature` |
| SBX Crystalizer on/off + level | ✅ | ✅ | HID | as above |
| SBX Bass on/off + level | ✅ | ✅ | HID | as above. `9617` = 80.0 is the bass crossover in Hz (confirmed): SBC's profiles store `"Bass": {…, "XOver": 80, "SubWooferGain": false}` (all 64 at 80), the G6 DLL has `XBassCrossOverFrequencyEffectParameterId` and custom min/max, and in g6-sbc-session-c SBC writes `5a1207 0196 17 0000a042` (80.0) when it reloads the headphone settings on an output switch. The crossover control only appears for speaker setups with a subwoofer, which the G6 doesn't have, so SBC never sends anything but 80; no setter (any other value would be a guess) |
| SBX Smart Volume on/off + level + Night/Loud | ✅ | ✅ | HID | mode = `9606` (0 Normal, 1 Loud, 2 Night). A profile saves Normal only with its level, since Normal writes a level of 50 % that the saved level then puts right |
| SBX Dialog+ on/off + level | ✅ | ✅ | HID | as above |
| SBX master switch | ✅ | ✅ | HID | write `5a2605 07 01 00 <on>`; mode register `5a260308ffff` → bit 0x01 (g6-sbc-session-c). Excludes Scout Mode. SBX off makes the G6 turn the EQ off itself, EQ on turns SBX on (owner's capture, `doc/protocol.md` "SBX and the EQ") |
| SBX profiles (Gaming, Music, Movie, ...) | ✅ | via the settings | HID | app-side: `--sbx-profile NAME` (`--sbx-profile-output`) writes the five effects' switches and levels, the Smart Volume mode, Scout Mode and the SBX switch from a built-in copy (`tools/gen_sbc_tables.py`) of SBC's profile files (`%ProgramData%/Creative/SBCommand/Product/G6/Profiles`, 31 profiles without `BaseProfile`, settings type 0 = speakers / 1 = headphones, assumed from the EQ presets' order). Not written: Bass `XOver` (always 80) and `SubWooferGain` (always false). The files hold no EQ; whether SBC also loads the same-named EQ preset is unconfirmed (capture to check) |
| Mic boost 0/10/20/30 dB | ✅ | ✅ | HID | `5a3c0201` → `5a3c0401 00 02 <dB>` |
| Voice clarity on/off, noise reduction, AEC, smart volume | ✅ | ✅ | HID | `95 04` NR (what `--recording-voice-clarity` writes), `95 05` NR level, `95 00` AEC, `95 2c` smart volume; Voice Clarity = mode bit 0x04, no own write (SBC turns it off with the last effect) |
| Mic EQ on/off + presets | ✅ | ✅ | HID | `95 13` switch, `95 14–1b` gains matched to `MicrophoneEqualizerPreset` (PRESET_1/2 band `17` fixed: 2 dB, was ~0) |
| RGB light on/off | ✅ | ✅ | HID | |
| RGB static colour | ✅ | – | HID | SBC never reads the colour back either: its startup queries (`5a3a01…`, `5a3a02…`, `5a3a03…`) don't contain it, SBC keeps it host-side |
| RGB effects pulsate, cycle | ✅ | – | HID | **host-side**, like SBC: `--lighting-effect {pulsate,cycle}` streams frames `5a3a020601`, `5a3a06040003010001`, `5a3a090a00030101 <brightness> <b> <g> <r>` (the byte `lighting_enable_set_rgb` fixed to `ff` is the brightness). Pulsate ramps brightness, cycle crossfades red→blue→green. Runs in the foreground at 30 frames/s (the HID handle stays open for the run: `HidInterface.held_open`). GUI: Lighting tab → Lighting Effects, kept running by the window |
| RGB effect music reactive | ✅ | – | HID | host-side, own design (SBC streams zero-brightness frames at about 64 per second when nothing is playing: 2079 groups in 32.6 s before the Solo marker in g6-sbc-session-c): `--lighting-effect music`, peak level of the G6 playback endpoint (Core Audio `IAudioMeterInformation`, Windows only) on a −45…0 dB scale → brightness, instant attack, 0.25 s decay; the `--lighting-rgb` colour or a 12 s colour cycle. Linux: ❌ (no meter yet) |
| RGB effect solo | ✅ | – | HID | = static colour (`--lighting-rgb`) |
| Lighting profiles and colour swatches | ✅ | – | app-side | ours, like SBC's (which keeps them on the computer): `g6_device::lighting_store` keeps swatches and named profiles (RGB on/off + colour, effect, period, volume ring) in `lighting.txt` in the per-user data folder. CLI: `--lighting-profile NAME`, `--lighting-profile-save NAME` (saves the lighting options of the same command), `--lighting-profile-delete NAME`, `--lighting-profile-list`; the command line's own `--lighting-disable` turns off the profile's colour and effect, and its `--lighting-rgb` replaces the profile's colour and on/off; swatches are library only (GUI). SBC's own `Profiles/Lighting/*.json` are only its four effect templates (Solo `#FFFF0000`, Pulsate `#FF0000FF` speed 30, Cycle speed 30, MusicReactive `#FFFF0000`; colour likely `#AARRGGBB`, speed unit unknown), so nothing is read from them |
| Volume ring light (SBC: LED indicator) | ✅ | ✅ | HID | write `5a3903 00 0e <00 on / 01 off>` |
| Playback volume L/R | ✅ | 🟡 | UAC | Windows: read through Core Audio (`g6_os_audio`), since libusb can't GET_CUR an interface the audio driver owns. macOS: Core Audio, every channel read back. Linux: the G6's ALSA mixer controls through `amixer`, every write read back (control names from a fixture recorded on a real G6, `doc/linux.md`) |
| Playback mute | ✅ | 🟡 | UAC | as above |
| Mic recording volume / mute | ✅ | 🟡 | UAC | as above (recording endpoints) |
| Mic monitoring volume / mute | ✅ | 🟡 | UAC | as above (playback-path topology parts: Microphone = External Mic) |
| Mixer monitoring / recording sources | ✅ | 🟡 | UAC | as above; Auxiliary = Line In; SPDIF In's level part is named "External Input Recording Mute" by the driver (unconfirmed) |
| Speaker layout (stereo / 5.1 / 7.1) | ✅ | ✅ | Windows | nothing goes to the G6 (SBC sends nothing either). Windows: the speaker layout options set the G6 playback endpoint's speaker setup as the Configure speakers dialog does, through `IPolicyConfig`: `SetDeviceFormat` with the device and mix formats changed to 2 / 6 / 8 channels and the mask, then (only once that is taken) `SetPropertyValue(PKEY_AudioEndpoint_PhysicalSpeakers, 0x3 / 0x60F / 0x63F)`; a non-extensible format is refused before anything is written. Every step is judged by reading the endpoint back, not by the return code: on the owner's G6 `SetDeviceFormat` returned 0x80070490 (Element not found) yet stored the 6-channel format, so a format that reads back with the new mask counts as taken whatever the call said. A refused mask write is fine when the key already holds the mask or the endpoint has no such key; otherwise the old format is put back, and the message says which setup Windows has afterwards. One setup per endpoint, so the speaker and headphone options set the same one. Read back as the mixer's speaker layout: the channel mask of the device format (`PKEY_AudioEngine_DeviceFormat`, what the Configure speakers dialog shows), else `PhysicalSpeakers`. Read-back fix untested on a real G6. Linux: ❌ |
| Set as default device / default communication device | ✅ | ✅ | Windows | not a G6 setting: `--set-default-endpoint ENDPOINT` (`--set-default-endpoint-role Device/Communication/Both`) calls the undocumented `IPolicyConfig::SetDefaultEndpoint` (roles `eConsole`+`eMultimedia` / `eCommunications`), as the Sound control panel does; `--status` reads `GetDefaultAudioEndpoint` for both roles (`windows.defaults` in the JSON). Untested on a real G6. Linux: ❌ |
| Mixer balance (left/right) | ✅ | ✅ | Windows | Windows' own channel volumes, not a G6 setting: `--playback-balance` and `--mixer-recording-{line-in,external-mic,spdif-in,what-u-hear}-balance` (-100..100) set channels 0 and 1 with `IAudioEndpointVolume::SetChannelVolumeLevelScalar` (the louder side keeps the louder current level; other channels untouched); `--status` reads `GetChannelVolumeLevelScalar` (`windows.balance`). Untested on a real G6. Linux: ❌ |
| Speaker test | ✅ | – | Windows | host-side, nothing to the G6: `--playback-speaker-test {all,FL,FR,C,LFE,BL,BR,SL,SR}` plays 1 s of low-passed noise (+0.3 s gap) per channel of the G6 playback endpoint's shared-mode format (`IAudioClient` shared mode, polling `IAudioRenderClient`, the mix format's channel mask = current speaker setup), about -10 dBFS before the Windows volume. Untested on a real G6. Linux: ❌ |
| Voice Morph Test | ✅ | – | Windows | host-side like SBC's Test button (mit-d ~71.5 s: capture and render streams at 48 kHz, no G6 write): `--recording-voice-morph-test` records 3 s from External Mic (WASAPI shared mode, `IAudioCaptureClient`), mixes to mono, resamples to the render rate if needed and plays it on front L/R of the G6 playback endpoint. Untested on a real G6. Linux: ❌ |
| Speaker type (desktop / bookshelf) | – | – | – | app-side only: no write at all between the Bookshelf and Desktop clicks in g6-sbc-session-c (the next write is the Line Out checkbox), and SBC stores it in none of its files. It's a label in SBC's speaker dialog, nothing reaches the G6 |
| Headphone virtualization to Line Out | ✅ | ✅ | HID | `5a3903 00 0a <01/00>` (Direct-mode family); readback = flags byte B bit 0x04 (snapshot diff: `5a39050120400004` off, `…20440004` on) |
| Graphic equalizer on/off, preamp, 10 bands | ✅ | ✅ | HID | `5a1207 0196 <09 / 0a / 0b–14> <float32>` + commit, confirmed in g6-sbc-session-c. EQ on makes the G6 turn SBX on, SBX off turns the EQ off (owner's capture); the window shows the other switch from the write's own read-back. Bypassed in Direct mode |
| EQ presets | ✅ | via the bands | HID | app-side: `--eq-preset NAME` writes preamp + 10 bands from a built-in copy of SBC's own preset files (`%ProgramData%/Creative/SBCommand/Product/G6/Presets/EQ`, regenerated with `tools/gen_sbc_tables.py`; nothing is read at run time, so it works without SBC installed; 43 presets, separate speaker/headphone curves; Rock and Hip Hop match g6-sbc-session-c). The G6 stores no preset name |
| Scout Mode | ✅ | ✅ | HID | write `5a2605 07 02 00 <on>`; mode register bit 0x02 |
| Headphone gain / impedance | – | – | – | hardware switch only; SBC's headphone dialog has no gain setting |
| Profiles (save / load) | ✅ | – | HID | ours, not SBC's file format: `--profile-save FILE` stores the HID settings above as CLI flags in JSON, `--profile-load FILE` applies them (only known setting flags accepted). Every value is checked before the first write. A save replaces the file whole or leaves it as it was. Not included: output, RGB colour (no readback), volumes, speaker layout. GUI: the Profiles page and the settings dialog's Profiles page, Save… and Load… (the CLI's own code, `g6_cli::profile`; the file in the system's file chooser, by default in the data folder's `profiles`); a load goes through the window's write path (pending, read back), skips values the G6 already reports and leaves no Undo step |
| Firmware version | – | ✅ | HID | |
| Firmware update | ✗ | – | – | **out of scope**: this is the one place you can brick the card |

## Tools and procedures

The Python `g6-probe` (pcap reader, read-only query snapshot and diff), `g6_status.py` and `g6_spec/` were removed from
the tree on 2026-12-07; they are in the git history, with the step-by-step procedures this section used to hold. A Rust
replacement for reading captures is not written (open it as a task when the next readback or command is needed).

The method, briefly: capture Sound Blaster Command with USBPcap (`tools/capture_g6.ps1`, markers with
`tools/mark.ps1`), change **one** control at a time, and find the bytes that change (little-endian float32 0..1 or small
codes). For readback the query and parser go in `g6-proto::status` with the captured response bytes as a test; for a
command, a builder in `g6-proto`, a flag in `g6-cli`, a control in `g6-gui` and a case in `tests/vectors/writes.json`.
Only send payloads Sound Blaster Command itself sent; never guessed bytes.

## When to disassemble instead

Only when captures stall: an encoding that doesn't make sense after a few captures, or behaviour SBC only shows in
rare situations. Captures cover everything else.
