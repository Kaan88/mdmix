//! What a device control asks for: a typed [`Setting`] and a [`Val`], and the one write it stands for: the CLI's HID
//! action ([`Setting::action`]) or a Windows mixer value ([`Setting::target`], through Core Audio).
//!
//! Every HID setting maps to exactly one `g6` flag ([`Setting::flag`], [`argv`]) and to the same
//! `g6_proto::plan::Action` the CLI builds for that flag, so the reports sent are the ones `tests/vectors/writes.json`
//! checks. Nothing here builds bytes: `Action::batches` does. The mixer settings have no CLI flag: they write the
//! endpoint and topology controls Windows' own volume mixer writes. The speaker setup stays read only.
//!
//! The lighting effects are the exception to a setting's one write: the G6 stores no effect, so the window streams
//! frames from its own device worker ([`effect_cmds_in`] builds the commands) and nothing is read back.

use g6_osaudio::{DeviceFormat, Flow, FormatChoices};
use g6_proto::effects::Effect;
use g6_proto::eq_presets;
use g6_proto::model::{
    DacFilter, DecoderMode, MicEqPreset, ModeSwitch, Output, SbxControl, SmartVolumeMode,
    VoiceMorphVoice,
};
use g6_proto::params::{EQ_BAND_LABELS, EQ_GAIN_MAX_DB, EQ_GAIN_MIN_DB};
use g6_proto::plan::Action;
use g6_proto::status::DeviceStatus;

use crate::facts;
use crate::model::{MONITORING, MixerView, Model, RECORDING};
use crate::prefs::SavedEffect;
use crate::worker::{Cmd, EffectRun};

/// One device setting the window can write. Effects and bands are by index into `SbxControl::ALL` and
/// `EQ_BAND_LABELS`; the mixer strips are by index into [`RECORDING`] and [`MONITORING`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Setting {
    Sbx,
    ScoutMode,
    EffectOn(u8),
    EffectLevel(u8),
    SmartMode,
    Output,
    DirectMode,
    SpdifDirect,
    LineOutVirt,
    DecoderMode,
    DacFilter,
    Eq,
    EqPreset,
    EqPreamp,
    EqBand(u8),
    MicBoost,
    NoiseReductionSwitch,
    NoiseReduction,
    Aec,
    MicSmartVolume,
    MicEq,
    MicEqPreset,
    /// One of SBC's SBX profiles (an index into `sbx_profiles::profile_ids`), written as `--sbx-profile`.
    SbxProfile,
    /// The Voice Morph switch (`95 0a`).
    VoiceMorph,
    /// The Voice Morph voice: an index into `VoiceMorphVoice::all()`.
    VoiceMorphVoice,
    Lighting,
    Colour,
    /// The lighting effect this window streams to the G6: 0 Off, 1 Pulsate, 2 Cycle, 3 Music.
    Effect,
    /// The running effect's speed: value 0 halves its period (faster), 1 doubles it (slower). The CLI's
    /// `--lighting-effect-period` takes any finite number above 0, so no step has an end of its own.
    EffectPeriod,
    /// Music's colour source: on cycles the colour wheel, off keeps the window's colour.
    MusicWheel,
    VolumeRing,
    /// Windows' volume of the playback master (0..100 %).
    MasterVolume,
    /// Windows' mute of the playback master.
    MasterMute,
    /// Windows' volume of a recording source (index into [`RECORDING`]).
    RecordingVolume(u8),
    /// Windows' mute of a recording source.
    RecordingMute(u8),
    /// The mute of a monitoring topology part (index into [`MONITORING`]).
    MonitoringMute(u8),
    /// The level in dB of a monitoring topology part, only where Windows reports its range.
    MonitoringLevel(u8),
    /// Windows' default format of the playback master's endpoint (SBC's Playback "Audio Quality"); the value is
    /// [`format_val`]. Windows only.
    PlaybackQuality,
    /// The same for a recording endpoint (index into [`RECORDING`]): the External Mic is SBC's Recording >
    /// Microphone "Audio Quality", Line In, SPDIF In and What U Hear its Other Input ones.
    RecordingQuality(u8),
    /// Windows' speaker setup of the G6 playback endpoint: an index into `facts::LAYOUTS` (the CLI's
    /// `--playback-speakers-to-*`). Windows keeps one for the endpoint, so it is set for the output in use.
    SpeakerSetup,
    /// Windows' left/right balance (-100..100) of an endpoint: an index into `model::OS_ENDPOINTS` (the CLI's
    /// `--playback-balance` and `--mixer-recording-*-balance`).
    Balance(u8),
    /// Make the endpoint (index into `model::OS_ENDPOINTS`) Windows' default device of its direction (the CLI's
    /// `--set-default-endpoint NAME --set-default-endpoint-role Device`). Only On can be written: Windows has no
    /// "not default", another device is made the default instead.
    DefaultDevice(u8),
    /// The same for the default communication device (`--set-default-endpoint-role Communication`).
    DefaultComm(u8),
}

/// One Windows mixer change: what Core Audio writes instead of an HID report.
#[derive(Clone, Debug, PartialEq)]
pub enum OsWrite {
    /// `IAudioEndpointVolume::SetMasterVolumeLevelScalar`; `endpoint` is `None` for the playback master (the
    /// default, or first, G6 endpoint).
    EndpointVolume {
        flow: Flow,
        endpoint: Option<String>,
        percent: i64,
    },
    /// `IAudioEndpointVolume::SetMute`; `endpoint` as above.
    EndpointMute {
        flow: Flow,
        endpoint: Option<String>,
        muted: bool,
    },
    /// `IAudioMute::SetMute` on a monitoring topology part.
    MonitoringMute { strip: String, muted: bool },
    /// `IAudioVolumeLevel::SetLevelUniform`, already clamped to the part's range.
    MonitoringLevel { strip: String, db: f64 },
    /// `IPolicyConfig` `SetPropertyValue` and `SetDeviceFormat`: the playback endpoint's speaker setup.
    SpeakerSetup(g6_osaudio::settings::SpeakerSetup),
    /// `IAudioEndpointVolume::SetChannelVolumeLevelScalar` on the first two channels; `endpoint` as above.
    Balance {
        flow: Flow,
        endpoint: Option<String>,
        balance: i64,
    },
    /// `IPolicyConfig::SetDefaultEndpoint`; `endpoint` as above.
    DefaultEndpoint {
        flow: Flow,
        endpoint: Option<String>,
        role: g6_osaudio::settings::DefaultRole,
    },
    /// `IPolicyConfig::SetDeviceFormat`: the endpoint's default format; `endpoint` as above.
    DeviceFormat {
        flow: Flow,
        endpoint: Option<String>,
        format: DeviceFormat,
    },
}

/// A format as an "Audio Quality" value: rate, depth and channels packed (the container and speaker mask are the
/// endpoint's own, so a read back in another container is the same choice).
pub fn format_val(f: &DeviceFormat) -> Val {
    Val::Int(
        (i64::from(f.rate) << 16) | (i64::from(f.bits & 0xff) << 8) | i64::from(f.channels & 0xff),
    )
}

/// What a write sends: the CLI's HID reports, or a Windows mixer value.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Hid(Action),
    Os(OsWrite),
}

/// A setting's value: a switch, or a number whose meaning is the setting's (a level, an index into its choices, mic
/// boost in dB, an EQ gain in tenths of a dB, a colour as 0xRRGGBB — see [`rgb_val`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Val {
    On(bool),
    Int(i64),
}

/// A colour as [`Setting::Colour`]'s value: 0xRRGGBB packed into `Val::Int` (the picker may land on any of the
/// 16,777,216 colours, so an index into a list of swatches would not do).
pub const fn rgb_val(rgb: [u8; 3]) -> Val {
    Val::Int(((rgb[0] as i64) << 16) | ((rgb[1] as i64) << 8) | rgb[2] as i64)
}

/// The colour in a [`Setting::Colour`] value.
pub fn rgb_of(v: Val) -> Option<[u8; 3]> {
    let Val::Int(n) = v else {
        return None;
    };
    if !(0..=0xFF_FFFF).contains(&n) {
        return None;
    }
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

/// A colour as the window shows it: `#1a2b3c`, the form the picker's own hex field uses.
pub fn hex_of(rgb: [u8; 3]) -> String {
    let [r, g, b] = rgb;
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// The SBX effects' names, in `SbxControl::ALL` order.
pub const EFFECT_NAMES: [&str; 5] = ["Surround", "Crystalizer", "Bass", "Smart Volume", "Dialog+"];
#[cfg(test)]
const EFFECT_FLAGS: [&str; 5] = [
    "--sbx-surround",
    "--sbx-crystalizer",
    "--sbx-bass",
    "--sbx-smart-volume",
    "--sbx-dialog-plus",
];

/// The static colours the Lighting page offers as quick picks (`--lighting-rgb R G B`); the picker can land on any
/// colour. The G6 can't be asked for its colour.
pub const SWATCHES: [(&str, [u8; 3]); 8] = [
    ("Red", [255, 0, 0]),
    ("Orange", [255, 96, 0]),
    ("Yellow", [255, 200, 0]),
    ("Green", [0, 255, 0]),
    ("Cyan", [0, 200, 255]),
    ("Blue", [0, 0, 255]),
    ("Purple", [160, 0, 255]),
    ("White", [255, 255, 255]),
];

/// The Lighting page's effect choices, in the segment's order: Off, then `Effect::ALL` in its order.
pub const EFFECT_LABELS: [&str; 4] = ["Off", "Pulsate", "Cycle", "Music"];

/// The Period row's two buttons: [`Setting::EffectPeriod`] values 0 and 1.
pub const PERIOD_LABELS: [&str; 2] = ["Faster", "Slower"];

/// The effect a [`Setting::Effect`] value stands for; `None` is Off (and any other value).
fn effect_at(v: Val) -> Option<Effect> {
    match v {
        Val::Int(n) => usize::try_from(n)
            .ok()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| Effect::ALL.get(i).copied()),
        Val::On(_) => None,
    }
}

/// Where an effect sits in the Lighting page's segment: Off is 0, then `Effect::ALL`'s order.
pub fn effect_index(effect: Option<Effect>) -> usize {
    effect.map_or(0, |e| {
        Effect::ALL
            .iter()
            .position(|x| *x == e)
            .map_or(0, |i| i + 1)
    })
}

/// The strips' names are in [`RECORDING`] and [`MONITORING`]; an index past the end names no strip.
fn strip_name(names: &[&str], i: u8) -> String {
    names
        .get(usize::from(i))
        .copied()
        .unwrap_or("Unknown strip")
        .to_string()
}

/// The entry at `i` of a per-strip list; the settings only make indexes the list has.
fn strip_mut_any<T>(list: &mut [T], i: u8) -> &mut T {
    list.get_mut(usize::from(i))
        .expect("a strip index within its list")
}

/// The strip at `i`; the page and the settings only make indexes the strips have.
fn strip_mut(list: &mut [crate::model::Strip], i: u8) -> &mut crate::model::Strip {
    list.get_mut(usize::from(i))
        .expect("a strip index within its list")
}

fn effect(i: u8) -> SbxControl {
    SbxControl::ALL[usize::from(i).min(4)]
}

#[cfg(test)]
fn on_off(on: bool) -> &'static str {
    if on { "Enabled" } else { "Disabled" }
}

/// The format a [`format_val`] stands for (with the channel count's own container and mask).
fn format_of_val(v: Val) -> Option<DeviceFormat> {
    let Val::Int(n) = v else { return None };
    let rate = u32::try_from(n >> 16).ok()?;
    let bits = ((n >> 8) & 0xff) as u16;
    let channels = (n & 0xff) as u16;
    (rate > 0 && bits > 0 && channels > 0).then(|| DeviceFormat::pcm(channels, bits, bits, rate))
}

/// SBC's label of a format: "24 bit, 48 kHz", with `channels` "2 channel, 24 bit, 48 kHz".
pub fn format_label(f: &DeviceFormat, channels: bool) -> String {
    if channels {
        f.label_with_channels()
    } else {
        f.label()
    }
}

/// Tenths of a dB as the CLI takes them: "-12", "3.5".
fn tenths_text(t: i64) -> String {
    if t % 10 == 0 {
        format!("{}", t / 10)
    } else {
        format!("{:.1}", t as f64 / 10.0)
    }
}

