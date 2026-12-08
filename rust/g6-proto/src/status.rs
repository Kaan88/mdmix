//! Reading the G6 back: the queries, their answers, and [`collect_status`], which asks them all through a function
//! the caller supplies (a device, a transcript or a test).

use crate::commands::{MIC_BOOSTS, MODE_REGISTER_QUERY};
use crate::model::{
    DacFilter, DecoderMode, MicEqPreset, ModeSwitch, Output, SbxControl, SmartVolumeMode,
    VoiceMorphVoice,
};
use crate::numtext::{float_text, round_decimals, round_even, short_g};
use crate::params::{self, Param};
use crate::wire::{HidReport, LEAD};

pub const Q_FIRMWARE: &[u8] = &[LEAD, 0x07, 0x01, 0x02];
pub const Q_OUTPUT: &[u8] = &[LEAD, 0x2c, 0x01, 0x01];
/// The switch flags, answered `5a 39 05 01 <A> <B> ..`.
pub const Q_FLAGS: &[u8] = &[LEAD, 0x39, 0x01, 0x01];
pub const Q_DAC_FILTER: &[u8] = &[LEAD, 0x6c, 0x01, 0x01];
/// The RGB light, answered `5a 3a 02 07 <on>`.
pub const Q_LIGHT: &[u8] = &[LEAD, 0x3a, 0x01, 0x07];
/// The volume ring, answered `5a 3a 02 10 <on>`.
pub const Q_RING: &[u8] = &[LEAD, 0x3a, 0x01, 0x10];
pub const Q_MIC_BOOST: &[u8] = &[LEAD, 0x3c, 0x02, 0x01];

/// The answer that carries the two flag bytes. `5a 39 09 02 ..` (the answer to `5a 39 01 02`) has another layout
/// and is not one.
const A_FLAGS: [u8; 4] = [LEAD, 0x39, 0x05, 0x01];
/// `5a 07 <length> <ASCII>` (doc/protocol.md, tests/vectors/status_live.json).
const A_FIRMWARE: [u8; 2] = [LEAD, 0x07];
/// `5a 2c 05 01 <code>` (doc/protocol.md); `5a 2c 05 00 ..` is the switch itself.
const A_OUTPUT: [u8; 4] = [LEAD, 0x2c, 0x05, 0x01];
const A_DAC_FILTER: [u8; 4] = [LEAD, 0x6c, 0x03, 0x01];
const A_LIGHT: [u8; 4] = [LEAD, 0x3a, 0x02, 0x07];
const A_RING: [u8; 4] = [LEAD, 0x3a, 0x02, 0x10];
const A_MIC_BOOST: [u8; 4] = [LEAD, 0x3c, 0x04, 0x01];
const A_MODE_REGISTER: [u8; 6] = [LEAD, 0x26, 0x0b, 0x08, 0xff, 0xff];

/// One SBX feature's switch and level (percent).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct SbxState {
    pub enabled: Option<bool>,
    pub level: Option<i64>,
}

/// The microphone processing switches and the noise reduction level (percent).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct RecordingStatus {
    pub noise_reduction: Option<bool>,
    pub noise_reduction_level: Option<i64>,
    pub acoustic_echo_cancellation: Option<bool>,
    pub smart_volume: Option<bool>,
    pub mic_eq: Option<bool>,
    pub voice_morph: Option<bool>,
}

/// What the G6 says about itself. `None` is unknown: no answer, or one that doesn't parse. The field order is the
/// order of the status JSON.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct DeviceStatus {
    pub firmware: Option<String>,
    /// "Speakers", "Headphones" or an unknown code as "0x..".
    pub output: Option<String>,
    pub decoder_mode: Option<String>,
    /// A [`DacFilter`] name, or an unknown code as "0x..".
    pub dac_filter: Option<String>,
    pub direct_mode: Option<bool>,
    pub spdif_direct: Option<bool>,
    pub line_out_headphone_virtualization: Option<bool>,
    pub rgb_enabled: Option<bool>,
    pub ring_enabled: Option<bool>,
    pub mode_flags: Option<(u8, u8)>,
    /// One entry per feature, in [`SbxControl::ALL`] order.
    pub sbx: Option<[SbxState; 5]>,
    pub smart_volume_mode: Option<String>,
    pub eq_enabled: Option<bool>,
    pub eq_preamp_db: Option<f64>,
    /// In [`params::EQ_BAND_LABELS`] order.
    pub eq_bands_db: Option<[Option<f64>; 10]>,
    pub mic_boost_db: Option<u8>,
    pub sbx_enabled: Option<bool>,
    pub scout_mode: Option<bool>,
    pub voice_clarity: Option<bool>,
    pub recording: Option<RecordingStatus>,
    /// A preset name, or the eight gains in dB when they match no preset.
    pub mic_eq_preset: Option<String>,
    /// A [`VoiceMorphVoice`] name, or [`VOICE_MORPH_CUSTOM`] when the eight values match no voice.
    pub voice_morph_voice: Option<String>,
}

