//! Volume in percent to the audio-class value (signed 16-bit, 1/256 dB) per unit, as SBC's sliders send it.
//!
//! None of these curves is a simple formula of the percentage, so they are data:
//! - Playback (unit 01): all 101 steps, from the 100 -> 0 -> 100 drag in `g6-sbc-mit-b`.
//! - Recording (units 03, 04, 05, 06): every tenth step. 70..100 % match the drags in `g6-sbc-mit-c` (units 04 and
//!   06, which also give every step from 68 to 100 %); units 03 and 05 sent the same values as 04 at the points
//!   `g6-sbc-mit-a` shows. 100 % is +9 dB on both captured units.
//! - Monitoring (units 09, 0a, 0c): every tenth step on the playback taper (no capture confirms the points below
//!   the top; line in and S/PDIF in sent other values at -0.4 .. -3 dB), except the top, which is per unit:
//!   +9 dB for the mic (0a) and +0.125 dB for line in (09), both seen in `g6-sbc-mit-a`. S/PDIF in (0c) was never
//!   seen at 100 % and keeps 0 dB.

use crate::model::AudioUnit;

/// Playback, 0..=100 %.
const PLAYBACK: [u16; 101] = [
    0xc000, 0xc7bd, 0xccd7, 0xd0a8, 0xd3b3, 0xd63d, 0xd869, 0xda50, 0xdc00, 0xdd86, //
    0xdee7, 0xe02c, 0xe157, 0xe26d, 0xe370, 0xe463, 0xe548, 0xe621, 0xe6ed, 0xe7b0, //
    0xe869, 0xe91a, 0xe9c3, 0xea65, 0xeb01, 0xeb97, 0xec27, 0xecb2, 0xed38, 0xedb9, //
    0xee37, 0xeeb1, 0xef26, 0xef99, 0xf008, 0xf074, 0xf0dd, 0xf144, 0xf1a7, 0xf209, //
    0xf268, 0xf2c4, 0xf31f, 0xf377, 0xf3ce, 0xf422, 0xf475, 0xf4c6, 0xf515, 0xf563, //
    0xf5b0, 0xf5fa, 0xf644, 0xf68c, 0xf6d3, 0xf718, 0xf75c, 0xf79f, 0xf7e1, 0xf822, //
    0xf862, 0xf8a1, 0xf8df, 0xf91b, 0xf957, 0xf992, 0xf9cc, 0xfa05, 0xfa3e, 0xfa75, //
    0xfaac, 0xfae2, 0xfb18, 0xfb4c, 0xfb80, 0xfbb3, 0xfbe6, 0xfc18, 0xfc49, 0xfc7a, //
    0xfcaa, 0xfcd9, 0xfd08, 0xfd36, 0xfd64, 0xfd91, 0xfdbe, 0xfdea, 0xfe16, 0xfe41, //
    0xfe6c, 0xfe96, 0xfec0, 0xfee9, 0xff12, 0xff3b, 0xff63, 0xff8b, 0xffb2, 0xffd9, //
    0x0000,
];

/// Recording, 0, 10, .., 100 %.
const RECORDING: [u16; 11] = [
    0xd000, 0xe62e, 0xeed7, 0xf452, 0xf857, 0xfb84, 0xfe25, 0x0064, 0x02c2, 0x058f, 0x0900,
];

/// The raw value for `percent` on `unit`, or `None` for a step the curve doesn't have.
pub fn raw(unit: AudioUnit, percent: i64) -> Option<u16> {
    let p = usize::try_from(percent).ok().filter(|p| *p <= 100)?;
    match unit {
        AudioUnit::Playback => Some(PLAYBACK[p]),
        AudioUnit::RecordLineIn
        | AudioUnit::RecordMic
        | AudioUnit::RecordSpdifIn
        | AudioUnit::RecordWhatUHear => tenth(p).map(|i| RECORDING[i]),
        AudioUnit::MonitorLineIn | AudioUnit::MonitorMic | AudioUnit::MonitorSpdifIn => {
            let i = tenth(p)?;
            Some(if i == 10 {
                monitor_top(unit)
            } else {
                PLAYBACK[p]
            })
        }
    }
}

fn tenth(p: usize) -> Option<usize> {
    p.is_multiple_of(10).then_some(p / 10)
}

/// The top of a monitoring unit: +9 dB for the mic and +0.125 dB for line in, as SBC sends them at 100 %
/// (`g6-sbc-mit-a`, "Mixer"); S/PDIF in was not seen at the top and keeps 0 dB.
fn monitor_top(unit: AudioUnit) -> u16 {
    match unit {
        AudioUnit::MonitorMic => 0x0900,
        AudioUnit::MonitorLineIn => 0x0020,
        _ => 0x0000,
    }
}

/// The percentages a unit's curve has.
pub fn steps(unit: AudioUnit) -> i64 {
    match unit {
        AudioUnit::Playback => 1,
        _ => 10,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_ends_and_middle() {
        assert_eq!(raw(AudioUnit::Playback, 0), Some(0xc000));
        assert_eq!(raw(AudioUnit::Playback, 50), Some(0xf5b0));
        assert_eq!(raw(AudioUnit::Playback, 100), Some(0x0000));
        assert_eq!(raw(AudioUnit::Playback, 101), None);
        assert!(PLAYBACK.windows(2).all(|w| (w[0] as i16) < (w[1] as i16)));
    }

    #[test]
    fn playback_takes_every_percent() {
        // g6-sbc-mit-b, block 2: 73 % is 4c fb
        assert_eq!(steps(AudioUnit::Playback), 1);
        assert_eq!(raw(AudioUnit::Playback, 73), Some(0xfb4c));
        assert_eq!(raw(AudioUnit::Playback, 1), Some(0xc7bd));
    }

    #[test]
    fn monitoring_tops_per_unit() {
        assert_eq!(raw(AudioUnit::MonitorMic, 100), Some(0x0900));
        assert_eq!(raw(AudioUnit::MonitorLineIn, 100), Some(0x0020));
        assert_eq!(raw(AudioUnit::MonitorSpdifIn, 100), Some(0x0000));
        assert_eq!(raw(AudioUnit::MonitorMic, 50), raw(AudioUnit::Playback, 50));
    }

    #[test]
    fn recording_top_is_plus_9_db() {
        // g6-sbc-mit-c: units 04 and 06 dragged to the top
        assert_eq!(raw(AudioUnit::RecordMic, 100), Some(0x0900));
        assert_eq!(raw(AudioUnit::RecordWhatUHear, 70), Some(0x0064));
        assert_eq!(raw(AudioUnit::RecordMic, 75), None);
    }
}
