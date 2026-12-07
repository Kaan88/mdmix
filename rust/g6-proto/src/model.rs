//! The settings as values: outputs, channels, filters, modes, SBX features, mic EQ presets and audio units. Each one
//! knows its wire code; the byte layouts live in [`crate::commands`] and [`crate::params`].

use crate::params::{self, Param};

/// Where the G6 plays: the line out (speakers) or the headphone jack. The wire code is the one the output report
/// carries and the output query answers with.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Output {
    Speakers,
    Headphones,
}

impl Output {
    pub const BOTH: [Output; 2] = [Output::Speakers, Output::Headphones];

    pub fn name(self) -> &'static str {
        match self {
            Output::Speakers => "Speakers",
            Output::Headphones => "Headphones",
        }
    }

    pub fn from_name(s: &str) -> Option<Output> {
        Self::BOTH.into_iter().find(|o| o.name() == s)
    }

    pub fn code(self) -> u8 {
        match self {
            Output::Speakers => 0x02,
            Output::Headphones => 0x04,
        }
    }

    pub fn from_code(code: u8) -> Option<Output> {
        Self::BOTH.into_iter().find(|o| o.code() == code)
    }

    pub fn other(self) -> Output {
        match self {
            Output::Speakers => Output::Headphones,
            Output::Headphones => Output::Speakers,
        }
    }
}

/// One side of a stereo volume control; the number is the channel byte of `wValue`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Channel {
    Left = 1,
    Right = 2,
}

/// Which sides a volume goes to. Both means left, then right, as SBC sends them.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Channels {
    #[default]
    Both,
    Left,
    Right,
}

impl Channels {
    pub fn list(self) -> &'static [Channel] {
        match self {
            Channels::Both => &[Channel::Left, Channel::Right],
            Channels::Left => &[Channel::Left],
            Channels::Right => &[Channel::Right],
        }
    }

    pub fn from_name(s: &str) -> Option<Channels> {
        match s {
            "Both" => Some(Channels::Both),
            "Left" => Some(Channels::Left),
            "Right" => Some(Channels::Right),
            _ => None,
        }
    }
}

/// The DAC's reconstruction filter. The names are the CLI values and the status JSON values.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DacFilter {
    FastMinimum,
    SlowMinimum,
    FastLinear,
    SlowLinear,
}

impl DacFilter {
    pub const ALL: [DacFilter; 4] = [
        DacFilter::FastMinimum,
        DacFilter::SlowMinimum,
        DacFilter::FastLinear,
        DacFilter::SlowLinear,
    ];

    pub fn name(self) -> &'static str {
        match self {
            DacFilter::FastMinimum => "FAST_ROLL_OFF_MINIMUM_PHASE",
            DacFilter::SlowMinimum => "SLOW_ROLL_OFF_MINIMUM_PHASE",
            DacFilter::FastLinear => "FAST_ROLL_OFF_LINEAR_PHASE",
            DacFilter::SlowLinear => "SLOW_ROLL_OFF_LINEAR_PHASE",
        }
    }

    /// As SBC's list shows it.
    pub fn label(self) -> &'static str {
        match self {
            DacFilter::FastMinimum => "Fast Roll-off / Minimum Phase",
            DacFilter::SlowMinimum => "Slow Roll-off / Minimum Phase",
            DacFilter::FastLinear => "Fast Roll-off / Linear Phase",
            DacFilter::SlowLinear => "Slow Roll-off / Linear Phase",
        }
    }

    /// The filter byte of the write and of the answer (`03` is skipped by the device's own list).
    pub fn code(self) -> u8 {
        match self {
            DacFilter::FastMinimum => 0x01,
            DacFilter::SlowMinimum => 0x02,
            DacFilter::FastLinear => 0x04,
            DacFilter::SlowLinear => 0x05,
        }
    }

    pub fn from_code(code: u8) -> Option<DacFilter> {
        Self::ALL.into_iter().find(|f| f.code() == code)
    }

    pub fn from_name(s: &str) -> Option<DacFilter> {
        Self::ALL.into_iter().find(|f| f.name() == s)
    }
}

/// The decoder's dynamic range mode, stored by the G6 as a float.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DecoderMode {
    Normal,
    Full,
    Night,
}