impl DeviceStatus {
    /// Whether the G6 answered none of the status queries: everything is unknown.
    pub fn is_unanswered(&self) -> bool {
        *self == collect_status(|_| None)
    }

    pub fn sbx_control(&self, f: SbxControl) -> Option<SbxState> {
        self.sbx.map(|s| s[f.index()])
    }
}

/// The firmware answer: `5a 07`, a length at byte 2, then that many ASCII characters.
pub fn parse_firmware(r: &HidReport) -> Option<String> {
    if r[..2] != A_FIRMWARE {
        return None;
    }
    let n = usize::from(r[2]);
    let text = r.get(3..3 + n).unwrap_or(&r[3..]);
    if n == 0 || !text.is_ascii() {
        return None;
    }
    let s = std::str::from_utf8(text).ok()?.trim_end_matches('\0');
    (!s.is_empty()).then(|| s.to_string())
}

/// The output code is byte 4 of the answer `5a 2c 05 01 <code>`; any other report is no output answer.
pub fn parse_output(r: &HidReport) -> Option<String> {
    (r[..4] == A_OUTPUT).then(|| {
        Output::from_code(r[4]).map_or_else(|| format!("0x{:02x}", r[4]), |o| o.name().to_string())
    })
}

/// Whether `r` can be the answer to the query `q` (the bytes sent, without padding): the same lead and command
/// byte, and where the G6 answers several things under one command, the same subject. A report that arrives
/// unasked (the G6 tells about knob turns and earlier writes on its own) or answers another query is not one.
pub fn answers(q: &[u8], r: &HidReport) -> bool {
    if q.len() < 2 || r[..2] != q[..2] {
        return false;
    }
    match q[1] {
        // a parameter: 5a 11 03 01 <bank> <id> -> 5a 11 08 01 00 <bank> <id> ..
        0x11 => q.len() >= 6 && r[2..5] == [0x08, 0x01, 0x00] && r[5..7] == q[4..6],
        0x07 => true,
        0x2c => r[..4] == A_OUTPUT,
        // the rest answer with their own length at byte 2 and the query's subject at byte 3
        _ => q.len() < 4 || r[3] == q[3],
    }
}

/// The two flag bytes and the switches known in them. Bit 0x40 of the second byte is set while the ring is dark.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ModeFlags {
    pub flags: (u8, u8),
    pub direct_mode: bool,
    pub spdif_direct: bool,
    pub ring_enabled: bool,
    pub line_out_headphone_virtualization: bool,
}

pub fn parse_mode_flags(r: &HidReport) -> Option<ModeFlags> {
    if r[..4] != A_FLAGS {
        return None;
    }
    let (a, b) = (r[4], r[5]);
    Some(ModeFlags {
        flags: (a, b),
        direct_mode: a & 0x20 != 0,
        spdif_direct: b & 0x20 != 0,
        ring_enabled: b & 0x40 == 0,
        line_out_headphone_virtualization: b & 0x04 != 0,
    })
}

pub fn parse_decoder(r: &HidReport) -> Option<String> {
    let v = params::answer(params::DECODER_MODE, r)?;
    Some(DecoderMode::from_value(v).map_or_else(
        || format!("0x{:08x}", v.to_bits()),
        |m| m.name().to_string(),
    ))
}

pub fn parse_dac_filter(r: &HidReport) -> Option<String> {
    (r[..4] == A_DAC_FILTER).then(|| {
        DacFilter::from_code(r[4])
            .map_or_else(|| format!("0x{:02x}", r[4]), |f| f.name().to_string())
    })
}

fn on_off(r: &HidReport, prefix: &[u8; 4]) -> Option<bool> {
    (r[..4] == prefix[..]).then_some(r[4] == 1)
}