fn tenths(db: f64) -> i64 {
    (db * 10.0).round() as i64
}

fn mic_eq_presets() -> Vec<MicEqPreset> {
    MicEqPreset::all().collect()
}

fn voices() -> Vec<VoiceMorphVoice> {
    VoiceMorphVoice::all().collect()
}

impl Setting {
    /// Every setting, for the tests.
    #[cfg(test)]
    pub fn all() -> Vec<Setting> {
        use Setting as S;
        let mut v = vec![S::Sbx, S::ScoutMode];
        for i in 0..5 {
            v.push(S::EffectOn(i));
            v.push(S::EffectLevel(i));
        }
        v.extend([
            S::SmartMode,
            S::SbxProfile,
            S::Output,
            S::DirectMode,
            S::SpdifDirect,
            S::LineOutVirt,
            S::DecoderMode,
            S::DacFilter,
            S::Eq,
            S::EqPreset,
            S::EqPreamp,
        ]);
        v.extend((0..10).map(S::EqBand));
        v.extend([
            S::MicBoost,
            S::NoiseReductionSwitch,
            S::NoiseReduction,
            S::Aec,
            S::MicSmartVolume,
            S::MicEq,
            S::MicEqPreset,
            S::VoiceMorph,
            S::VoiceMorphVoice,
            S::Lighting,
            S::Colour,
            S::Effect,
            S::EffectPeriod,
            S::MusicWheel,
            S::VolumeRing,
            S::MasterVolume,
            S::MasterMute,
        ]);
        v.extend((0..5).map(S::RecordingVolume));
        v.extend((0..5).map(S::RecordingMute));
        v.extend((0..4).map(S::MonitoringMute));
        v.extend((0..4).map(S::MonitoringLevel));
        v.push(S::PlaybackQuality);
        v.extend((0..4).map(S::RecordingQuality));
        v.push(S::SpeakerSetup);
        for i in 0..crate::model::OS_ENDPOINTS as u8 {
            v.extend([S::Balance(i), S::DefaultDevice(i), S::DefaultComm(i)]);
        }
        v
    }

    /// A setting written through Windows (`Core Audio`) instead of the CLI's HID reports.
    pub fn is_mixer(self) -> bool {
        use Setting as S;
        matches!(
            self,
            S::MasterVolume
                | S::MasterMute
                | S::RecordingVolume(_)
                | S::RecordingMute(_)
                | S::MonitoringMute(_)
                | S::MonitoringLevel(_)
                | S::PlaybackQuality
                | S::RecordingQuality(_)
                | S::SpeakerSetup
                | S::Balance(_)
                | S::DefaultDevice(_)
                | S::DefaultComm(_)
        )
    }

    /// The "Audio Quality" view of this setting in a Windows view, and whether its labels name the channels (the
    /// recording one does, as SBC's).
    pub fn formats(self, mx: Option<&MixerView>) -> Option<(&FormatChoices, bool)> {
        match self {
            Setting::PlaybackQuality => Some((mx?.playback_format.as_ref()?, false)),
            Setting::RecordingQuality(i) => {
                Some((mx?.recording_formats.get(usize::from(i))?.as_ref()?, true))
            }
            _ => None,
        }
    }

    /// A dropdown's choices in a model: "Audio Quality" lists what Windows read; the rest are [`Setting::options`].
    pub fn options_in(self, m: &Model) -> Vec<(String, Val)> {
        match self.formats(m.mixer.as_ref()) {
            Some((fc, channels)) => fc
                .supported
                .iter()
                .map(|f| (format_label(f, channels), format_val(f)))
                .collect(),
            None => self.options(),
        }
    }

    /// The name in a toast: "SBX Surround set to 62 %".
    pub fn label(self) -> String {
        use Setting as S;
        match self {
            S::Sbx => "SBX".into(),
            S::ScoutMode => "Scout Mode".into(),
            S::EffectOn(i) | S::EffectLevel(i) => {
                format!("SBX {}", EFFECT_NAMES[usize::from(i).min(4)])
            }
            S::SmartMode => "Smart Volume mode".into(),
            S::SbxProfile => "SBX profile".into(),
            S::Output => "Output".into(),
            S::DirectMode => "Direct mode".into(),
            S::SpdifDirect => "SPDIF-Out Direct".into(),
            S::LineOutVirt => "Headphone virtualization to Line Out".into(),
            S::DecoderMode => "Decoder dynamic range".into(),
            S::DacFilter => "DAC filter".into(),
            S::Eq => "Equalizer".into(),
            S::EqPreset => "EQ preset".into(),
            S::EqPreamp => "EQ preamp".into(),
            S::EqBand(i) => format!("EQ band {}", facts::band_labels()[usize::from(i).min(9)]),
            S::MicBoost => "Mic boost".into(),
            S::NoiseReductionSwitch => "Noise reduction".into(),
            S::NoiseReduction => "Noise reduction level".into(),
            S::Aec => "Acoustic echo cancellation".into(),
            S::MicSmartVolume => "Mic Smart Volume".into(),
            S::MicEq => "Mic EQ".into(),
            S::MicEqPreset => "Mic EQ preset".into(),
            S::VoiceMorph => "Voice Morph".into(),
            S::VoiceMorphVoice => "Voice Morph voice".into(),
            S::Lighting => "Lighting".into(),
            S::Colour => "Lighting colour".into(),
            S::Effect => "Lighting effect".into(),
            S::EffectPeriod => "Lighting effect period".into(),
            S::MusicWheel => "Music colour cycle".into(),
            S::VolumeRing => "Volume ring light".into(),
            S::MasterVolume => "Master volume".into(),
            S::MasterMute => "Master mute".into(),
            S::RecordingVolume(i) => {
                format!("{} volume", strip_name(&RECORDING, i))
            }
            S::RecordingMute(i) => format!("{} mute", strip_name(&RECORDING, i)),
            S::MonitoringMute(i) => format!("{} mute", strip_name(&MONITORING, i)),
            S::MonitoringLevel(i) => format!("{} level", strip_name(&MONITORING, i)),
            S::PlaybackQuality => "Playback audio quality".into(),
            S::RecordingQuality(i) => format!("{} audio quality", strip_name(&RECORDING, i)),
            S::SpeakerSetup => "Speaker setup".into(),
            S::Balance(i) => format!("{} balance", crate::model::os_endpoint(i).2),
            S::DefaultDevice(i) => format!("{} as default device", crate::model::os_endpoint(i).2),
            S::DefaultComm(i) => format!(
                "{} as default communication device",
                crate::model::os_endpoint(i).2
            ),
        }
    }

    /// The `g6` flag the setting is written with; `None` for a Windows mixer setting, which has no flag. Each HID
    /// setting has its own (checked by the tests, which also compare the reports with what the CLI sends for it).
    /// The two effect settings have no single flag either: theirs are the ones the CLI streams the effect with, and
    /// they run from this window instead.
    #[cfg(test)]
    pub fn flag(self) -> Option<String> {
        use Setting as S;
        Some(match self {
            S::Sbx => "--sbx".into(),
            S::ScoutMode => "--scout-mode".into(),
            S::EffectOn(i) => EFFECT_FLAGS[usize::from(i).min(4)].into(),
            S::EffectLevel(i) => format!("{}-value", EFFECT_FLAGS[usize::from(i).min(4)]),
            S::SmartMode => "--sbx-smart-volume-special-value".into(),
            S::SbxProfile => "--sbx-profile".into(),
            S::Output => "--set-output".into(),
            S::DirectMode => "--playback-direct-mode".into(),
            S::SpdifDirect => "--playback-spdif-out-direct-mode".into(),
            S::LineOutVirt => "--playback-line-out-headphone-virtualization".into(),
            S::DecoderMode => "--decoder-mode".into(),
            S::DacFilter => "--playback-filter".into(),
            S::Eq => "--eq".into(),
            S::EqPreset => "--eq-preset".into(),
            S::EqPreamp => "--eq-preamp".into(),
            S::EqBand(i) => format!("--eq-band {}", EQ_BAND_LABELS[usize::from(i).min(9)]),
            S::MicBoost => "--recording-mic-boost-db".into(),
            S::NoiseReductionSwitch => "--recording-voice-clarity".into(),
            S::NoiseReduction => "--recording-voice-clarity-noise-reduction".into(),
            S::Aec => "--recording-voice-clarity-aec".into(),
            S::MicSmartVolume => "--recording-voice-clarity-smart-volume".into(),
            S::MicEq => "--recording-voice-clarity-mic-eq".into(),
            S::MicEqPreset => "--recording-voice-clarity-mic-eq-preset".into(),
            S::VoiceMorph => "--recording-voice-morph".into(),
            S::VoiceMorphVoice => "--recording-voice-morph-voice".into(),
            // Off is --lighting-disable; on again re-sends the colour (--lighting-rgb).
            S::Lighting => "--lighting-disable".into(),
            S::Colour => "--lighting-rgb".into(),
            // The CLI streams the effect from the same flag; Music cycles its colours without --lighting-rgb.
            S::Effect => "--lighting-effect".into(),
            S::EffectPeriod => "--lighting-effect-period".into(),
            S::MusicWheel => "--lighting-effect music (colour cycle)".into(),
            S::VolumeRing => "--lighting-volume-ring".into(),
            S::MasterVolume
            | S::MasterMute
            | S::RecordingVolume(_)
            | S::RecordingMute(_)
            | S::MonitoringMute(_)
            | S::MonitoringLevel(_)
            | S::PlaybackQuality
            | S::RecordingQuality(_)
            | S::SpeakerSetup
            | S::Balance(_)
            | S::DefaultDevice(_)
            | S::DefaultComm(_) => return None,
        })
    }

    /// Whether Undo may re-send the value from before. Not for the output switch, Direct mode or a preset: what Undo
    /// should re-send for those is an open device question (`doc/gui-plan.md`).
    pub fn undoable(self) -> bool {
        !matches!(
            self,
            Setting::Output | Setting::DirectMode | Setting::EqPreset | Setting::SbxProfile
        )
    }

    /// The G6 can't be asked for this one: what was written is kept as the value.
    pub fn unreadable(self) -> bool {
        self == Setting::Colour
    }

    /// A slider's ends and step in the unit it shows (percent or dB). `Val::Int` is that number, in tenths for dB.
    pub fn range(self) -> Option<(f32, f32, f32)> {
        use Setting as S;
        match self {
            S::EffectLevel(_) => Some((0.0, 100.0, 1.0)),
            S::NoiseReduction => Some((0.0, 100.0, 20.0)),
            S::MasterVolume | S::RecordingVolume(_) => Some((0.0, 100.0, 1.0)),
            S::Balance(_) => Some((-100.0, 100.0, 1.0)),
            S::EqPreamp | S::EqBand(_) => Some((EQ_GAIN_MIN_DB as f32, EQ_GAIN_MAX_DB as f32, 0.5)),
            _ => None,
        }
    }

    /// A slider's range in a model: a monitoring level's range is the one Windows reported for its part, so it
    /// has a slider only where Core Audio gave one. Everything else uses [`Setting::range`].
    pub fn range_in(self, m: &Model) -> Option<(f32, f32, f32)> {
        if let Setting::MonitoringLevel(i) = self {
            let range = m.mixer.as_ref()?.monitoring.get(usize::from(i))?.db_range?;
            let step = if range.step_db > 0.0 {
                range.step_db as f32
            } else {
                0.5
            };
            return Some((range.min_db as f32, range.max_db as f32, step));
        }
        self.range()
    }

    /// The value a key moves a slider to from `cur`, or `None` when the slider can't move that way (no range, or already
    /// at the end). A step is the slider's own step, a page about a tenth of its travel (at least a step), Home and
    /// End its ends. The result is clamped to the range and made a `Val` as a dragged value is.
    #[cfg(test)]
    pub fn nudged(self, m: &Model, cur: Val, by: Nudge) -> Option<Val> {
        self.nudged_by(m, cur, by, None)
    }

