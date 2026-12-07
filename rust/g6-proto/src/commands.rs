//! Every write the G6 takes, as bytes. Pure: values in, reports or requests out.
//!
//! The parameter writes go through [`crate::params`]; the rest have shapes of their own, each one as SBC was seen
//! to send it (`payloads/raw/g6-sbc-*.txt`).

use crate::curves;
use crate::model::{
    AudioUnit, Channels, DacFilter, DecoderMode, MicEqPreset, ModeSwitch, Output, SbxControl,
    SmartVolumeMode, VoiceMorphVoice,
};
use crate::params::{self, Param};
use crate::wire::{HidReport, LEAD, ProtoError, UsbRequest, hid, refuse};

fn pair(reports: [HidReport; 2]) -> Vec<HidReport> {
    reports.to_vec()
}

// ---- output -------------------------------------------------------------------------------------------------

/// The output switch and the output read SBC sends right after it.
pub fn select_output(o: Output) -> Vec<HidReport> {
    vec![
        hid(&[LEAD, 0x2c, 0x05, 0x00, o.code()]),
        hid(&[LEAD, 0x2c, 0x01, 0x01]),
    ]
}

// ---- the 39 switch family --------------------------------------------------------------------------------------

/// Switches written as `5a 39 03 00 <flag> <value>` and confirmed with the flag read `5a 39 01 01`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Flag {
    Direct = 0x05,
    LineOutVirtualization = 0x0a,
    SpdifDirect = 0x0d,
    /// The volume ring light; the device takes `00` for lit.
    RingOff = 0x0e,
}

pub fn flag(f: Flag, value: bool) -> Vec<HidReport> {
    vec![
        hid(&[LEAD, 0x39, 0x03, 0x00, f as u8, u8::from(value)]),
        hid(&[LEAD, 0x39, 0x01, 0x01]),
    ]
}

pub fn direct_mode(on: bool) -> Vec<HidReport> {
    flag(Flag::Direct, on)
}

pub fn spdif_direct(on: bool) -> Vec<HidReport> {
    flag(Flag::SpdifDirect, on)
}

pub fn line_out_virtualization(on: bool) -> Vec<HidReport> {
    flag(Flag::LineOutVirtualization, on)
}

pub fn volume_ring(lit: bool) -> Vec<HidReport> {
    flag(Flag::RingOff, !lit)
}

// ---- DAC filter, decoder, mic boost, mode register -------------------------------------------------------------

pub fn dac_filter(f: DacFilter) -> Vec<HidReport> {
    vec![
        hid(&[LEAD, 0x6c, 0x03, 0x00, f.code()]),
        hid(&[LEAD, 0x6c, 0x01, 0x01]),
    ]
}

pub fn decoder(m: DecoderMode) -> Vec<HidReport> {
    pair(params::write(params::DECODER_MODE, m.value()))
}

/// The boosts the G6 offers, in dB.
pub const MIC_BOOSTS: [u8; 4] = [0, 10, 20, 30];

pub fn mic_boost(db: i64) -> Result<Vec<HidReport>, ProtoError> {
    let Some(db) = u8::try_from(db).ok().filter(|d| MIC_BOOSTS.contains(d)) else {
        return refuse(format!("mic boost is 0, 10, 20 or 30 dB, not {db}"));
    };
    Ok(vec![
        hid(&[LEAD, 0x3c, 0x04, 0x00, 0x00, 0x02, db]),
        hid(&[LEAD, 0x3c, 0x02, 0x01]),
    ])
}

/// The register read that follows a mode write; also the status query for it.
pub const MODE_REGISTER_QUERY: [u8; 6] = [LEAD, 0x26, 0x03, 0x08, 0xff, 0xff];

/// SBX or Scout Mode on or off, then the register read.
pub fn mode_switch(which: ModeSwitch, on: bool) -> Vec<HidReport> {
    vec![
        hid(&[LEAD, 0x26, 0x05, 0x07, which.bit(), 0x00, u8::from(on)]),
        hid(&MODE_REGISTER_QUERY),
    ]
}

// ---- parameters ------------------------------------------------------------------------------------------------

fn percent_of(p: Param, percent: i64, what: &str) -> Result<Vec<HidReport>, ProtoError> {
    if !(0..=100).contains(&percent) {
        return refuse(format!("{what} goes from 0 to 100, not {percent}"));
    }
    Ok(pair(params::write(p, (percent as f64 / 100.0) as f32)))
}

pub fn sbx_switch(f: SbxControl, on: bool) -> Vec<HidReport> {
    pair(params::write_switch(f.switch(), on))
}