pub fn parse_rgb(r: &HidReport) -> Option<bool> {
    on_off(r, &A_LIGHT)
}

pub fn parse_ring(r: &HidReport) -> Option<bool> {
    on_off(r, &A_RING)
}

/// A parameter's value from its answer, rounded to four decimals; NaN counts as unknown.
pub fn parse_param(r: &HidReport, p: Param) -> Option<f64> {
    let v = f64::from(params::answer(p, r)?);
    (!v.is_nan()).then(|| round_decimals(v, 4))
}

pub fn parse_mic_boost(r: &HidReport) -> Option<u8> {
    (r[..4] == A_MIC_BOOST && MIC_BOOSTS.contains(&r[6])).then_some(r[6])
}

/// The mode register: SBX, Scout Mode, and Voice Clarity, which the G6 sets itself while any mic processing is on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ProcessingModes {
    pub sbx_enabled: bool,
    pub scout_mode: bool,
    pub voice_clarity: bool,
}

/// Mode register bit the G6 sets while a mic effect is on.
pub const VOICE_CLARITY_BIT: u8 = 0x04;

pub fn parse_processing_mode(r: &HidReport) -> Option<ProcessingModes> {
    (r[..6] == A_MODE_REGISTER).then(|| ProcessingModes {
        sbx_enabled: r[6] & ModeSwitch::Sbx.bit() != 0,
        scout_mode: r[6] & ModeSwitch::ScoutMode.bit() != 0,
        voice_clarity: r[6] & VOICE_CLARITY_BIT != 0,
    })
}

/// Whether the eight gains (dB, two decimals) are what `p` leaves; a band the preset doesn't write matches anything.
fn is_preset(p: MicEqPreset, gains: &[f64; 8]) -> bool {
    p.gains()
        .iter()
        .zip(gains)
        .all(|(want, have)| want.is_none_or(|w| round_decimals(w, 2) == *have))
}

/// The preset the eight gains belong to, or the gains themselves ("1.5 -2.25 0 ..."); `None` if one is unknown.
pub fn match_mic_eq_preset(gains: &[Option<f64>; 8]) -> Option<String> {
    let mut g = [0.0; 8];
    for (out, v) in g.iter_mut().zip(gains) {
        *out = round_decimals((*v)?, 2);
    }
    Some(match MicEqPreset::all().find(|p| is_preset(*p, &g)) {
        Some(p) => p.name().to_string(),
        None => g.iter().map(|x| short_g(*x)).collect::<Vec<_>>().join(" "),
    })
}

/// What `voice_morph_voice` says when the eight values are not one of SBC's voices.
pub const VOICE_MORPH_CUSTOM: &str = "CUSTOM";

/// The voice the eight `95 0b`..`95 12` values belong to (compared at the four decimals [`parse_param`] keeps),
/// [`VOICE_MORPH_CUSTOM`] when none; `None` if one is unknown.
pub fn match_voice_morph_voice(values: &[Option<f64>; 8]) -> Option<String> {
    let mut v = [0.0; 8];
    for (out, x) in v.iter_mut().zip(values) {
        *out = round_decimals((*x)?, 4);
    }
    let is = |voice: &VoiceMorphVoice| {
        voice
            .values()
            .iter()
            .zip(&v)
            .all(|(want, have)| round_decimals(f64::from(*want), 4) == *have)
    };
    Some(
        VoiceMorphVoice::all()
            .find(is)
            .map_or(VOICE_MORPH_CUSTOM, VoiceMorphVoice::name)
            .to_string(),
    )
}

fn switch(v: Option<f64>) -> Option<bool> {
    v.map(|v| v != 0.0)
}

/// A 0..1 level as a percentage.
fn percent(v: Option<f64>) -> Option<i64> {
    v.and_then(|v| round_even(v * 100.0))
}

/// The noise reduction level as a percentage: the G6 keeps 0..100 % as 0.0..0.5 (see
/// [`crate::commands::noise_reduction_level`]).
fn nr_percent(v: Option<f64>) -> Option<i64> {
    v.and_then(|v| round_even(v * 200.0))
}

fn smart_volume_mode_text(v: f64) -> String {
    SmartVolumeMode::from_value(v).map_or_else(|| float_text(v), |m| m.name().to_string())
}