    /// [`Setting::nudged`] for a control whose step is its own (`step`, the Bass and Treble sliders' whole dB)
    /// rather than the setting's.
    pub fn nudged_by(self, m: &Model, cur: Val, by: Nudge, step: Option<f32>) -> Option<Val> {
        let (lo, hi, own) = self.range_in(m)?;
        // A control's own step also lands on its own grid: Bass at +2.5 dB goes to +4 (or +2), not +3.5.
        let snap = step.is_some();
        let step = step.unwrap_or(own);
        // A step is never less than what a value can say: a tenth of a dB, one percent.
        let unit = if matches!(
            self,
            Setting::EqPreamp | Setting::EqBand(_) | Setting::MonitoringLevel(_)
        ) {
            0.1
        } else {
            1.0
        };
        let step = step.max(unit);
        let now = self.unit_of(cur).clamp(lo, hi);
        let page = (((hi - lo) / 10.0 / step).round() * step).max(step);
        let to = match by {
            Nudge::Down => now - step,
            Nudge::Up => now + step,
            Nudge::PageDown => now - page,
            Nudge::PageUp => now + page,
            Nudge::Min => lo,
            Nudge::Max => hi,
        }
        .clamp(lo, hi);
        let to = if snap {
            (lo + ((to - lo) / step).round() * step).clamp(lo, hi)
        } else {
            to
        };
        let v = self.val_of(to);
        (v != self.val_of(now)).then_some(v)
    }

    /// A slider's value in its unit as a `Val`.
    pub fn val_of(self, v: f32) -> Val {
        match self {
            Setting::EqPreamp | Setting::EqBand(_) | Setting::MonitoringLevel(_) => {
                Val::Int(tenths(f64::from(v)))
            }
            _ => Val::Int(v.round() as i64),
        }
    }

    /// A `Val` of a slider in its unit.
    pub fn unit_of(self, v: Val) -> f32 {
        match (self, v) {
            (Setting::EqPreamp | Setting::EqBand(_) | Setting::MonitoringLevel(_), Val::Int(t)) => {
                t as f32 / 10.0
            }
            (_, Val::Int(n)) => n as f32,
            (_, Val::On(b)) => f32::from(u8::from(b)),
        }
    }

    /// The value segment `k` of this setting's segmented choice writes; `None` when the CLI has no write for it.
    pub fn seg_val(self, k: usize) -> Option<Val> {
        match self {
            // Normal, Loud, Night. The CLI takes Night and Loud only; the window writes Normal too.
            Setting::SmartMode => (k < 3).then_some(Val::Int(k as i64)),
            // Off, Pulsate, Cycle, Music: the effect's index in the segment.
            Setting::Effect => (k < EFFECT_LABELS.len()).then_some(Val::Int(k as i64)),
            // Faster, Slower.
            Setting::EffectPeriod => (k < PERIOD_LABELS.len()).then_some(Val::Int(k as i64)),
            Setting::Output => (k < 2).then_some(Val::Int(k as i64)),
            Setting::SpeakerSetup => (k < facts::LAYOUTS.len()).then_some(Val::Int(k as i64)),
            Setting::DecoderMode => (k < 3).then_some(Val::Int(k as i64)),
            Setting::MicBoost => facts::MIC_BOOSTS
                .get(k)
                .and_then(|b| b.parse().ok())
                .map(Val::Int),
            _ => None,
        }
    }