impl DecoderMode {
    pub const ALL: [DecoderMode; 3] = [DecoderMode::Normal, DecoderMode::Full, DecoderMode::Night];

    pub fn value(self) -> f32 {
        match self {
            DecoderMode::Full => 1.0,
            DecoderMode::Normal => 2.0,
            DecoderMode::Night => 3.0,
        }
    }

    pub fn from_value(v: f32) -> Option<DecoderMode> {
        Self::ALL.into_iter().find(|m| m.value() == v)
    }

    pub fn name(self) -> &'static str {
        match self {
            DecoderMode::Normal => "Normal",
            DecoderMode::Full => "Full",
            DecoderMode::Night => "Night",
        }
    }

    pub fn from_name(s: &str) -> Option<DecoderMode> {
        Self::ALL.into_iter().find(|m| m.name() == s)
    }
}

/// The five SBX features. Each has an on/off parameter and a level parameter (0..1 for 0..100 %).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SbxFeature {
    Surround,
    Crystalizer,
    Bass,
    SmartVolume,
    DialogPlus,
}

impl SbxFeature {
    /// The order the status lists them in (and the JSON keeps).
    pub const ALL: [SbxFeature; 5] = [
        SbxFeature::Surround,
        SbxFeature::Crystalizer,
        SbxFeature::Bass,
        SbxFeature::SmartVolume,
        SbxFeature::DialogPlus,
    ];

    /// The order SBC re-sends the switches in after an output change.
    pub const RESEND_ORDER: [SbxFeature; 5] = [
        SbxFeature::Surround,
        SbxFeature::Crystalizer,
        SbxFeature::Bass,
        SbxFeature::SmartVolume,
        SbxFeature::DialogPlus,
    ];

    pub fn switch(self) -> Param {
        match self {
            SbxFeature::Surround => params::SURROUND,
            SbxFeature::Crystalizer => params::CRYSTALIZER,
            SbxFeature::Bass => params::BASS,
            SbxFeature::SmartVolume => params::SMART_VOLUME,
            SbxFeature::DialogPlus => params::DIALOG_PLUS,
        }
    }

    pub fn level(self) -> Param {
        match self {
            SbxFeature::Surround => params::SURROUND_LEVEL,
            SbxFeature::Crystalizer => params::CRYSTALIZER_LEVEL,
            SbxFeature::Bass => params::BASS_LEVEL,
            SbxFeature::SmartVolume => params::SMART_VOLUME_LEVEL,
            SbxFeature::DialogPlus => params::DIALOG_PLUS_LEVEL,
        }
    }

    /// The key in the status JSON.
    pub fn key(self) -> &'static str {
        match self {
            SbxFeature::Surround => "surround",
            SbxFeature::Crystalizer => "crystalizer",
            SbxFeature::Bass => "bass",
            SbxFeature::SmartVolume => "smart_volume",
            SbxFeature::DialogPlus => "dialog_plus",
        }
    }

    /// Position in [`SbxFeature::ALL`].
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|f| *f == self).expect("listed")
    }
}

/// Smart Volume's mode (parameter `96 06`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SmartVolumeMode {
    Normal,
    Loud,
    Night,
}

impl SmartVolumeMode {
    pub const ALL: [SmartVolumeMode; 3] = [
        SmartVolumeMode::Normal,
        SmartVolumeMode::Loud,
        SmartVolumeMode::Night,
    ];

    pub fn value(self) -> f32 {
        match self {
            SmartVolumeMode::Normal => 0.0,
            SmartVolumeMode::Loud => 1.0,
            SmartVolumeMode::Night => 2.0,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            SmartVolumeMode::Normal => "Normal",
            SmartVolumeMode::Loud => "Loud",
            SmartVolumeMode::Night => "Night",
        }
    }

    pub fn from_value(v: f64) -> Option<SmartVolumeMode> {
        Self::ALL.into_iter().find(|m| f64::from(m.value()) == v)
    }

    pub fn from_name(s: &str) -> Option<SmartVolumeMode> {
        Self::ALL.into_iter().find(|m| m.name() == s)
    }
}

/// The two features that share the mode register and exclude each other.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ModeSwitch {
    Sbx,
    ScoutMode,
}

impl ModeSwitch {
    /// The selector byte of the write, which is also the feature's bit in the register.
    pub fn bit(self) -> u8 {
        match self {
            ModeSwitch::Sbx => 0x01,
            ModeSwitch::ScoutMode => 0x02,
        }
    }
}