pub fn sbx_level(f: SbxControl, percent: i64) -> Result<Vec<HidReport>, ProtoError> {
    percent_of(f.level(), percent, "an SBX level")
}

/// The mode; after Normal, SBC also sets the Smart Volume level to 50 % (`g6-sbc-mit-b`, block 1).
pub fn smart_volume_mode(m: SmartVolumeMode) -> Vec<HidReport> {
    let mut r = pair(params::write(params::SMART_VOLUME_MODE, m.value()));
    if m == SmartVolumeMode::Normal {
        r.extend(params::write(params::SMART_VOLUME_LEVEL, 0.5));
    }
    r
}

fn eq_gain(db: f64) -> Result<f32, ProtoError> {
    if !(params::EQ_GAIN_MIN_DB..=params::EQ_GAIN_MAX_DB).contains(&db) {
        return refuse(format!(
            "an EQ gain goes from {} to {} dB, not {}",
            params::EQ_GAIN_MIN_DB,
            params::EQ_GAIN_MAX_DB,
            crate::numtext::short_g(db)
        ));
    }
    Ok(db as f32)
}

pub fn eq_switch(on: bool) -> Vec<HidReport> {
    pair(params::write_switch(params::EQ, on))
}

pub fn eq_preamp(db: f64) -> Result<Vec<HidReport>, ProtoError> {
    Ok(pair(params::write(params::EQ_PREAMP, eq_gain(db)?)))
}

/// The band named by its label ("31" .. "16k").
pub fn eq_band_param(label: &str) -> Option<Param> {
    params::EQ_BAND_LABELS
        .iter()
        .position(|l| *l == label)
        .map(|i| params::EQ_BANDS[i])
}

pub fn eq_band(label: &str, db: f64) -> Result<Vec<HidReport>, ProtoError> {
    let Some(p) = eq_band_param(label) else {
        return refuse(format!(
            "no EQ band {}; the bands are {}",
            crate::numtext::quoted(label),
            params::EQ_BAND_LABELS.join(", ")
        ));
    };
    Ok(pair(params::write(p, eq_gain(db)?)))
}

pub fn noise_reduction(on: bool) -> Vec<HidReport> {
    pair(params::write_switch(params::NOISE_REDUCTION, on))
}

/// The noise reduction levels SBC offers, in percent; the G6 stores them as half the fraction (100 % is 0.5).
pub const NOISE_REDUCTION_STEPS: [i64; 6] = [0, 20, 40, 60, 80, 100];

pub fn noise_reduction_level(percent: i64) -> Result<Vec<HidReport>, ProtoError> {
    if !NOISE_REDUCTION_STEPS.contains(&percent) {
        return refuse(format!(
            "noise reduction goes from 0 to 100 in steps of 20, not {percent}"
        ));
    }
    Ok(pair(params::write(
        params::NOISE_REDUCTION_LEVEL,
        (percent as f64 / 200.0) as f32,
    )))
}

pub fn echo_cancellation(on: bool) -> Vec<HidReport> {
    pair(params::write_switch(params::ECHO_CANCELLATION, on))
}

pub fn mic_smart_volume(on: bool) -> Vec<HidReport> {
    pair(params::write_switch(params::MIC_SMART_VOLUME, on))
}

pub fn mic_eq(on: bool) -> Vec<HidReport> {
    pair(params::write_switch(params::MIC_EQ, on))
}

/// The bands of a preset, each band SBC writes for it.
pub fn mic_eq_preset(p: MicEqPreset) -> Vec<HidReport> {
    params::MIC_EQ_BANDS
        .into_iter()
        .zip(p.writes())
        .filter_map(|(band, gain)| gain.map(|g| params::write(band, g)))
        .flatten()
        .collect()
}

pub fn voice_morph(on: bool) -> Vec<HidReport> {
    pair(params::write_switch(params::VOICE_MORPH, on))
}

/// A voice: its eight values to `95 0b`..`95 12` in order, each with its commit, as SBC sends a pick
/// (`g6-sbc-mit-e`).
pub fn voice_morph_voice(v: VoiceMorphVoice) -> Vec<HidReport> {
    params::VOICE_MORPH_VALUES
        .into_iter()
        .zip(v.values())
        .flat_map(|(p, x)| params::write(p, x))
        .collect()
}

// ---- lighting --------------------------------------------------------------------------------------------------

pub fn lighting_off() -> Vec<HidReport> {
    vec![hid(&[LEAD, 0x3a, 0x02, 0x06, 0x00])]
}