    /// The choices of a dropdown, as (label, value).
    pub fn options(self) -> Vec<(String, Val)> {
        match self {
            Setting::DacFilter => DacFilter::ALL
                .iter()
                .enumerate()
                .map(|(i, f)| (f.label().to_string(), Val::Int(i as i64)))
                .collect(),
            Setting::SbxProfile => g6_proto::sbx_profiles::profile_ids()
                .enumerate()
                .map(|(i, id)| (facts::profile_label(id), Val::Int(i as i64)))
                .collect(),
            Setting::EqPreset => eq_presets::preset_ids()
                .enumerate()
                .map(|(i, id)| (id.to_string(), Val::Int(i as i64)))
                .collect(),
            Setting::MicEqPreset => mic_eq_presets()
                .iter()
                .enumerate()
                .map(|(i, p)| (facts::mic_eq_name(p.name()), Val::Int(i as i64)))
                .collect(),
            Setting::VoiceMorphVoice => voices()
                .iter()
                .enumerate()
                .map(|(i, v)| (v.label().to_string(), Val::Int(i as i64)))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The value as words: "62 %", "On", "Headphones", "+2.5 dB".
    pub fn text(self, v: Val) -> String {
        use Setting as S;
        let pick = |list: &[&str], n: i64| {
            usize::try_from(n)
                .ok()
                .and_then(|i| list.get(i))
                .map_or_else(|| n.to_string(), |s| s.to_string())
        };
        match (self, v) {
            (_, Val::On(b)) => if b { "On" } else { "Off" }.into(),
            (S::EffectLevel(_) | S::NoiseReduction, Val::Int(n)) => format!("{n} %"),
            (S::MasterVolume | S::RecordingVolume(_), Val::Int(n)) => format!("{n} %"),
            (S::Balance(_), Val::Int(n)) => facts::balance_text(n),
            (S::EqPreamp | S::EqBand(_) | S::MonitoringLevel(_), Val::Int(t)) => {
                facts::db(t as f64 / 10.0)
            }
            (S::MicBoost, Val::Int(n)) => format!("{n} dB"),
            (S::SmartMode, Val::Int(n)) => pick(&facts::SMART_MODES, n),
            (S::Output, Val::Int(n)) => pick(&facts::OUTPUTS, n),
            (S::SpeakerSetup, Val::Int(n)) => pick(&facts::LAYOUTS, n),
            (S::DecoderMode, Val::Int(n)) => pick(&facts::DECODER_MODES, n),
            (
                S::DacFilter | S::EqPreset | S::SbxProfile | S::MicEqPreset | S::VoiceMorphVoice,
                Val::Int(n),
            ) => self
                .options()
                .into_iter()
                .find(|(_, o)| *o == Val::Int(n))
                .map_or_else(|| n.to_string(), |(l, _)| l),
            (S::Colour, v) => rgb_of(v).map_or_else(|| format!("{v:?}"), hex_of),
            (S::PlaybackQuality | S::RecordingQuality(_), v) => format_of_val(v).map_or_else(
                || format!("{v:?}"),
                |f| format_label(&f, self != S::PlaybackQuality),
            ),
            (S::Effect, v) => pick(&EFFECT_LABELS, effect_index(effect_at(v)) as i64),
            (_, Val::Int(n)) => n.to_string(),
        }
    }

    /// What the device (or, for the colour, this session) says the setting is. `None`: not read, not known, or not
    /// one of the values the window writes. The mixer settings read the Windows view in the model; the effect
    /// settings read this window's own.
    pub fn current(self, m: &Model) -> Option<Val> {
        match self {
            Setting::Effect => Some(Val::Int(effect_index(m.effect) as i64)),
            Setting::MusicWheel => Some(Val::On(m.music_wheel)),
            _ => self.value_in(&m.status, m.mixer.as_ref(), m.colour),
        }
    }

    /// The value of the setting in a status (the colour is the session's own, never read; the mixer strips come
    /// from Windows' view).
    fn value_in(
        self,
        s: &DeviceStatus,
        mixer: Option<&MixerView>,
        colour: Option<[u8; 3]>,
    ) -> Option<Val> {
        use Setting as S;
        let on = |b: Option<bool>| b.map(Val::On);
        let rec = s.recording.unwrap_or_default();
        let index = |i: Option<usize>| i.map(|i| Val::Int(i as i64));
        let strip = |list: &[crate::model::Strip], i: u8| list.get(usize::from(i)).copied();
        match self {
            S::Sbx => on(s.sbx_enabled),
            S::ScoutMode => on(s.scout_mode),
            S::EffectOn(i) => on(s.sbx_control(effect(i)).and_then(|e| e.enabled)),
            S::EffectLevel(i) => s.sbx_control(effect(i)).and_then(|e| e.level).map(Val::Int),
            S::SmartMode => index(facts::index_of(
                &facts::SMART_MODES,
                s.smart_volume_mode.as_deref(),
            )),
            S::SbxProfile => index(facts::sbx_profile_index(s)),
            S::Output => index(facts::output_index(s)),
            S::DirectMode => on(s.direct_mode),
            S::SpdifDirect => on(s.spdif_direct),
            S::LineOutVirt => on(s.line_out_headphone_virtualization),
            S::DecoderMode => index(facts::index_of(
                &facts::DECODER_MODES,
                s.decoder_mode.as_deref(),
            )),
            S::DacFilter => index(
                s.dac_filter
                    .as_deref()
                    .and_then(DacFilter::from_name)
                    .and_then(|f| DacFilter::ALL.iter().position(|x| *x == f)),
            ),
            S::Eq => on(s.eq_enabled),
            S::EqPreset => index(
                facts::eq_preset_name(s)
                    .and_then(|n| eq_presets::preset_ids().position(|id| id == n)),
            ),
            S::EqPreamp => s.eq_preamp_db.map(|d| Val::Int(tenths(d))),
            S::EqBand(i) => s
                .eq_bands_db
                .and_then(|b| b[usize::from(i).min(9)])
                .map(|d| Val::Int(tenths(d))),
            S::MicBoost => s.mic_boost_db.map(|d| Val::Int(i64::from(d))),
            S::NoiseReductionSwitch => on(rec.noise_reduction),
            S::NoiseReduction => rec.noise_reduction_level.map(Val::Int),
            S::Aec => on(rec.acoustic_echo_cancellation),
            S::MicSmartVolume => on(rec.smart_volume),
            S::MicEq => on(rec.mic_eq),
            S::MicEqPreset => index(
                s.mic_eq_preset
                    .as_deref()
                    .and_then(MicEqPreset::from_name)
                    .and_then(|p| mic_eq_presets().iter().position(|x| *x == p)),
            ),
            S::VoiceMorph => on(rec.voice_morph),
            S::VoiceMorphVoice => index(
                s.voice_morph_voice
                    .as_deref()
                    .and_then(VoiceMorphVoice::from_name)
                    .and_then(|v| voices().iter().position(|x| *x == v)),
            ),
            S::Lighting => on(s.rgb_enabled),
            S::Colour => colour.map(rgb_val),
            // Kept by the window, not the G6: `current` answers these.
            S::Effect | S::EffectPeriod | S::MusicWheel => None,
            S::VolumeRing => on(s.ring_enabled),
            S::MasterVolume => mixer?.master.volume.map(|v| Val::Int(i64::from(v))),
            S::MasterMute => on(mixer?.master.muted),
            S::RecordingVolume(i) => strip(&mixer?.recording, i)?
                .volume
                .map(|v| Val::Int(i64::from(v))),
            S::RecordingMute(i) => on(strip(&mixer?.recording, i)?.muted),
            S::MonitoringMute(i) => on(strip(&mixer?.monitoring, i)?.muted),
            S::MonitoringLevel(i) => strip(&mixer?.monitoring, i)?
                .db
                .map(|d| Val::Int(tenths(d))),
            S::PlaybackQuality | S::RecordingQuality(_) => {
                self.formats(mixer)?.0.current.as_ref().map(format_val)
            }
            S::SpeakerSetup => index(mixer?.layout_index()),
            S::Balance(i) => mixer?
                .balance
                .get(usize::from(i))
                .copied()
                .flatten()
                .map(Val::Int),
            S::DefaultDevice(i) => mixer?
                .defaults
                .get(usize::from(i))
                .copied()
                .flatten()
                .map(|(d, _)| Val::On(d)),
            S::DefaultComm(i) => mixer?
                .defaults
                .get(usize::from(i))
                .copied()
                .flatten()
                .map(|(_, c)| Val::On(c)),
        }
    }

    /// Whether the device now has `v`: `Some(true)` it does, `Some(false)` it has something else, `None` it didn't
    /// say. A preset counts as there when the curve is its curve, whichever name the curve is found under.
    pub fn confirmed(self, v: Val, m: &Model) -> Option<bool> {
        // A mixer value is answered by Windows' view itself: no view at all means nothing was answered (the G6
        // being away or Core Audio failing), not that it has another value.
        if self.is_mixer() {
            m.mixer.as_ref()?;
            return self.current(m).map(|c| mixer_close(self, c, v, m));
        }
        if self == Setting::EqPreset {
            // Only a curve this read answered says which preset is there.
            facts::eq_curve(&m.heard)?;
            let (Val::Int(i), Some(out)) = (v, facts::output_of(&m.heard)) else {
                return None;
            };
            let id = eq_presets::preset_ids().nth(usize::try_from(i).ok()?)?;
            let (pre, bands) = eq_presets::eq_preset_values(id, out).ok()?;
            let (have_pre, have) = facts::eq_curve(&m.status)?;
            let close = |a: f64, b: f64| (a - b).abs() < 0.01;
            return Some(
                close(pre, have_pre) && bands.iter().zip(have).all(|((_, a), b)| close(*a, b)),
            );
        }
        if self == Setting::SbxProfile {
            // Profiles can share settings: the one asked for counts as there when its settings are.
            let Val::Int(i) = v else { return None };
            facts::sbx_profile_is_on(&m.heard, 0)?;
            return facts::sbx_profile_is_on(&m.status, usize::try_from(i).ok()?);
        }
        if self.unreadable() {
            return None;
        }
        // The last read left this setting out: the model still shows the value from before, but that is not an
        // answer, so a pending value keeps waiting for one.
        self.value_in(&m.heard, m.mixer.as_ref(), m.colour)?;
        self.current(m).map(|c| c == v)
    }

    /// Shows `v` in the model as if the device had it: the pending value drawn until the read-back comes.
    pub fn put(self, v: Val, m: &mut Model) {
        use Setting as S;
        if self.is_mixer() {
            self.put_mixer(v, m);
            return;
        }
        let s: &mut DeviceStatus = &mut m.status;
        let int = match v {
            Val::Int(n) => n,
            Val::On(b) => i64::from(b),
        };
        let on = match v {
            Val::On(b) => b,
            Val::Int(n) => n != 0,
        };
        let idx = usize::try_from(int).unwrap_or(usize::MAX);
        match self {
            S::Sbx => s.sbx_enabled = Some(on),
            S::ScoutMode => s.scout_mode = Some(on),
            S::EffectOn(i) | S::EffectLevel(i) => {
                let mut all = s.sbx.unwrap_or_default();
                let e = &mut all[usize::from(i).min(4)];
                if matches!(self, S::EffectOn(_)) {
                    e.enabled = Some(on);
                } else {
                    e.level = Some(int);
                }
                s.sbx = Some(all);
            }
            S::SmartMode => {
                s.smart_volume_mode = facts::SMART_MODES.get(idx).map(|n| n.to_string());
                // Normal also sets the Smart Volume level to 50 % (the write sends 96 05 = 0.5 after it)
                if idx == 0 {
                    let mut all = s.sbx.unwrap_or_default();
                    all[SbxControl::SmartVolume.index()].level = Some(50);
                    s.sbx = Some(all);
                }
            }
            S::SbxProfile => {
                let id = g6_proto::sbx_profiles::profile_ids().nth(idx);
                if let (Some(out), Some(id)) = (facts::output_of(s), id)
                    && let Ok(p) = g6_proto::sbx_profiles::sbx_profile(id, out)
                {
                    let mut all = s.sbx.unwrap_or_default();
                    for (e, (on, level)) in all.iter_mut().zip(p.effects) {
                        e.enabled = Some(on);
                        e.level = Some(level);
                    }
                    s.sbx = Some(all);
                    s.smart_volume_mode = Some(p.smart_volume_mode.name().to_string());
                    s.sbx_enabled = Some(p.sbx);
                    s.scout_mode = Some(p.scout_mode);
                }
            }
            S::Output => s.output = facts::OUTPUTS.get(idx).map(|n| n.to_string()),
            S::DirectMode => s.direct_mode = Some(on),
            S::SpdifDirect => {
                s.spdif_direct = Some(on);
                // the write turns Direct mode off when it is on
                if on && s.direct_mode == Some(true) {
                    s.direct_mode = Some(false);
                }
            }
            S::LineOutVirt => s.line_out_headphone_virtualization = Some(on),
            S::DecoderMode => {
                s.decoder_mode = facts::DECODER_MODES.get(idx).map(|n| n.to_string());
            }
            S::DacFilter => s.dac_filter = DacFilter::ALL.get(idx).map(|f| f.name().to_string()),
            S::Eq => s.eq_enabled = Some(on),
            S::EqPreset => {
                let out = facts::output_of(s);
                let id = eq_presets::preset_ids().nth(idx);
                if let (Some(out), Some(id)) = (out, id)
                    && let Ok((pre, bands)) = eq_presets::eq_preset_values(id, out)
                {
                    s.eq_preamp_db = Some(pre);
                    s.eq_bands_db = Some(bands.map(|(_, db)| Some(db)));
                }
            }
            S::EqPreamp => s.eq_preamp_db = Some(int as f64 / 10.0),
            S::EqBand(i) => {
                let mut b = s.eq_bands_db.unwrap_or([None; 10]);
                b[usize::from(i).min(9)] = Some(int as f64 / 10.0);
                s.eq_bands_db = Some(b);
            }
            S::MicBoost => s.mic_boost_db = u8::try_from(int).ok(),
            S::NoiseReductionSwitch | S::NoiseReduction | S::Aec | S::MicSmartVolume | S::MicEq => {
                let mut r = s.recording.unwrap_or_default();
                match self {
                    S::NoiseReductionSwitch => r.noise_reduction = Some(on),
                    S::NoiseReduction => r.noise_reduction_level = Some(int),
                    S::Aec => r.acoustic_echo_cancellation = Some(on),
                    S::MicSmartVolume => r.smart_volume = Some(on),
                    _ => r.mic_eq = Some(on),
                }
                s.recording = Some(r);
            }
            S::MicEqPreset => {
                s.mic_eq_preset = mic_eq_presets().get(idx).map(|p| p.name().to_string());
            }
            S::VoiceMorph => {
                let mut r = s.recording.unwrap_or_default();
                r.voice_morph = Some(on);
                s.recording = Some(r);
            }
            S::VoiceMorphVoice => {
                s.voice_morph_voice = voices().get(idx).map(|v| v.name().to_string());
            }
            S::Lighting => s.rgb_enabled = Some(on),
            S::Colour => {
                if let Some(rgb) = rgb_of(v) {
                    m.colour = Some(rgb);
                    m.status.rgb_enabled = Some(true);
                }
            }
            S::Effect => m.effect = effect_at(v),
            // Kept by `effect_cmds_in`, which also restarts the stream.
            S::EffectPeriod => {}
            S::MusicWheel => m.music_wheel = on,
            S::VolumeRing => s.ring_enabled = Some(on),
            S::MasterVolume | S::MasterMute => {}
            S::RecordingVolume(_) | S::RecordingMute(_) => {}
            S::MonitoringMute(_) | S::MonitoringLevel(_) => {}
            S::PlaybackQuality | S::RecordingQuality(_) | S::SpeakerSetup => {}
            S::Balance(_) | S::DefaultDevice(_) | S::DefaultComm(_) => {}
        }
    }

    /// The Windows view with `v` put into the strip this setting is: the pending value drawn until the mixer is
    /// read back. A view that isn't there stays absent (nothing to draw it in).
    fn put_mixer(self, v: Val, m: &mut Model) {
        use Setting as S;
        let Some(mx) = m.mixer.as_mut() else {
            return;
        };
        let int = match v {
            Val::Int(n) => n,
            Val::On(b) => i64::from(b),
        };
        let on = match v {
            Val::On(b) => b,
            Val::Int(n) => n != 0,
        };
        let strip = strip_mut;
        match self {
            S::MasterVolume => mx.master.volume = u8::try_from(int.clamp(0, 100)).ok(),
            S::MasterMute => mx.master.muted = Some(on),
            S::RecordingVolume(i) => {
                strip(&mut mx.recording, i).volume = u8::try_from(int.clamp(0, 100)).ok();
            }
            S::RecordingMute(i) => strip(&mut mx.recording, i).muted = Some(on),
            S::MonitoringMute(i) => strip(&mut mx.monitoring, i).muted = Some(on),
            S::MonitoringLevel(i) => {
                strip(&mut mx.monitoring, i).db = Some(int as f64 / 10.0);
            }
            S::PlaybackQuality | S::RecordingQuality(_) => {
                let fc = match self {
                    S::RecordingQuality(i) => strip_mut_any(&mut mx.recording_formats, i),
                    _ => &mut mx.playback_format,
                };
                if let Some(fc) = fc.as_mut()
                    && let Some(f) = fc.supported.iter().find(|f| format_val(f) == v)
                {
                    fc.current = Some(*f);
                }
            }
            S::SpeakerSetup => {
                mx.speaker_layout = usize::try_from(int)
                    .ok()
                    .and_then(|i| facts::LAYOUTS.get(i))
                    .map(|l| l.to_string());
            }
            S::Balance(i) => {
                if let Some(b) = mx.balance.get_mut(usize::from(i)) {
                    *b = Some(int.clamp(-100, 100));
                }
            }
            S::DefaultDevice(i) | S::DefaultComm(i) => {
                // The one made default takes the role from the other endpoints of its direction.
                let flow = crate::model::os_endpoint(i).0;
                let device = matches!(self, S::DefaultDevice(_));
                for (k, d) in mx.defaults.iter_mut().enumerate() {
                    let Some((dev, com)) = d.as_mut() else {
                        continue;
                    };
                    let slot = if device { dev } else { com };
                    if k == usize::from(i) {
                        *slot = on;
                    } else if on && crate::model::os_endpoint(k as u8).0 == flow {
                        *slot = false;
                    }
                }
            }
            _ => unreachable!("not a mixer setting"),
        }
    }

    /// The CLI action that writes `v`: the one `g6 <argv>` builds. An error says why there is none.
    pub fn action(self, v: Val, m: &Model) -> Result<Action, String> {
        use Setting as S;
        let bad = || format!("{} can't be set to {v:?}.", self.label());
        let idx = |v: Val| match v {
            Val::Int(n) => usize::try_from(n).ok(),
            Val::On(_) => None,
        };
        let int = |v: Val| match v {
            Val::Int(n) => Some(n),
            Val::On(_) => None,
        };
        let on = |v: Val| match v {
            Val::On(b) => Some(b),
            Val::Int(_) => None,
        };
        Ok(match self {
            S::Sbx => A::ModeSwitch(ModeSwitch::Sbx, on(v).ok_or_else(bad)?),
            S::ScoutMode => A::ModeSwitch(ModeSwitch::ScoutMode, on(v).ok_or_else(bad)?),
            S::EffectOn(i) => A::SbxSwitch(effect(i), on(v).ok_or_else(bad)?),
            S::EffectLevel(i) => A::SbxLevel(effect(i), int(v).ok_or_else(bad)?),
            S::SmartMode => A::SmartVolumeMode(
                idx(v)
                    .and_then(|i| facts::SMART_MODES.get(i))
                    .and_then(|n| SmartVolumeMode::from_name(n))
                    .ok_or_else(bad)?,
            ),
            S::SbxProfile => {
                let id = idx(v)
                    .and_then(|i| g6_proto::sbx_profiles::profile_ids().nth(i))
                    .ok_or_else(bad)?;
                // The settings for the output in use, named, as `--sbx-profile ID --sbx-profile-output OUT` writes.
                let out = facts::output_of(&m.status)
                    .ok_or("The output isn't known, so the profile's settings can't be chosen.")?;
                A::SbxProfile(id.to_string(), Some(out))
            }
            S::Output => A::SetOutput(match idx(v) {
                Some(0) => Output::Speakers,
                Some(1) => Output::Headphones,
                _ => return Err(bad()),
            }),
            S::DirectMode => A::DirectMode(on(v).ok_or_else(bad)?),
            S::SpdifDirect => A::SpdifOutDirectMode(on(v).ok_or_else(bad)?),
            S::LineOutVirt => A::LineOutHeadphoneVirtualization(on(v).ok_or_else(bad)?),
            S::DecoderMode => A::DecoderMode(
                idx(v)
                    .and_then(|i| facts::DECODER_MODES.get(i))
                    .and_then(|n| DecoderMode::from_name(n))
                    .ok_or_else(bad)?,
            ),
            S::DacFilter => A::DacFilter(
                idx(v)
                    .and_then(|i| DacFilter::ALL.get(i).copied())
                    .ok_or_else(bad)?,
            ),
            S::Eq => A::Eq(on(v).ok_or_else(bad)?),
            S::EqPreset => {
                let id = idx(v)
                    .and_then(|i| eq_presets::preset_ids().nth(i))
                    .ok_or_else(bad)?;
                // The curve for the output in use, named, as `--eq-preset ID --eq-preset-output OUT` writes it.
                let out = facts::output_of(&m.status)
                    .ok_or("The output isn't known, so the preset's curve can't be chosen.")?;
                A::EqPreset(id.to_string(), Some(out))
            }
            S::EqPreamp => A::EqPreamp(int(v).ok_or_else(bad)? as f64 / 10.0),
            S::EqBand(i) => A::EqBand(
                EQ_BAND_LABELS[usize::from(i).min(9)].to_string(),
                tenths_text(int(v).ok_or_else(bad)?),
            ),
            S::MicBoost => A::MicBoost(int(v).ok_or_else(bad)?),
            S::NoiseReductionSwitch => A::NoiseReduction(on(v).ok_or_else(bad)?),
            S::NoiseReduction => A::NoiseReductionLevel(int(v).ok_or_else(bad)?),
            S::Aec => A::Aec(on(v).ok_or_else(bad)?),
            S::MicSmartVolume => A::MicSmartVolume(on(v).ok_or_else(bad)?),
            S::MicEq => A::MicEq(on(v).ok_or_else(bad)?),
            S::MicEqPreset => A::MicEqPreset(
                idx(v)
                    .and_then(|i| mic_eq_presets().get(i).copied())
                    .ok_or_else(bad)?,
            ),
            S::VoiceMorph => A::VoiceMorph(on(v).ok_or_else(bad)?),
            S::VoiceMorphVoice => A::VoiceMorphVoice(
                idx(v)
                    .and_then(|i| voices().get(i).copied())
                    .ok_or_else(bad)?,
            ),
            S::Lighting => match on(v).ok_or_else(bad)? {
                false => A::LightingDisable,
                true => {
                    let [r, g, b] = m.colour.ok_or(
                        "The G6 can't be asked which colour it had: pick a colour to turn the light on.",
                    )?;
                    A::LightingRgb([r, g, b].map(i64::from))
                }
            },
            S::Colour => A::LightingRgb(rgb_of(v).ok_or_else(bad)?.map(i64::from)),
            // An effect is streamed by the worker frame by frame, as the CLI's --lighting-effect does: there is no
            // one report (or one flag) that sets it.
            S::Effect | S::EffectPeriod | S::MusicWheel => {
                return Err(format!(
                    "{} runs from this window while it is open; the G6 stores no effect.",
                    self.label()
                ));
            }
            S::VolumeRing => A::LightingVolumeRing(on(v).ok_or_else(bad)?),
            S::MasterVolume
            | S::MasterMute
            | S::RecordingVolume(_)
            | S::RecordingMute(_)
            | S::MonitoringMute(_)
            | S::MonitoringLevel(_)
            | S::PlaybackQuality
            | S::RecordingQuality(_)
            | S::SpeakerSetup
            | S::Balance(_)
            | S::DefaultDevice(_)
            | S::DefaultComm(_) => {
                return Err(format!("{} is set through Windows, not HID.", self.label()));
            }
        })
    }

    /// What writing `v` sends: the CLI's HID action, or the Windows mixer value (`Core Audio`).
    pub fn target(self, v: Val, m: &Model) -> Result<Target, String> {
        use Setting as S;
        let bad = || format!("{} can't be set to {v:?}.", self.label());
        let number = |v: Val| match v {
            Val::Int(n) => Some(n),
            Val::On(_) => None,
        };
        let switch = |v: Val| match v {
            Val::On(b) => Some(b),
            Val::Int(_) => None,
        };
        let percent = |v: Val| {
            number(v)
                .map(|n| n.clamp(0, 100))
                .ok_or_else(|| format!("{} needs a percent.", self.label()))
        };
        let strip_of = |names: &[&str], i: u8| strip_name(names, i);
        Ok(match self {
            S::MasterVolume => Target::Os(OsWrite::EndpointVolume {
                flow: Flow::Playback,
                endpoint: None,
                percent: percent(v)?,
            }),
            S::MasterMute => Target::Os(OsWrite::EndpointMute {
                flow: Flow::Playback,
                endpoint: None,
                muted: switch(v).ok_or_else(bad)?,
            }),
            S::RecordingVolume(i) => Target::Os(OsWrite::EndpointVolume {
                flow: Flow::Recording,
                endpoint: Some(strip_of(&RECORDING, i)),
                percent: percent(v)?,
            }),
            S::RecordingMute(i) => Target::Os(OsWrite::EndpointMute {
                flow: Flow::Recording,
                endpoint: Some(strip_of(&RECORDING, i)),
                muted: switch(v).ok_or_else(bad)?,
            }),
            S::MonitoringMute(i) => Target::Os(OsWrite::MonitoringMute {
                strip: strip_of(&MONITORING, i),
                muted: switch(v).ok_or_else(bad)?,
            }),
            S::MonitoringLevel(i) => {
                let range = m
                    .mixer
                    .as_ref()
                    .and_then(|mx| mx.monitoring.get(usize::from(i)))
                    .and_then(|s| s.db_range)
                    .ok_or(
                        "Windows doesn't report this part's level range, so its level can't be set.",
                    )?;
                let db = number(v).ok_or_else(bad)? as f64 / 10.0;
                Target::Os(OsWrite::MonitoringLevel {
                    strip: strip_of(&MONITORING, i),
                    db: g6_osaudio::clamp_db(db, range),
                })
            }
            S::PlaybackQuality | S::RecordingQuality(_) => {
                let (fc, _) = self
                    .formats(m.mixer.as_ref())
                    .ok_or("Windows gave no formats for this endpoint.")?;
                // The container and speaker mask are the ones the endpoint took this choice in.
                let format = *fc
                    .supported
                    .iter()
                    .find(|f| format_val(f) == v)
                    .ok_or_else(|| {
                        format!("Windows doesn't list {} for this endpoint.", self.text(v))
                    })?;
                let (flow, endpoint) = match self {
                    S::RecordingQuality(i) => (Flow::Recording, Some(strip_of(&RECORDING, i))),
                    _ => (Flow::Playback, None),
                };
                Target::Os(OsWrite::DeviceFormat {
                    flow,
                    endpoint,
                    format,
                })
            }
            S::SpeakerSetup => {
                use g6_osaudio::settings::SpeakerSetup as Sp;
                Target::Os(OsWrite::SpeakerSetup(match number(v) {
                    Some(0) => Sp::Stereo,
                    Some(1) => Sp::FivePointOne,
                    Some(2) => Sp::SevenPointOne,
                    _ => return Err(bad()),
                }))
            }
            S::Balance(i) => {
                let (flow, endpoint, _) = crate::model::os_endpoint(i);
                Target::Os(OsWrite::Balance {
                    flow,
                    endpoint: endpoint.map(str::to_string),
                    balance: number(v).ok_or_else(bad)?.clamp(-100, 100),
                })
            }
            S::DefaultDevice(i) | S::DefaultComm(i) => {
                use g6_osaudio::settings::DefaultRole;
                if switch(v) != Some(true) {
                    return Err(format!(
                        "Windows can't make a device not the default: make another one the default instead ({}).",
                        self.label()
                    ));
                }
                let (flow, endpoint, _) = crate::model::os_endpoint(i);
                Target::Os(OsWrite::DefaultEndpoint {
                    flow,
                    endpoint: endpoint.map(str::to_string),
                    role: if matches!(self, S::DefaultDevice(_)) {
                        DefaultRole::Device
                    } else {
                        DefaultRole::Communication
                    },
                })
            }
            _ => Target::Hid(self.action(v, m)?),
        })
    }
}

use Action as A;

/// Whether the mixer reads back `have` for the asked `want`. Windows quantises: a volume of 37% can read 36%, and a
/// monitoring level snaps to its dB step, so one percent (half a step, in tenths of dB) off still counts as taken.
fn mixer_close(s: Setting, have: Val, want: Val, m: &Model) -> bool {
    let (Val::Int(h), Val::Int(w)) = (have, want) else {
        return have == want;
    };
    if matches!(s, Setting::PlaybackQuality | Setting::RecordingQuality(_)) {
        return h == w;
    }
    let tol = match s {
        Setting::MonitoringLevel(i) => {
            let step = m
                .mixer
                .as_ref()
                .and_then(|mx| mx.monitoring.get(usize::from(i)))
                .and_then(|st| st.db_range)
                .map_or(0.0, |r| r.step_db);
            // Tenths of dB; at least one tenth so rounding of the reading itself is allowed for.
            ((step * 10.0 / 2.0).ceil() as i64).max(1)
        }
        _ => 1,
    };
    (h - w).abs() <= tol
}

/// The writes that apply a saved lighting profile, in order: the light (off, or on in its colour), the effect and
/// the volume ring. An effect's own period isn't one of the window's choices, so it is left as the effect's.
pub fn lighting_profile_intents(
    p: &g6_device::lighting_store::LightingProfile,
) -> Vec<(Setting, Val)> {
    let mut v = Vec::new();
    match (p.on, p.rgb) {
        (Some(false), _) => {
            v.push((Setting::Effect, Val::Int(0)));
            v.push((Setting::Lighting, Val::On(false)));
        }
        (_, Some(rgb)) => v.push((Setting::Colour, rgb_val(rgb))),
        _ => {}
    }
    if p.on != Some(false) {
        let effect = p.effect.as_deref().and_then(|e| Effect::from_name(e).ok());
        v.push((Setting::Effect, Val::Int(effect_index(effect) as i64)));
    }
    if let Some(ring) = p.ring {
        v.push((Setting::VolumeRing, Val::On(ring)));
    }
    v
}

/// The run the worker streams for `effect`: the effect's own period (the CLI's default), the window's colour where
/// the effect takes one, and the colour to put back when the effect stops. The window itself builds runs from the
/// colour it shows ([`effect_cmds_in`]); this is the model's own colour, for the tests.
#[cfg(test)]
pub fn effect_run(effect: Effect, m: &Model) -> EffectRun {
    run_in(effect, effect.default_period(), m.colour, m.music_wheel)
}

/// [`effect_run`] for the colour the window shows, which may still be pending.
fn run_in(effect: Effect, period: f64, colour: Option<[u8; 3]>, music_wheel: bool) -> EffectRun {
    let rgb = colour.map(|[r, g, b]| (r, g, b));
    let rgb = match effect {
        // Pulsate falls back to red inside the frame (`g6_proto::effects::effect_frame`).
        Effect::Pulsate => rgb,
        Effect::Cycle => None,
        Effect::Music if music_wheel => None,
        Effect::Music => rgb,
    };
    EffectRun {
        effect,
        period,
        rgb,
        restore: colour.unwrap_or(RESTORE_DEFAULT),
    }
}

/// The colour put back when no colour was set from this window: the CLI's red at the end of `--lighting-effect`.
pub const RESTORE_DEFAULT: [u8; 3] = [255, 0, 0];

/// [`effect_cmds_in`] with the model's own colour.
#[cfg(test)]
pub fn effect_cmds(m: &mut Model, s: Setting, v: Val) -> Vec<Cmd> {
    let colour = m.colour;
    effect_cmds_in(m, colour, s, v)
}

/// What the Lighting page's effect settings ask the worker for, and the model after them. `colour` is the colour the
/// window shows (a pending pick included), which a new run takes. The window sends these itself (`App::intent`):
/// they never go through the desk or a HID write, and a static colour (or the light going off) ends a running effect
/// before its own write goes.
pub fn effect_cmds_in(m: &mut Model, colour: Option<[u8; 3]>, s: Setting, v: Val) -> Vec<Cmd> {
    use Setting as S;
    match s {
        // The colour (or the light off) is written by the desk right after, so the effect stops first and puts no
        // colour back: it must not paint over what comes.
        S::Colour | S::Lighting if s == S::Colour || v == Val::On(false) => {
            if m.effect.take().is_some() {
                vec![Cmd::StopEffect { restore: false }]
            } else {
                Vec::new()
            }
        }
        // Off stops the effect and puts the colour it started with back, as the CLI does at its end; another choice
        // starts an effect or replaces the one running.
        S::Effect => match effect_at(v) {
            None => {
                if m.effect.take().is_some() {
                    // The worker writes the colour lit: the model says so, as a colour write's read-back would.
                    m.colour = Some(colour.unwrap_or(RESTORE_DEFAULT));
                    m.status.rgb_enabled = Some(true);
                    vec![Cmd::StopEffect { restore: true }]
                } else {
                    Vec::new()
                }
            }
            Some(effect) => {
                // The one already running: as with a segment clicked on its own value, nothing goes.
                if m.effect == Some(effect) {
                    return Vec::new();
                }
                m.effect = Some(effect);
                // Another effect starts on its own default, as the CLI does without --lighting-effect-period.
                m.effect_period = None;
                // The effect lights the LED, so the Lighting switch shows On while it runs.
                m.status.rgb_enabled = Some(true);
                vec![Cmd::Effect(run_in(
                    effect,
                    effect.default_period(),
                    colour,
                    m.music_wheel,
                ))]
            }
        },
        // Faster or slower: Pulsate and Cycle only (Music keeps its own period), and only while one runs. The
        // period halves or doubles, so any value the CLI takes (finite, above 0) can be reached and none is cut
        // off; a step that would leave that range is refused.
        S::EffectPeriod => {
            let (Some(effect @ (Effect::Pulsate | Effect::Cycle)), Val::Int(k)) = (m.effect, v)
            else {
                return Vec::new();
            };
            let now = m.period_of(effect);
            let next = match k {
                0 => now / 2.0,
                1 => now * 2.0,
                _ => return Vec::new(),
            };
            if !crate::prefs::valid_period(next) {
                return Vec::new();
            }
            m.effect_period = Some(next);
            vec![Cmd::Effect(run_in(effect, next, colour, m.music_wheel))]
        }
        // Music's colour source: restarting Music makes the frames follow the new choice at once.
        S::MusicWheel => {
            let Val::On(on) = v else {
                return Vec::new();
            };
            if m.music_wheel == on {
                return Vec::new();
            }
            m.music_wheel = on;
            if m.effect == Some(Effect::Music) {
                vec![Cmd::Effect(run_in(
                    Effect::Music,
                    m.period_of(Effect::Music),
                    colour,
                    on,
                ))]
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

/// Starts again the effect the last run left in the prefs, when the app opens and finds the G6: the model shows it
/// running, in the colour and Music colour source it had, and the worker gets the run, whose colour put back at the
/// end is that colour (the CLI's red only when none was set).
pub fn resume_cmds(m: &mut Model, saved: SavedEffect) -> Vec<Cmd> {
    if m.effect.is_some() || !crate::prefs::valid_period(saved.period) {
        return Vec::new();
    }
    m.effect = Some(saved.effect);
    m.effect_period = Some(saved.period);
    m.colour = saved.colour.or(m.colour);
    m.music_wheel = saved.wheel;
    m.status.rgb_enabled = Some(true);
    vec![Cmd::Effect(run_in(
        saved.effect,
        saved.period,
        m.colour,
        saved.wheel,
    ))]
}

/// What the prefs remember after the user changed `s` to `v` (`m` is the model after `effect_cmds_in`, `colour` the
/// colour the window shows): the running effect after a choice of effect or period, in that colour; Music's colour
/// source along with a remembered effect; nothing after a static colour, Off, or the light switched off, which are
/// what end an effect. Anything else (the volume ring, the light switched on, a read that found the G6 gone) leaves
/// `old` as it was.
pub fn effect_pref_after(
    old: Option<SavedEffect>,
    m: &Model,
    colour: Option<[u8; 3]>,
    s: Setting,
    v: Val,
) -> Option<SavedEffect> {
    match s {
        Setting::Colour => None,
        Setting::Lighting if v == Val::On(false) => None,
        Setting::Effect | Setting::EffectPeriod => m.effect.map(|effect| SavedEffect {
            effect,
            period: m.period_of(effect),
            colour,
            wheel: m.music_wheel,
        }),
        Setting::MusicWheel => old.map(|o| SavedEffect {
            wheel: m.music_wheel,
            ..o
        }),
        _ => old,
    }
}

/// The `g6` arguments that write `v`: what the same change is on the command line.
#[cfg(test)]
pub fn argv(s: Setting, v: Val, m: &Model) -> Result<Vec<String>, String> {
    let own = s
        .flag()
        .ok_or_else(|| format!("{} is set through Windows.", s.label()))?;
    let action = s.action(v, m)?;
    let flag = |f: &str, rest: &[String]| {
        let mut a = vec![f.to_string()];
        a.extend_from_slice(rest);
        a
    };
    Ok(match action {
        A::LightingDisable => vec!["--lighting-disable".into()],
        A::LightingRgb(c) => flag("--lighting-rgb", &c.map(|x| x.to_string())),
        A::EqBand(freq, db) => vec!["--eq-band".into(), freq, db],
        A::EqPreset(id, Some(out)) => {
            vec![
                "--eq-preset".into(),
                id,
                "--eq-preset-output".into(),
                out.name().into(),
            ]
        }
        A::SbxProfile(id, Some(out)) => vec![
            "--sbx-profile".into(),
            id,
            "--sbx-profile-output".into(),
            out.name().into(),
        ],
        A::MicEqPreset(p) => flag(&own, &[p.name().into()]),
        A::VoiceMorphVoice(voice) => flag(&own, &[voice.name().into()]),
        A::SmartVolumeMode(m) => flag(&own, &[m.name().into()]),
        A::DacFilter(f) => flag(&own, &[f.name().into()]),
        A::DecoderMode(d) => flag(&own, &[d.name().into()]),
        A::SetOutput(o) => flag(&own, &[o.name().into()]),
        A::EqPreamp(_) | A::SbxLevel(..) | A::MicBoost(_) | A::NoiseReductionLevel(_) => {
            let n = match v {
                Val::Int(n) => n,
                Val::On(_) => return Err("not a number".into()),
            };
            let text = if s == Setting::EqPreamp {
                tenths_text(n)
            } else {
                n.to_string()
            };
            flag(&own, &[text])
        }
        _ => match v {
            Val::On(b) => flag(&own, &[on_off(b).into()]),
            Val::Int(_) => return Err("not a switch".into()),
        },
    })
}

#[cfg(test)]
pub(crate) mod test_device {
    use super::*;
    use g6_proto::model::Output;
    use g6_proto::plan::Host;
    use g6_proto::wire::{Batch, ProtoError, hex};

    pub struct NoHost;

    impl Host for NoHost {
        fn toggle_target(&mut self) -> Result<Output, ProtoError> {
            Err(ProtoError("no toggle".into()))
        }
        fn current_output(&mut self) -> Output {
            Output::Headphones
        }
    }

    /// The HID reports of a setting, hex without trailing zeros, as `writes.json` keeps them.
    pub fn hex_reports(s: Setting, v: Val, m: &Model) -> Vec<String> {
        let mut out = Vec::new();
        for b in s.action(v, m).unwrap().batches(&mut NoHost).unwrap() {
            let Batch::Hid(rs) = b else {
                panic!("{s:?} is not HID")
            };
            for r in rs {
                out.push(hex(&r).trim_end_matches('0').to_string());
            }
        }
        out
    }
}

/// A key's move of a focused slider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nudge {
    Down,
    Up,
    PageDown,
    PageUp,
    Min,
    Max,
}

#[cfg(test)]
mod tests {
    use super::test_device::hex_reports;
    use super::*;
    use crate::sample::Sample;
    use std::collections::HashSet;

    fn writes() -> serde_json::Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/vectors/writes.json");
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    /// Every value a control of the setting can ask for: both ways of a switch, each step of a slider, every
    /// segment and every choice of a dropdown (for the colour: colours, which `writes.json` has cases for).
    fn values(s: Setting) -> Vec<Val> {
        if s == Setting::Colour {
            return [
                [0, 0, 0],
                [12, 34, 56],
                [17, 34, 51],
                [255, 0, 0],
                [255, 255, 255],
            ]
            .map(rgb_val)
            .to_vec();
        }
        let mut m = Sample::Busy.model();
        m.colour = Some([255, 0, 0]);
        let mut v: Vec<Val> = if let Some((lo, hi, step)) = s.range_in(&m) {
            let n = ((hi - lo) / step).round() as i32;
            (0..=n).map(|k| s.val_of(lo + step * k as f32)).collect()
        } else if !s.options().is_empty() {
            s.options().into_iter().map(|(_, v)| v).collect()
        } else if matches!(
            s,
            Setting::SmartMode | Setting::Output | Setting::DecoderMode | Setting::MicBoost
        ) {
            (0..4).filter_map(|k| s.seg_val(k)).collect()
        } else {
            vec![Val::On(true), Val::On(false)]
        };
        v.retain(|x| s.target(*x, &m).is_ok());
        v
    }

    #[test]
    fn every_hid_setting_has_its_own_flag() {
        let all = Setting::all();
        let hid: Vec<Setting> = all.iter().copied().filter(|s| !s.is_mixer()).collect();
        let flags: HashSet<String> = hid.iter().filter_map(|s| s.flag()).collect();
        assert_eq!(flags.len(), hid.len());
        for s in hid {
            assert!(s.flag().unwrap().starts_with("--"), "{s:?}");
        }
        // The Windows mixer settings have no command line flag.
        assert!(
            all.iter()
                .filter(|s| s.is_mixer())
                .all(|s| s.flag().is_none())
        );
    }

    /// Each `writes.json` case that one setting stands for is sent byte for byte the same.
    #[test]
    fn the_reports_are_the_ones_the_cli_sends() {
        let mut m = Sample::Busy.model();
        m.colour = Some([255, 0, 0]);
        let cases = writes();
        let cases = cases["cases"].as_array().unwrap();
        let mut matched = 0;
        let mut missing = std::collections::BTreeSet::new();
        for out in [0, 1] {
            Setting::Output.put(Val::Int(out), &mut m);
            for s in Setting::all() {
                for v in values(s) {
                    let Ok(args) = argv(s, v, &m) else {
                        continue;
                    };
                    let Some(case) = cases.iter().find(|c| {
                        c["argv"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|a| a.as_str().unwrap())
                            .eq(args.iter().map(String::as_str))
                    }) else {
                        // a slider's values are sampled in writes.json, not listed in full; every switch and
                        // choice must have its case
                        if s.range_in(&m).is_none() {
                            missing.insert(args.join(" "));
                        }
                        continue;
                    };
                    let want: Vec<String> = case["hid"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|h| h.as_str().unwrap().trim_end_matches('0').to_string())
                        .collect();
                    assert_eq!(hex_reports(s, v, &m), want, "{args:?}");
                    matched += 1;
                }
            }
        }
        // Every HID case but --toggle-output and the combined Scout Mode case.
        assert!(matched >= 155, "{matched} cases matched");
        // Switches and choices the window writes that writes.json has no case for, each with its reason:
        // - Smart Volume Normal: the CLI's choices are frozen at {Night|Loud} (tests/snapshots/flags.txt), so there is
        //   no command line for it; its bytes are pinned by g6_proto::commands' smart_volume_modes_as_captured.
        let expected: std::collections::BTreeSet<String> =
            ["--sbx-smart-volume-special-value Normal".to_string()].into();
        assert_eq!(missing, expected);
    }

    #[test]
    fn voices_are_offered_in_sbc_s_order_and_written_by_their_cli_names() {
        let m = Sample::Busy.model();
        let s = Setting::VoiceMorphVoice;
        let labels: Vec<String> = s.options().into_iter().map(|(l, _)| l).collect();
        assert_eq!(
            labels,
            [
                "Neutral",
                "Male",
                "Female",
                "Kid",
                "Elderly",
                "Deep Voice",
                "From Up North",
                "Unstable",
                "Emo",
                "Elf",
                "Dwarf",
                "Demon",
                "Infiltrator",
                "Brute",
                "Orc",
                "Marine",
                "Chipmunk",
                "Robot",
            ]
        );
        assert_eq!(
            argv(s, Val::Int(6), &m).unwrap(),
            ["--recording-voice-morph-voice", "FROM_UP_NORTH"]
        );
        assert_eq!(
            argv(Setting::VoiceMorph, Val::On(true), &m).unwrap(),
            ["--recording-voice-morph", "Enabled"]
        );
        // The busy sample has Deep Voice; values that are no voice show as Custom and select nothing.
        assert_eq!(s.current(&m), Some(Val::Int(5)));
        let mut c = m.clone();
        c.status.voice_morph_voice = Some("CUSTOM".into());
        assert_eq!(s.current(&c), None);
        assert_eq!(
            facts::voice_morph_label(&c.status).as_deref(),
            Some("Custom")
        );
    }

    #[test]
    fn a_shown_value_reads_back_as_itself() {
        for s in Setting::all() {
            for v in values(s) {
                let mut m = Sample::Busy.model();
                m.colour = Some([255, 0, 0]);
                s.put(v, &mut m);
                if s == Setting::EqPreset || s == Setting::SbxProfile {
                    assert_eq!(s.confirmed(v, &m), Some(true), "{s:?} {v:?}");
                } else if !s.unreadable() {
                    assert_eq!(s.current(&m), Some(v), "{s:?} {v:?}");
                }
            }
        }
    }

    #[test]
    fn a_monitoring_level_is_clamped_to_its_part_s_range() {
        let m = Sample::Busy.model();
        let s = Setting::MonitoringLevel(0);
        let range = m.mixer.as_ref().unwrap().monitoring[0].db_range.unwrap();
        let too_low = Val::Int((range.min_db * 10.0) as i64 - 100);
        let too_high = Val::Int((range.max_db * 10.0) as i64 + 100);
        for (v, want) in [(too_low, range.min_db), (too_high, range.max_db)] {
            let Target::Os(OsWrite::MonitoringLevel { db, .. }) = s.target(v, &m).unwrap() else {
                panic!("not an OS level write")
            };
            assert!((db - want).abs() < 1e-9, "{db} {want}");
        }
        // A model with no Windows range has no write and no slider.
        let mut m = Sample::Busy.model();
        m.mixer = None;
        assert!(s.target(Val::Int(-60), &m).is_err());
        assert_eq!(s.range_in(&m), None);
    }

    #[test]
    fn normal_and_spdif_direct_show_their_side_effects_at_once() {
        let mut m = Sample::Live.model();
        Setting::SmartMode.put(Val::Int(0), &mut m);
        let sv = m.status.sbx_control(SbxControl::SmartVolume).unwrap();
        assert_eq!(sv.level, Some(50));
        m.status.direct_mode = Some(true);
        Setting::SpdifDirect.put(Val::On(true), &mut m);
        assert_eq!(m.status.direct_mode, Some(false));
        assert_eq!(m.status.spdif_direct, Some(true));
    }

    #[test]
    fn smart_volume_normal_is_written_and_the_colour_is_needed_to_light_up() {
        let m = Sample::Live.model();
        assert_eq!(Setting::SmartMode.seg_val(0), Some(Val::Int(0)));
        assert_eq!(
            Setting::SmartMode.action(Val::Int(0), &m),
            Ok(A::SmartVolumeMode(SmartVolumeMode::Normal))
        );
        assert!(Setting::Lighting.action(Val::On(true), &m).is_err());
        assert!(Setting::Lighting.action(Val::On(false), &m).is_ok());
        assert_eq!(Setting::EffectLevel(0).text(Val::Int(62)), "62 %");
        assert_eq!(Setting::EffectLevel(0).label(), "SBX Surround");
        assert_eq!(Setting::EqBand(5).text(Val::Int(25)), "+2.5 dB");
    }

    /// The run for each effect: its own period, the window's colour where the effect takes one, and red when nothing
    /// is known, as the CLI's defaults are.
    #[test]
    fn an_effect_runs_for_its_own_period_in_the_window_s_colour() {
        let mut m = Sample::Busy.model();
        m.effect = None;
        m.colour = Some([12, 34, 56]);
        for (effect, period, rgb) in [
            (Effect::Pulsate, 2.0, Some((12, 34, 56))),
            (Effect::Cycle, 6.0, None),
        ] {
            assert_eq!(
                effect_run(effect, &m),
                EffectRun {
                    effect,
                    period,
                    rgb,
                    restore: [12, 34, 56],
                },
                "{effect:?}"
            );
        }
        // Music cycles the wheel while its switch is on, and keeps the colour with it off.
        assert!(m.music_wheel);
        assert_eq!(effect_run(Effect::Music, &m).rgb, None);
        assert_eq!(effect_run(Effect::Music, &m).period, 12.0);
        m.music_wheel = false;
        assert_eq!(effect_run(Effect::Music, &m).rgb, Some((12, 34, 56)));
        // No colour set from here: pulsate falls back to red inside the frame, and the colour put back is the CLI's
        // red, not a guess at the G6's.
        m.colour = None;
        assert_eq!(effect_run(Effect::Pulsate, &m).rgb, None);
        for effect in Effect::ALL {
            assert_eq!(effect_run(effect, &m).restore, [255, 0, 0], "{effect:?}");
        }
    }

    /// Choosing an effect is one command to the worker's stream and nothing to HID; choosing the one already running,
    /// or Off when none runs, sends nothing at all.
    #[test]
    fn choosing_an_effect_streams_one_run_and_sends_no_hid_write() {
        let mut m = Sample::Busy.model();
        m.effect = None;
        m.colour = Some([1, 2, 3]);
        for (k, effect) in [(1, Effect::Pulsate), (2, Effect::Cycle), (3, Effect::Music)] {
            let cmds = effect_cmds(&mut m, Setting::Effect, Val::Int(k));
            assert_eq!(cmds, [Cmd::Effect(effect_run(effect, &m))]);
            assert!(cmds.iter().all(|c| !matches!(c, Cmd::Write(_))));
            assert_eq!(m.effect, Some(effect));
            assert_eq!(Setting::Effect.current(&m), Some(Val::Int(k)));
        }
        // The effect already running: the segment is on it, and nothing goes.
        assert!(effect_cmds(&mut m, Setting::Effect, Val::Int(3)).is_empty());
        // Off stops it, putting the run's colour back as the CLI does, and says nothing the second time.
        assert_eq!(
            effect_cmds(&mut m, Setting::Effect, Val::Int(0)),
            [Cmd::StopEffect { restore: true }]
        );
        assert_eq!(m.effect, None);
        assert!(effect_cmds(&mut m, Setting::Effect, Val::Int(0)).is_empty());
        assert_eq!(Setting::Effect.current(&m), Some(Val::Int(0)));
    }

    #[test]
    fn starting_an_effect_with_the_light_off_shows_the_light_on() {
        let mut m = Sample::Busy.model();
        m.effect = None;
        m.status.rgb_enabled = Some(false);
        effect_cmds(&mut m, Setting::Effect, Val::Int(1));
        assert_eq!(Setting::Lighting.current(&m), Some(Val::On(true)));
    }

    #[test]
    fn a_mixer_write_is_confirmed_within_what_windows_quantises() {
        let m = Sample::Busy.model();
        let mut m = m;
        m.mixer.as_mut().unwrap().master.volume = Some(36);
        assert_eq!(
            Setting::MasterVolume.confirmed(Val::Int(37), &m),
            Some(true)
        );
        assert_eq!(
            Setting::MasterVolume.confirmed(Val::Int(40), &m),
            Some(false)
        );
        let s = Setting::MonitoringLevel(0);
        let step = m.mixer.as_ref().unwrap().monitoring[0]
            .db_range
            .unwrap()
            .step_db;
        let half = (step * 10.0 / 2.0).ceil() as i64;
        m.mixer.as_mut().unwrap().monitoring[0].db = Some(-30.0);
        assert_eq!(s.confirmed(Val::Int(-300 + half), &m), Some(true));
        assert_eq!(s.confirmed(Val::Int(-300 + half + 5), &m), Some(false));
    }

    /// A static colour, or the light going off, ends a running effect before the desk's own write, and puts no colour
    /// back; turning the light on leaves the effect alone.
    #[test]
    fn a_static_colour_ends_the_effect_before_its_own_write() {
        let mut m = Sample::Busy.model();
        assert_eq!(m.effect, Some(Effect::Music));
        assert_eq!(
            effect_cmds(&mut m, Setting::Colour, rgb_val([1, 2, 3])),
            [Cmd::StopEffect { restore: false }]
        );
        assert_eq!(m.effect, None);
        // Nothing runs: a colour has nothing to stop.
        assert!(effect_cmds(&mut m, Setting::Colour, rgb_val([1, 2, 3])).is_empty());
        m.effect = Some(Effect::Pulsate);
        assert!(effect_cmds(&mut m, Setting::Lighting, Val::On(true)).is_empty());
        assert_eq!(m.effect, Some(Effect::Pulsate));
        assert_eq!(
            effect_cmds(&mut m, Setting::Lighting, Val::On(false)),
            [Cmd::StopEffect { restore: false }]
        );
        assert_eq!(m.effect, None);
    }

    /// A new run takes the colour the window shows, a pick still pending included, not the model's older one; and Off
    /// leaves the model with the colour the worker puts back, lit, as a colour write's read-back would.
    #[test]
    fn a_run_takes_the_shown_colour_and_off_leaves_the_put_back_colour_lit() {
        let mut m = Sample::Busy.model();
        m.effect = None;
        m.colour = Some([1, 2, 3]);
        let cmds = effect_cmds_in(&mut m, Some([4, 5, 6]), Setting::Effect, Val::Int(1));
        let Cmd::Effect(run) = cmds[0] else {
            panic!("{cmds:?}")
        };
        assert_eq!((run.rgb, run.restore), (Some((4, 5, 6)), [4, 5, 6]));
        // Nothing set from here and the light off: Off puts the CLI's red back, and the model says so.
        m.colour = None;
        m.status.rgb_enabled = Some(false);
        assert_eq!(
            effect_cmds_in(&mut m, None, Setting::Effect, Val::Int(0)),
            [Cmd::StopEffect { restore: true }]
        );
        assert_eq!(m.colour, Some(RESTORE_DEFAULT));
        assert_eq!(m.status.rgb_enabled, Some(true));
    }

    /// Music's switch restarts Music in the new colour source, is kept for a later Music, and neither effect setting
    /// has a single write of its own.
    #[test]
    fn music_s_colour_switch_restarts_music_and_waits_for_it() {
        let mut m = Sample::Busy.model();
        m.colour = Some([9, 8, 7]);
        assert_eq!(m.effect, Some(Effect::Music));
        assert!(m.music_wheel);
        assert_eq!(
            effect_cmds(&mut m, Setting::MusicWheel, Val::On(false)),
            [Cmd::Effect(effect_run(Effect::Music, &m))]
        );
        assert!(!m.music_wheel);
        assert_eq!(effect_run(Effect::Music, &m).rgb, Some((9, 8, 7)));
        // The same choice again sends nothing.
        assert!(effect_cmds(&mut m, Setting::MusicWheel, Val::On(false)).is_empty());
        // Another effect runs: the choice is kept, but nothing starts or restarts.
        m.effect = Some(Effect::Cycle);
        assert!(effect_cmds(&mut m, Setting::MusicWheel, Val::On(true)).is_empty());
        assert!(m.music_wheel);
        assert_eq!(Setting::MusicWheel.current(&m), Some(Val::On(true)));
        for s in [Setting::Effect, Setting::MusicWheel] {
            assert!(s.action(Val::Int(1), &m).is_err(), "{s:?}");
            assert!(s.target(Val::Int(1), &m).is_err(), "{s:?}");
            assert!(s.flag().is_some(), "{s:?}");
            assert!(!s.label().is_empty(), "{s:?}");
        }
        assert_eq!(Setting::Effect.text(Val::Int(2)), "Cycle");
        assert_eq!(Setting::Effect.text(Val::Int(0)), "Off");
    }

    /// Item 1: Faster halves and Slower doubles the period of Pulsate and Cycle, from the CLI's own default, and the
    /// run goes to the worker with it. Music, and no effect at all, take no period.
    #[test]
    fn faster_and_slower_halve_and_double_the_period_from_the_cli_s_default() {
        let mut m = Sample::Busy.model();
        m.effect = None;
        m.colour = Some([1, 2, 3]);
        for (k, effect, default) in [(1, Effect::Pulsate, 2.0), (2, Effect::Cycle, 6.0)] {
            effect_cmds(&mut m, Setting::Effect, Val::Int(k));
            assert_eq!(m.period_of(effect), default);
            let cmds = effect_cmds(&mut m, Setting::EffectPeriod, Val::Int(0));
            assert_eq!(cmds.len(), 1);
            let Cmd::Effect(run) = cmds[0] else {
                panic!("not a run")
            };
            assert_eq!((run.effect, run.period), (effect, default / 2.0));
            assert_eq!(m.effect_period, Some(default / 2.0));
            for want in [default, default * 2.0, default * 4.0] {
                let Cmd::Effect(run) = effect_cmds(&mut m, Setting::EffectPeriod, Val::Int(1))[0]
                else {
                    panic!("not a run")
                };
                assert_eq!(run.period, want);
            }
            // A different effect starts on its own default again.
            effect_cmds(
                &mut m,
                Setting::Effect,
                Val::Int(if k == 1 { 2 } else { 1 }),
            );
            assert_eq!(m.effect_period, None);
        }
        // Music keeps 12 s, and with nothing running there is nothing to change.
        effect_cmds(&mut m, Setting::Effect, Val::Int(3));
        assert!(effect_cmds(&mut m, Setting::EffectPeriod, Val::Int(0)).is_empty());
        assert_eq!(m.period_of(Effect::Music), 12.0);
        m.effect = None;
        assert!(effect_cmds(&mut m, Setting::EffectPeriod, Val::Int(1)).is_empty());
        // The range is the CLI's: finite and above 0. A step out of it is refused and nothing moves.
        m.effect = Some(Effect::Cycle);
        m.effect_period = Some(f64::MAX);
        assert!(effect_cmds(&mut m, Setting::EffectPeriod, Val::Int(1)).is_empty());
        assert_eq!(m.effect_period, Some(f64::MAX));
        m.effect_period = Some(f64::from_bits(1));
        assert!(effect_cmds(&mut m, Setting::EffectPeriod, Val::Int(0)).is_empty());
        assert_eq!(
            Setting::EffectPeriod.flag().unwrap(),
            "--lighting-effect-period"
        );
    }

    /// Item 2: only a static colour, Off (and the light switched off, as before) end an effect. The volume ring,
    /// the light switched on, the period, Music's colour source and a click on the same effect leave it running.
    #[test]
    fn only_a_static_colour_and_off_stop_an_effect() {
        let stops = |m: &Model| m.effect.is_none();
        for (s, v, ends) in [
            (Setting::VolumeRing, Val::On(true), false),
            (Setting::VolumeRing, Val::On(false), false),
            (Setting::Lighting, Val::On(true), false),
            (Setting::EffectPeriod, Val::Int(0), false),
            (Setting::MusicWheel, Val::On(false), false),
            (Setting::Effect, Val::Int(1), false),
            (Setting::Colour, rgb_val([4, 5, 6]), true),
            (Setting::Effect, Val::Int(0), true),
            (Setting::Lighting, Val::On(false), true),
        ] {
            let mut m = Sample::Busy.model();
            m.effect = Some(Effect::Pulsate);
            m.colour = Some([1, 2, 3]);
            let cmds = effect_cmds(&mut m, s, v);
            assert_eq!(stops(&m), ends, "{s:?} {v:?}");
            let stop = cmds.iter().any(|c| matches!(c, Cmd::StopEffect { .. }));
            assert_eq!(stop, ends, "{s:?} {v:?}");
        }
        // Other settings never touch the effect.
        for s in Setting::all() {
            if matches!(s, Setting::Colour | Setting::Lighting | Setting::Effect) {
                continue;
            }
            let mut m = Sample::Busy.model();
            m.effect = Some(Effect::Cycle);
            effect_cmds(&mut m, s, Val::On(true));
            assert_eq!(m.effect, Some(Effect::Cycle), "{s:?}");
        }
    }

    /// Item 3: what the prefs remember. A choice or period change keeps the running effect with the colour the window
    /// shows and Music's colour source; a static colour, Off and the light off clear it; the ring, the light on and
    /// a read that found the G6 gone leave it as it was.
    #[test]
    fn the_prefs_remember_the_running_effect_until_a_colour_or_off() {
        let mut m = Sample::Busy.model();
        m.effect = None;
        m.colour = Some([1, 2, 3]);
        let mut pref = None;
        let act = |m: &mut Model, pref: &mut Option<SavedEffect>, s, v| {
            let colour = m.colour;
            effect_cmds(m, s, v);
            *pref = effect_pref_after(*pref, m, colour, s, v);
        };
        let saved = |effect, period, colour, wheel| {
            Some(SavedEffect {
                effect,
                period,
                colour,
                wheel,
            })
        };
        act(&mut m, &mut pref, Setting::Effect, Val::Int(1));
        assert_eq!(pref, saved(Effect::Pulsate, 2.0, Some([1, 2, 3]), true));
        act(&mut m, &mut pref, Setting::EffectPeriod, Val::Int(0));
        assert_eq!(pref, saved(Effect::Pulsate, 1.0, Some([1, 2, 3]), true));
        act(&mut m, &mut pref, Setting::VolumeRing, Val::On(false));
        act(&mut m, &mut pref, Setting::Lighting, Val::On(true));
        assert_eq!(pref, saved(Effect::Pulsate, 1.0, Some([1, 2, 3]), true));
        // Music's colour source goes along with a remembered effect.
        act(&mut m, &mut pref, Setting::MusicWheel, Val::On(false));
        assert_eq!(pref, saved(Effect::Pulsate, 1.0, Some([1, 2, 3]), false));
        act(&mut m, &mut pref, Setting::Effect, Val::Int(2));
        assert_eq!(pref, saved(Effect::Cycle, 6.0, Some([1, 2, 3]), false));
        act(&mut m, &mut pref, Setting::Effect, Val::Int(0));
        assert_eq!(pref, None);
        // No remembered effect: the colour source alone remembers nothing.
        act(&mut m, &mut pref, Setting::MusicWheel, Val::On(true));
        assert_eq!(pref, None);
        act(&mut m, &mut pref, Setting::Effect, Val::Int(3));
        assert_eq!(pref, saved(Effect::Music, 12.0, Some([1, 2, 3]), true));
        act(&mut m, &mut pref, Setting::Colour, rgb_val([1, 2, 3]));
        assert_eq!(pref, None);
        act(&mut m, &mut pref, Setting::Effect, Val::Int(1));
        act(&mut m, &mut pref, Setting::Lighting, Val::On(false));
        assert_eq!(pref, None);
        // With no colour set the effect is saved without one.
        let mut m = Sample::Busy.model();
        m.effect = None;
        m.colour = None;
        act(&mut m, &mut pref, Setting::Effect, Val::Int(1));
        assert_eq!(pref, saved(Effect::Pulsate, 2.0, None, true));
        // An unplug takes the effect out of the model (App does that in `effect_after_read`), not out of the prefs:
        // no setting is changed, so nothing is asked.
        m.effect = None;
        assert_eq!(
            effect_pref_after(pref, &m, None, Setting::VolumeRing, Val::On(true)),
            pref
        );
    }

    /// Item 3: opening on a G6 starts the remembered effect with its kind, period, colour and Music colour source, and
    /// the colour put back at the end is that colour, not red; a model that already runs one, or a period the CLI
    /// would refuse, starts nothing.
    #[test]
    fn a_remembered_effect_starts_again_with_its_period_and_colours() {
        let mut m = Sample::Live.model();
        assert_eq!(m.effect, None);
        m.status.rgb_enabled = Some(true);
        let saved = SavedEffect {
            effect: Effect::Pulsate,
            period: 0.5,
            colour: Some([12, 34, 56]),
            wheel: false,
        };
        assert_eq!(
            resume_cmds(&mut m, saved),
            [Cmd::Effect(EffectRun {
                effect: Effect::Pulsate,
                period: 0.5,
                rgb: Some((12, 34, 56)),
                restore: [12, 34, 56],
            })]
        );
        assert_eq!(m.effect, Some(Effect::Pulsate));
        assert_eq!(m.period_of(Effect::Pulsate), 0.5);
        assert_eq!(m.colour, Some([12, 34, 56]));
        assert!(!m.music_wheel);
        // Music with its colour source off keeps the colour; on, it cycles the wheel and still puts the colour back.
        for (wheel, rgb) in [(false, Some((7, 8, 9))), (true, None)] {
            let mut m = Sample::Live.model();
            let music = SavedEffect {
                effect: Effect::Music,
                period: 12.0,
                colour: Some([7, 8, 9]),
                wheel,
            };
            assert_eq!(
                resume_cmds(&mut m, music),
                [Cmd::Effect(EffectRun {
                    effect: Effect::Music,
                    period: 12.0,
                    rgb,
                    restore: [7, 8, 9],
                })]
            );
        }
        // No colour was set: the CLI's red, as for a first choice.
        let mut m = Sample::Live.model();
        let plain = SavedEffect {
            colour: None,
            ..saved
        };
        let Cmd::Effect(run) = resume_cmds(&mut m, plain)[0] else {
            panic!("not a run")
        };
        assert_eq!((run.rgb, run.restore), (None, RESTORE_DEFAULT));
        assert!(resume_cmds(&mut m, saved).is_empty());
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let mut m = Sample::Live.model();
            let s = SavedEffect {
                period: bad,
                ..saved
            };
            assert!(resume_cmds(&mut m, s).is_empty(), "{bad}");
            assert_eq!(m.effect, None);
        }
    }

    /// A key's move: one step, a page of a tenth of the travel, the ends; clamped, and nothing at an end.
    #[test]
    fn keys_nudge_a_slider_by_steps_pages_and_ends() {
        use Nudge as N;
        let m = Sample::Busy.model();
        let lvl = Setting::EffectLevel(0);
        let at = |s: Setting, n: i64, by| s.nudged(&m, Val::Int(n), by);
        assert_eq!(at(lvl, 50, N::Up), Some(Val::Int(51)));
        assert_eq!(at(lvl, 50, N::Down), Some(Val::Int(49)));
        assert_eq!(at(lvl, 50, N::PageUp), Some(Val::Int(60)));
        assert_eq!(at(lvl, 50, N::PageDown), Some(Val::Int(40)));
        assert_eq!(at(lvl, 50, N::Min), Some(Val::Int(0)));
        assert_eq!(at(lvl, 50, N::Max), Some(Val::Int(100)));
        // Clamped to the range, and no write where nothing moves.
        assert_eq!(at(lvl, 95, N::PageUp), Some(Val::Int(100)));
        assert_eq!(at(lvl, 4, N::PageDown), Some(Val::Int(0)));
        assert_eq!(at(lvl, 100, N::Up), None);
        assert_eq!(at(lvl, 100, N::Max), None);
        assert_eq!(at(lvl, 0, N::Down), None);
        assert_eq!(at(lvl, 0, N::Min), None);
        // A coarse slider keeps its own step (noise reduction moves by 20), and a page is never less than a step.
        let nr = Setting::NoiseReduction;
        assert_eq!(at(nr, 40, N::Up), Some(Val::Int(60)));
        assert_eq!(at(nr, 40, N::PageDown), Some(Val::Int(20)));
        // The EQ is in tenths of a dB: half a dB a step, the ends are the EQ's.
        let band = Setting::EqBand(3);
        assert_eq!(at(band, 0, N::Up), Some(Val::Int(5)));
        assert_eq!(at(band, 0, N::Down), Some(Val::Int(-5)));
        let (lo, hi, _) = band.range().unwrap();
        assert_eq!(at(band, 0, N::Max), Some(band.val_of(hi)));
        assert_eq!(at(band, 0, N::Min), Some(band.val_of(lo)));
        assert_eq!(band.nudged(&m, band.val_of(hi), N::Up), None);
        // A monitoring level with a step finer than a tenth still moves by a tenth.
        let mut fine = Sample::Busy.model();
        if let Some(r) = fine
            .mixer
            .as_mut()
            .and_then(|x| x.monitoring.get_mut(0))
            .and_then(|x| x.db_range.as_mut())
        {
            r.step_db = 0.01;
            assert_eq!(
                Setting::MonitoringLevel(0).nudged(&fine, Val::Int(-100), N::Up),
                Some(Val::Int(-99))
            );
        }
        // A setting with no slider has no nudge.
        assert_eq!(Setting::Colour.nudged(&m, Val::Int(0), N::Up), None);
    }
}