/// Asks the G6 for everything in [`DeviceStatus`]. `query` gets the bytes to send (no report id, no padding) and
/// returns the answer, or `None` when there is none. The queries go out in a fixed order, which the transcript in
/// `tests/vectors/status_live.json` holds.
///
/// When neither of the first two queries (firmware, output) gets any answer, the G6 is taken to be silent and the
/// empty status is returned at once, rather than waiting out every remaining query.
pub fn collect_status(mut query: impl FnMut(&[u8]) -> Option<HidReport>) -> DeviceStatus {
    let firmware = query(Q_FIRMWARE);
    let output = query(Q_OUTPUT);
    if firmware.is_none() && output.is_none() {
        return DeviceStatus::default();
    }
    let mut s = DeviceStatus {
        firmware: firmware.as_ref().and_then(parse_firmware),
        output: output.as_ref().and_then(parse_output),
        ..DeviceStatus::default()
    };
    if let Some(f) = query(Q_FLAGS).as_ref().and_then(parse_mode_flags) {
        s.mode_flags = Some(f.flags);
        s.direct_mode = Some(f.direct_mode);
        s.spdif_direct = Some(f.spdif_direct);
        s.ring_enabled = Some(f.ring_enabled);
        s.line_out_headphone_virtualization = Some(f.line_out_headphone_virtualization);
    }
    s.decoder_mode = query(&params::query(params::DECODER_MODE))
        .as_ref()
        .and_then(parse_decoder);
    s.dac_filter = query(Q_DAC_FILTER).as_ref().and_then(parse_dac_filter);
    s.rgb_enabled = query(Q_LIGHT).as_ref().and_then(parse_rgb);
    // the flags carry the ring too; it is asked for only when they didn't come
    if s.ring_enabled.is_none() {
        s.ring_enabled = query(Q_RING).as_ref().and_then(parse_ring);
    }

    let mut read = |p: Param| -> Option<f64> {
        query(&params::query(p))
            .as_ref()
            .and_then(|r| parse_param(r, p))
    };
    let sbx = SbxControl::ALL.map(|f| {
        let enabled = switch(read(f.switch()));
        SbxState {
            enabled,
            level: percent(read(f.level())),
        }
    });
    if sbx.iter().any(|e| *e != SbxState::default()) {
        s.sbx = Some(sbx);
    }
    s.smart_volume_mode = read(params::SMART_VOLUME_MODE).map(smart_volume_mode_text);
    s.eq_enabled = switch(read(params::EQ));
    s.eq_preamp_db = read(params::EQ_PREAMP);
    let bands = params::EQ_BANDS.map(&mut read);
    if bands.iter().any(Option::is_some) {
        s.eq_bands_db = Some(bands);
    }

    s.mic_boost_db = query(Q_MIC_BOOST).as_ref().and_then(parse_mic_boost);
    if let Some(m) = query(&MODE_REGISTER_QUERY)
        .as_ref()
        .and_then(parse_processing_mode)
    {
        s.sbx_enabled = Some(m.sbx_enabled);
        s.scout_mode = Some(m.scout_mode);
        s.voice_clarity = Some(m.voice_clarity);
    }

    let mut read = |p: Param| -> Option<f64> {
        query(&params::query(p))
            .as_ref()
            .and_then(|r| parse_param(r, p))
    };
    // one statement per field: the queries go out in this order
    let noise_reduction = switch(read(params::NOISE_REDUCTION));
    let noise_reduction_level = nr_percent(read(params::NOISE_REDUCTION_LEVEL));
    let acoustic_echo_cancellation = switch(read(params::ECHO_CANCELLATION));
    let smart_volume = switch(read(params::MIC_SMART_VOLUME));
    let mic_eq = switch(read(params::MIC_EQ));
    let mic_eq_bands = params::MIC_EQ_BANDS.map(&mut read);
    let voice_morph = switch(read(params::VOICE_MORPH));
    let rec = RecordingStatus {
        noise_reduction,
        noise_reduction_level,
        acoustic_echo_cancellation,
        smart_volume,
        mic_eq,
        voice_morph,
    };
    if rec != RecordingStatus::default() {
        s.recording = Some(rec);
    }
    s.mic_eq_preset = match_mic_eq_preset(&mic_eq_bands);
    s.voice_morph_voice = match_voice_morph_voice(&params::VOICE_MORPH_VALUES.map(read));
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::hid;

    #[test]
    fn flags_come_only_from_their_own_answer() {
        // g6-sbc-mit-a, launch: 5a 39 01 01 -> 5a 39 05 01 20 40 00 04 (Direct on, ring dark)
        let f = parse_mode_flags(&hid(&[0x5a, 0x39, 0x05, 0x01, 0x20, 0x40, 0x00, 0x04])).unwrap();
        assert!(f.direct_mode && !f.spdif_direct && !f.ring_enabled);
        assert!(!f.line_out_headphone_virtualization);
        // 5a 39 01 02 -> 5a 39 09 02 20 64 02 04 is a different layout; read as flags it would claim S/PDIF Direct
        // and Line Out virtualisation
        assert_eq!(
            parse_mode_flags(&hid(&[0x5a, 0x39, 0x09, 0x02, 0x20, 0x64, 0x02, 0x04])),
            None
        );
    }

    #[test]
    fn noise_reduction_level_reads_back_in_percent() {
        // g6-sbc-mit-a: 100 % is written and read back as 0.5, 20 % as 0.1
        for (raw, pct) in [(0.5f32, 100), (0.1, 20), (0.4, 80), (0.0, 0)] {
            let v = f32::to_le_bytes(raw);
            let r = hid(&[
                0x5a, 0x11, 0x08, 0x01, 0x00, 0x95, 0x05, v[0], v[1], v[2], v[3],
            ]);
            let read = parse_param(&r, params::NOISE_REDUCTION_LEVEL);
            assert_eq!(nr_percent(read), Some(pct));
        }
    }

    #[test]
    fn preset_4_matches_whatever_band_18_holds() {
        // g6-sbc-mit-a: preset 3 left 95 18 at 4.0 and preset 4 did not write it
        let g = [-3.0, -5.0, 0.0, 4.0, 4.0, -3.0, 0.0, 0.0].map(Some);
        assert_eq!(match_mic_eq_preset(&g).as_deref(), Some("PRESET_4"));
        let g = [-3.0, -4.0, 0.0, 2.0, 3.0, -3.0, 4.0, 5.0].map(Some);
        assert_eq!(match_mic_eq_preset(&g).as_deref(), Some("PRESET_1"));
    }

    #[test]
    fn voice_morph_reads_back_from_the_commit_answers() {
        // g6-sbc-mit-e: the G6 answers each 95 0b..12 commit (the same bytes as the query) with
        // 5a 11 08 01 00 95 <id> <f32>; the Deep Voice block
        let wire = [
            "acc5a943", "df4faa44", "00c0ff44", "6fb5db3e", "cac4993f", "0000803f", "00000000",
            "00000000",
        ];
        let values = std::array::from_fn(|i| {
            let p = params::VOICE_MORPH_VALUES[i];
            let mut r = vec![0x5a, 0x11, 0x08, 0x01, 0x00, 0x95, p.id];
            r.extend(crate::wire::unhex(wire[i]).unwrap());
            parse_param(&hid(&r), p)
        });
        assert_eq!(
            match_voice_morph_voice(&values).as_deref(),
            Some("DEEP_VOICE")
        );
        let mut odd = values;
        odd[3] = Some(0.5);
        assert_eq!(
            match_voice_morph_voice(&odd).as_deref(),
            Some(VOICE_MORPH_CUSTOM)
        );
        odd[3] = None;
        assert_eq!(match_voice_morph_voice(&odd), None);
        // the switch: 5a 11 08 01 00 95 0a 00 00 80 3f after it went on
        let on = hid(&[
            0x5a, 0x11, 0x08, 0x01, 0x00, 0x95, 0x0a, 0x00, 0x00, 0x80, 0x3f,
        ]);
        assert_eq!(switch(parse_param(&on, params::VOICE_MORPH)), Some(true));
    }

    #[test]
    fn voices_are_told_apart() {
        for a in VoiceMorphVoice::all() {
            let values = a.values().map(|v| Some(f64::from(v)));
            assert_eq!(match_voice_morph_voice(&values).as_deref(), Some(a.name()));
        }
    }

    #[test]
    fn light_and_ring_answers() {
        // g6-sbc-mit-a: 5a 3a 01 07 -> 5a 3a 02 07, 5a 3a 01 10 -> 5a 3a 02 10 (both off)
        assert_eq!(parse_rgb(&hid(&[0x5a, 0x3a, 0x02, 0x07])), Some(false));
        assert_eq!(parse_rgb(&hid(&[0x5a, 0x3a, 0x02, 0x07, 0x01])), Some(true));
        assert_eq!(parse_ring(&hid(&[0x5a, 0x3a, 0x02, 0x10])), Some(false));
        assert_eq!(parse_rgb(&hid(&[0x5a, 0x3a, 0x02, 0x10, 0x01])), None);
    }

    #[test]
    fn firmware_and_output_need_their_own_prefix() {
        // tests/vectors/status_live.json: 5a 07 10 "2.1.250903.1324", 5a 2c 05 01 02
        let fw = crate::wire::unhex("5a0710322e312e3235303930332e31333234").unwrap();
        assert_eq!(
            parse_firmware(&hid(&fw)).as_deref(),
            Some("2.1.250903.1324")
        );
        assert_eq!(
            parse_output(&hid(&[0x5a, 0x2c, 0x05, 0x01, 0x02])).as_deref(),
            Some("Speakers")
        );
        // foreign and unsolicited reports: a DAC filter answer, a knob report, a parameter answer
        for foreign in [
            &[0x5a, 0x6c, 0x03, 0x01, 0x02][..],
            &[0x5a, 0x6e, 0x02, 0x01],
            &[0x5a, 0x11, 0x32, 0x01, 0x00, 0x96, 0x01],
            &[0x5a, 0x2c, 0x05, 0x00, 0x04],
        ] {
            assert_eq!(parse_output(&hid(foreign)), None, "{foreign:x?}");
            assert_eq!(parse_firmware(&hid(foreign)), None, "{foreign:x?}");
        }
    }

    #[test]
    fn an_answer_must_match_its_query() {
        let r = |b: &[u8]| hid(b);
        assert!(answers(
            Q_FIRMWARE,
            &r(&[0x5a, 0x07, 0x03, b'1', b'.', b'0'])
        ));
        assert!(answers(Q_OUTPUT, &r(&[0x5a, 0x2c, 0x05, 0x01, 0x04])));
        assert!(!answers(Q_OUTPUT, &r(&[0x5a, 0x2c, 0x05, 0x00, 0x04])));
        assert!(answers(Q_FLAGS, &r(&[0x5a, 0x39, 0x05, 0x01, 0x20])));
        assert!(answers(Q_LIGHT, &r(&[0x5a, 0x3a, 0x02, 0x07])));
        assert!(!answers(Q_LIGHT, &r(&[0x5a, 0x3a, 0x02, 0x10])));
        let eq = params::query(params::EQ);
        let mut a = vec![0x5a, 0x11, 0x08, 0x01, 0x00, eq[4], eq[5]];
        assert!(answers(&eq, &r(&a)));
        a[6] ^= 1;
        assert!(!answers(&eq, &r(&a)));
        for unsolicited in [
            &[0x5a, 0x6c, 0x03, 0x01, 0x02][..],
            &[0x5a, 0x6e, 0x02, 0x01],
            &[0x5a, 0x11, 0x32, 0x01, 0x00, 0x96, 0x01],
        ] {
            for q in [Q_FIRMWARE, Q_OUTPUT, Q_FLAGS, &eq[..]] {
                assert!(!answers(q, &r(unsolicited)), "{q:x?} {unsolicited:x?}");
            }
        }
    }

    #[test]
    fn a_silent_g6_is_given_up_on_after_two_queries() {
        let mut asked = 0;
        let s = collect_status(|_| {
            asked += 1;
            None
        });
        assert_eq!(asked, 2);
        assert_eq!(s, DeviceStatus::default());
        // one answer is enough to keep asking
        let mut asked = 0;
        collect_status(|q| {
            asked += 1;
            (q == Q_OUTPUT).then(|| hid(&[0x5a, 0x2c, 0x05, 0x01, 0x02]))
        });
        assert!(asked > 2);
    }

    #[test]
    fn only_queries_sbc_sends() {
        let mut asked = Vec::new();
        collect_status(|q| {
            asked.push(q.to_vec());
            (q == Q_FIRMWARE).then(|| hid(&[0x5a, 0x07, 0x01, b'1']))
        });
        // the old mode-flag and light queries were never answered and cost 500 ms each
        assert!(asked.iter().all(|q| q[1] != 0x02), "{asked:x?}");
        assert!(asked.contains(&Q_FLAGS.to_vec()));
        assert!(asked.contains(&Q_LIGHT.to_vec()));
        assert!(asked.contains(&Q_RING.to_vec()));
    }
}