fn colour_byte(name: &str, v: i64) -> Result<u8, ProtoError> {
    u8::try_from(v).or_else(|_| refuse(format!("{name} goes from 0 to 255, not {v}")))
}

/// One colour group: light on, the zone header, then `<brightness> <blue> <green> <red>`.
fn colour_group(r: u8, g: u8, b: u8, brightness: u8) -> [HidReport; 3] {
    [
        hid(&[LEAD, 0x3a, 0x02, 0x06, 0x01]),
        hid(&[LEAD, 0x3a, 0x06, 0x04, 0x00, 0x03, 0x01, 0x00, 0x01]),
        hid(&[
            LEAD, 0x3a, 0x09, 0x0a, 0x00, 0x03, 0x01, 0x01, brightness, b, g, r,
        ]),
    ]
}

/// The light on in one colour at full brightness: the group three times, as SBC sends a colour change
/// (`g6-sbc-mit-b`, block 7).
pub fn static_colour(r: i64, g: i64, b: i64) -> Result<Vec<HidReport>, ProtoError> {
    let (r, g, b) = (
        colour_byte("red", r)?,
        colour_byte("green", g)?,
        colour_byte("blue", b)?,
    );
    Ok((0..3).flat_map(|_| colour_group(r, g, b, 0xff)).collect())
}

/// One frame of a host-driven effect: a single group at `brightness`.
pub fn colour_frame(r: i64, g: i64, b: i64, brightness: i64) -> Result<Vec<HidReport>, ProtoError> {
    Ok(colour_group(
        colour_byte("red", r)?,
        colour_byte("green", g)?,
        colour_byte("blue", b)?,
        colour_byte("brightness", brightness)?,
    )
    .to_vec())
}

// ---- audio class ------------------------------------------------------------------------------------------------

const MUTE: u8 = 0x01;
const VOLUME: u8 = 0x02;

pub fn mute(unit: AudioUnit, muted: bool) -> Vec<UsbRequest> {
    vec![UsbRequest::set_cur(
        MUTE,
        0x00,
        unit.id(),
        &[u8::from(muted)],
    )]
}

