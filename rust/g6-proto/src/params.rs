//! The float parameters the G6 keeps in three banks: recording (`95`), playback (`96`) and decoder (`97`).
//!
//! One table drives both directions. A write is `5a 12 07 01 <bank> <id> <f32 LE>` followed by the commit
//! `5a 11 03 01 <bank> <id>`; the same commit with nothing written before it is a query, answered
//! `5a 11 08 01 00 <bank> <id> <f32 LE>`.

use crate::wire::{HidReport, LEAD, hid};

/// One parameter: its bank and its id in the bank.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Param {
    pub bank: u8,
    pub id: u8,
}

pub const RECORDING: u8 = 0x95;
pub const PLAYBACK: u8 = 0x96;
pub const DECODER: u8 = 0x97;

const fn rec(id: u8) -> Param {
    Param {
        bank: RECORDING,
        id,
    }
}

const fn play(id: u8) -> Param {
    Param { bank: PLAYBACK, id }
}

// Playback bank: SBX features (switch, level), Smart Volume mode, equalizer.
pub const SURROUND: Param = play(0x00);
pub const SURROUND_LEVEL: Param = play(0x01);
pub const DIALOG_PLUS: Param = play(0x02);
pub const DIALOG_PLUS_LEVEL: Param = play(0x03);
pub const SMART_VOLUME: Param = play(0x04);
pub const SMART_VOLUME_LEVEL: Param = play(0x05);
pub const SMART_VOLUME_MODE: Param = play(0x06);
pub const CRYSTALIZER: Param = play(0x07);
pub const CRYSTALIZER_LEVEL: Param = play(0x08);
pub const EQ: Param = play(0x09);
pub const EQ_PREAMP: Param = play(0x0a);
/// Bands 31 Hz .. 16 kHz, in the order of [`EQ_BAND_LABELS`].
pub const EQ_BANDS: [Param; 10] = {
    let mut b = [play(0); 10];
    let mut i = 0;
    while i < 10 {
        b[i] = play(0x0b + i as u8);
        i += 1;
    }
    b
};
pub const BASS: Param = play(0x18);
pub const BASS_LEVEL: Param = play(0x19);

/// The band names SBC prints under its sliders.
pub const EQ_BAND_LABELS: [&str; 10] = [
    "31", "62", "125", "250", "500", "1k", "2k", "4k", "8k", "16k",
];
/// The equalizer's gain range in dB (preamp and bands).
pub const EQ_GAIN_MIN_DB: f64 = -12.0;
pub const EQ_GAIN_MAX_DB: f64 = 12.0;

// Recording bank: the microphone's processing.
pub const ECHO_CANCELLATION: Param = rec(0x00);
pub const NOISE_REDUCTION: Param = rec(0x04);
pub const NOISE_REDUCTION_LEVEL: Param = rec(0x05);
/// The Voice Morph switch (`g6-sbc-mit-e`). SBC also sets it to 0.0 when Direct mode goes off.
pub const VOICE_MORPH: Param = rec(0x0a);
/// The eight values of a Voice Morph voice, always written together in this order (`g6-sbc-mit-e`).
pub const VOICE_MORPH_VALUES: [Param; 8] = {
    let mut b = [rec(0); 8];
    let mut i = 0;
    while i < 8 {
        b[i] = rec(0x0b + i as u8);
        i += 1;
    }
    b
};
pub const MIC_EQ: Param = rec(0x13);
/// The mic equalizer's eight band gains in dB.
pub const MIC_EQ_BANDS: [Param; 8] = {
    let mut b = [rec(0); 8];
    let mut i = 0;
    while i < 8 {
        b[i] = rec(0x14 + i as u8);
        i += 1;
    }
    b
};
pub const MIC_SMART_VOLUME: Param = rec(0x2c);

// Decoder bank.
pub const DECODER_MODE: Param = Param {
    bank: DECODER,
    id: 0x02,
};

/// Writes `value` to `p`: the data report, then the commit.
pub fn write(p: Param, value: f32) -> [HidReport; 2] {
    let v = value.to_le_bytes();
    [
        hid(&[LEAD, 0x12, 0x07, 0x01, p.bank, p.id, v[0], v[1], v[2], v[3]]),
        hid(&query(p)),
    ]
}

/// A switch parameter: 1.0 for on, 0.0 for off.
pub fn write_switch(p: Param, on: bool) -> [HidReport; 2] {
    write(p, if on { 1.0 } else { 0.0 })
}

/// The bytes that ask for `p` (padded to a report when sent).
pub fn query(p: Param) -> [u8; 6] {
    [LEAD, 0x11, 0x03, 0x01, p.bank, p.id]
}

/// The value in an answer about `p`; `None` for an answer about anything else.
pub fn answer(p: Param, r: &HidReport) -> Option<f32> {
    (r[..7] == [LEAD, 0x11, 0x08, 0x01, 0x00, p.bank, p.id])
        .then(|| f32::from_le_bytes([r[7], r[8], r[9], r[10]]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::trimmed_hex;

    #[test]
    fn eq_on_as_captured() {
        // g6-sbc-mit-a: "EQ on"
        let [data, commit] = write_switch(EQ, true);
        assert_eq!(trimmed_hex(&data), "5a12070196090000803f");
        assert_eq!(trimmed_hex(&commit), "5a1103019609");
    }

    #[test]
    fn ids_are_where_the_captures_put_them() {
        assert_eq!(EQ_BANDS[0].id, 0x0b);
        assert_eq!(EQ_BANDS[9].id, 0x14);
        assert_eq!(MIC_EQ_BANDS[7].id, 0x1b);
        assert_eq!(VOICE_MORPH_VALUES[0].id, 0x0b);
        assert_eq!(VOICE_MORPH_VALUES[7].id, 0x12);
    }

    #[test]
    fn answers_are_matched_by_parameter() {
        let r = hid(&[0x5a, 0x11, 0x08, 0x01, 0x00, 0x97, 0x02, 0, 0, 0, 0x40]);
        assert_eq!(answer(DECODER_MODE, &r), Some(2.0));
        assert_eq!(answer(EQ, &r), None);
    }
}