/// A mic EQ preset: eight gains in dB for bands `95 14`..`95 1b`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MicEqPreset(usize);

/// Each preset as SBC writes it. A `None` gain is a band SBC leaves alone for that preset.
const MIC_EQ: [(&str, [Option<f32>; 8]); 11] = {
    const fn g(v: [f32; 8]) -> [Option<f32>; 8] {
        [
            Some(v[0]),
            Some(v[1]),
            Some(v[2]),
            Some(v[3]),
            Some(v[4]),
            Some(v[5]),
            Some(v[6]),
            Some(v[7]),
        ]
    }
    [
        ("PRESET_1", g([-3.0, -4.0, 0.0, 2.0, 3.0, -3.0, 4.0, 5.0])),
        ("PRESET_2", g([-3.0, -4.0, 0.0, 2.0, 4.0, -2.0, 2.0, 4.0])),
        ("PRESET_3", g([-2.0, -3.0, 3.0, 4.0, 4.0, -4.0, 3.0, 2.0])),
        // SBC leaves band 95 18 as it was (g6-sbc-mit-a, "Mic EQ preset 4")
        (
            "PRESET_4",
            [
                Some(-3.0),
                Some(-5.0),
                Some(0.0),
                Some(4.0),
                None,
                Some(-3.0),
                Some(0.0),
                Some(0.0),
            ],
        ),
        ("PRESET_5", g([-2.0, -3.0, 2.0, 4.0, 4.0, 0.0, -3.0, 2.0])),
        ("PRESET_6", g([-5.0, -4.0, -2.0, 0.0, 3.0, 4.0, 6.0, 7.0])),
        ("PRESET_7", g([0.0, 3.0, -2.0, -4.0, -4.0, -2.0, 5.0, 7.0])),
        ("PRESET_8", g([0.0, 0.0, 2.0, 2.0, 3.0, -4.0, 2.0, 4.0])),
        ("PRESET_9", g([0.0, 0.0, 2.0, 2.0, -2.0, 0.0, -4.0, 4.0])),
        ("PRESET_10", g([0.0, 2.0, -2.0, 0.0, 3.0, 5.0, 6.0, 5.0])),
        (
            "PRESET_DM_1",
            g([0.0, 8.0, 0.0, 12.0, 12.0, 4.0, 8.0, 10.0]),
        ),
    ]
};

impl MicEqPreset {
    pub fn all() -> impl Iterator<Item = MicEqPreset> {
        (0..MIC_EQ.len()).map(MicEqPreset)
    }

    pub fn from_name(s: &str) -> Option<MicEqPreset> {
        MIC_EQ.iter().position(|(n, _)| *n == s).map(MicEqPreset)
    }

    pub fn name(self) -> &'static str {
        MIC_EQ[self.0].0
    }

    /// The gains SBC writes, band by band; `None` where it writes nothing.
    pub fn writes(self) -> [Option<f32>; 8] {
        MIC_EQ[self.0].1
    }

    /// The gains the device holds after the preset, in dB; `None` for a band the preset leaves as it was.
    pub fn gains(self) -> [Option<f64>; 8] {
        self.writes().map(|g| g.map(f64::from))
    }
}

/// An audio-class unit with a mute and a stereo volume: the playback path, the monitoring mixer and the recording
/// sources. The number is the entity id (high byte of `wIndex`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AudioUnit {
    Playback = 0x01,
    RecordLineIn = 0x03,
    RecordMic = 0x04,
    RecordSpdifIn = 0x05,
    RecordWhatUHear = 0x06,
    MonitorLineIn = 0x09,
    MonitorMic = 0x0a,
    MonitorSpdifIn = 0x0c,
}

impl AudioUnit {
    /// The mixer's sources, in the order the command line applies them.
    pub const MIXER: [AudioUnit; 7] = [
        AudioUnit::MonitorLineIn,
        AudioUnit::MonitorMic,
        AudioUnit::MonitorSpdifIn,
        AudioUnit::RecordLineIn,
        AudioUnit::RecordMic,
        AudioUnit::RecordSpdifIn,
        AudioUnit::RecordWhatUHear,
    ];

    pub fn id(self) -> u8 {
        self as u8
    }
}