pub fn volume(
    unit: AudioUnit,
    percent: i64,
    channels: Channels,
) -> Result<Vec<UsbRequest>, ProtoError> {
    let step = curves::steps(unit);
    let raw = match curves::raw(unit, percent) {
        Some(raw) if percent % step == 0 => raw,
        _ if step == 1 => return refuse(format!("a volume goes from 0 to 100, not {percent}")),
        _ => {
            return refuse(format!(
                "this volume goes from 0 to 100 in steps of {step}, not {percent}"
            ));
        }
    };
    Ok(channels
        .list()
        .iter()
        .map(|c| UsbRequest::set_cur(VOLUME, *c as u8, unit.id(), &raw.to_le_bytes()))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::trimmed_hex;

    fn hexes(r: &[HidReport]) -> Vec<String> {
        r.iter().map(trimmed_hex).collect()
    }

    #[test]
    fn mode_switch_as_captured() {
        // g6-sbc-mit-b, block 6: SBX master on
        assert_eq!(
            hexes(&mode_switch(ModeSwitch::Sbx, true)),
            ["5a260507010001", "5a260308ffff"]
        );
    }

    #[test]
    fn static_colour_layout() {
        // g6-sbc-mit-b, block 7: red is "ff 00 00 ff" (brightness, blue, green, red)
        let r = static_colour(255, 0, 0).unwrap();
        assert_eq!(r.len(), 9);
        assert_eq!(trimmed_hex(&r[2]), "5a3a090a00030101ff0000ff");
        assert_eq!(r[0..3], r[3..6]);
        assert_eq!(r[0..3], r[6..9]);
        // ff ff 8d 67: blue ff, green 8d, red 67
        let c = static_colour(0x67, 0x8d, 0xff).unwrap();
        assert_eq!(trimmed_hex(&c[2]), "5a3a090a00030101ffff8d67");
    }

    #[test]
    fn smart_volume_modes_as_captured() {
        // g6-sbc-mit-b, block 1
        let h = |m| hexes(&smart_volume_mode(m));
        assert_eq!(
            h(SmartVolumeMode::Night),
            ["5a120701960600000040", "5a1103019606"]
        );
        assert_eq!(
            h(SmartVolumeMode::Loud),
            ["5a12070196060000803f", "5a1103019606"]
        );
        assert_eq!(
            h(SmartVolumeMode::Normal),
            [
                "5a1207019606",
                "5a1103019606",
                "5a12070196050000003f",
                "5a1103019605"
            ]
        );
    }

    #[test]
    fn preset_4_leaves_band_18_alone() {
        // g6-sbc-mit-a, "Mic EQ preset 4": seven bands, no 95 18
        let p = MicEqPreset::from_name("PRESET_4").unwrap();
        let ids: Vec<u8> = mic_eq_preset(p).iter().step_by(2).map(|r| r[5]).collect();
        assert_eq!(ids, [0x14, 0x15, 0x16, 0x17, 0x19, 0x1a, 0x1b]);
    }

    #[test]
    fn voice_morph_switch_as_captured() {
        // g6-sbc-mit-e: on at the start, off at the end
        assert_eq!(
            hexes(&voice_morph(true)),
            ["5a120701950a0000803f", "5a110301950a"]
        );
        assert_eq!(hexes(&voice_morph(false)), ["5a120701950a", "5a110301950a"]);
    }

    #[test]
    fn every_voice_as_captured() {
        // g6-sbc-mit-e: the eight 95 0b..12 values of each block, as the f32 bytes on the wire
        #[rustfmt::skip]
        let captured = [
            ("NEUTRAL", "0000c8430000af440000fa440000803f0000803f0000803f0000000000000000"),
            ("MALE", "0000c8430000af440000fa449a99193f6666863f0000803f0000000000000000"),
            ("FEMALE", "0000c8430000af4400c00a4514ae17401f856b3f0000803f0000000000000000"),
            ("KID", "0000c8430000af440000fa4400004040c3f5283f0000803f0000000000000000"),
            ("ELDERLY", "004032440080bb440000e1443333b33f9a99b93f0000803fc7293a3e00000000"),
            ("DEEP_VOICE", "acc5a943df4faa4400c0ff446fb5db3ecac4993f0000803f0000000000000000"),
            ("FROM_UP_NORTH", "0000c8430000af440000fa440000803f0000803ff38e53be000000006f67873e"),
            ("UNSTABLE", "0000c8430000af440000fa4414ae17401f856b3f000020400000000000000000"),
            ("EMO", "0000c8430000af440000fa440000803f0000803fcdcc4c3e0000000000000000"),
            ("ELF", "0000c7430060ae44003019457b148e3f8fc2753f0000803f0000000000000000"),
            ("DWARF", "0000934300e0be4400700045b81e453fec51783f0000803f0000000000000000"),
            ("DEMON", "0080e2430000c14400802245d7a3303f000000400000803f0000000000000000"),
            ("INFILTRATOR", "000048430040ab440000fa4452b89e3f14ae873f0000803fb81e053e00000000"),
            ("BRUTE", "0080bf430080b24400601f456666263f4ddba73f0000803f8fc2f53c00000000"),
            ("ORC", "0000ea430020a54400800945c3f5283f0000c03f0000803f0000000000000000"),
            ("MARINE", "0000c243006090440000e744cdcc4c3f713d8a3f713d0a3f0000000000000000"),
            ("CHIPMUNK", "0000c8430000af440000fa440000803f3a041a3f0000803f0000000000000000"),
            ("ROBOT", "0000c8430000af440000fa44986eb23f0000803f110107bc0000000000000000"),
        ];
        assert_eq!(captured.len(), VoiceMorphVoice::all().count());
        for (name, values) in captured {
            let r = voice_morph_voice(VoiceMorphVoice::from_name(name).unwrap());
            assert_eq!(r.len(), 16, "{name}");
            for (i, pair) in r.chunks(2).enumerate() {
                let id = format!("{:02x}", 0x0b + i);
                let v = &values[i * 8..i * 8 + 8];
                let data = crate::wire::hex(&pair[0][..10]);
                assert_eq!(data, format!("5a12070195{id}{v}"), "{name} {id}");
                assert!(pair[0][10..].iter().all(|b| *b == 0), "{name} {id}");
                assert_eq!(
                    trimmed_hex(&pair[1]),
                    format!("5a11030195{id}"),
                    "{name} {id}"
                );
            }
        }
    }

    #[test]
    fn volume_refuses_steps_off_the_curve() {
        assert!(volume(AudioUnit::RecordMic, 55, Channels::Both).is_err());
        assert!(volume(AudioUnit::RecordMic, 101, Channels::Both).is_err());
        let v = volume(AudioUnit::RecordMic, 100, Channels::Right).unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].w_value_le(), 0x0202);
        assert_eq!(v[0].data, [0x00, 0x09]);
    }
}
