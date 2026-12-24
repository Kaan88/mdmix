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

use crate::os::Os;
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

    /// Whether Undo may re-send the value from before as a single write.
    pub fn undoable(self) -> bool {
        !matches!(
            self,
            Setting::Output
                | Setting::DirectMode
                | Setting::EqPreset
                | Setting::SbxProfile
                | Setting::SmartMode
                | Setting::DefaultDevice(_)
                | Setting::DefaultComm(_)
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

    /// Whether this is about recording from the G6's inputs, which it doesn't do in Direct mode. Monitoring isn't:
    /// whether Direct mode stops it too has not been tried.
    pub fn records(self) -> bool {
        use Setting as S;
        match self {
            S::MicBoost
            | S::NoiseReductionSwitch
            | S::NoiseReduction
            | S::Aec
            | S::MicSmartVolume
            | S::MicEq
            | S::MicEqPreset
            | S::VoiceMorph
            | S::VoiceMorphVoice
            | S::RecordingVolume(_)
            | S::RecordingMute(_)
            | S::RecordingQuality(_) => true,
            // Endpoint 0 is the playback one.
            S::Balance(i) | S::DefaultDevice(i) | S::DefaultComm(i) => i > 0,
            _ => false,
        }
    }

    /// Whether the segments of this setting are steps to take (Faster, Slower) rather than values it can be at.
    pub fn is_step(self) -> bool {
        self == Setting::EffectPeriod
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
            Setting::SmartMode => facts::SMART_MODES
                .iter()
                .enumerate()
                .map(|(i, m)| (m.to_string(), Val::Int(i as i64)))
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
                let (fc, _) = self.formats(m.mixer.as_ref()).ok_or(Os::says(
                    "Windows gave no formats for this endpoint.",
                    "macOS gave no formats for the G6.",
                    "The system gave no formats for this endpoint.",
                ))?;
                // The container and speaker mask are the ones the endpoint took this choice in.
                let format = *fc
                    .supported
                    .iter()
                    .find(|f| format_val(f) == v)
                    .ok_or_else(|| {
                        format!(
                            "{} doesn't list {} for this endpoint.",
                            Os::HERE.name,
                            self.text(v)
                        )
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

/// Whether the mixer reads back `have` for the asked `want`. The system quantises: a volume of 37% can read 36% on
/// Windows, a Linux capture volume moves in 1 dB steps (98% can read 100%), and a monitoring level snaps to its dB
/// step, so half a step off (at least one percent, or one tenth of a dB) still counts as taken.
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
        Setting::MasterVolume => m
            .mixer
            .as_ref()
            .and_then(|mx| mx.master.slack)
            .map_or(1, i64::from),
        Setting::RecordingVolume(i) => m
            .mixer
            .as_ref()
            .and_then(|mx| mx.recording.get(usize::from(i)))
            .and_then(|st| st.slack)
            .map_or(1, i64::from),
        _ => 1,
    };
    (h - w).abs() <= tol
}

/// The writes that apply a saved lighting profile, in order: the light (off, or on in its colour), the effect and
/// the volume ring. The effect starts at the profile's saved period ([`effect_cmds_at`]; the window applies it). Without a
/// playback meter (`meter` false, macOS) Music has nothing to follow, so a profile's Music applies as Off: the colour
/// stays lit rather than going dark.
pub fn lighting_profile_intents(
    p: &g6_device::lighting_store::LightingProfile,
    meter: bool,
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
        let effect = p
            .effect
            .as_deref()
            .and_then(|e| Effect::from_name(e).ok())
            .filter(|e| meter || *e != Effect::Music);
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
            // Another effect starts on its own default, as the CLI does without --lighting-effect-period.
            Some(effect) => start_effect(m, colour, effect, None),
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

/// Starts `effect` at `period` (its own default when `None`), or replaces the run going. The one already running at
/// that period starts nothing, as a segment clicked on its own value writes nothing.
fn start_effect(
    m: &mut Model,
    colour: Option<[u8; 3]>,
    effect: Effect,
    period: Option<f64>,
) -> Vec<Cmd> {
    let at = period.unwrap_or_else(|| effect.default_period());
    if m.effect == Some(effect) && (period.is_none() || m.period_of(effect) == at) {
        return Vec::new();
    }
    m.effect = Some(effect);
    m.effect_period = period;
    // The effect lights the LED, so the Lighting switch shows On while it runs.
    m.status.rgb_enabled = Some(true);
    vec![Cmd::Effect(run_in(effect, at, colour, m.music_wheel))]
}

/// [`effect_cmds_in`] for a choice of effect `v` that starts at `period`, as a saved lighting profile's effect does;
/// a period the CLI wouldn't take (or none) starts the effect on its own default.
pub fn effect_cmds_at(
    m: &mut Model,
    colour: Option<[u8; 3]>,
    v: Val,
    period: Option<f64>,
) -> Vec<Cmd> {
    // No period (a profile saved at the default speed, or by an older version) is the default: the same effect
    // running at another speed starts again at it.
    match effect_at(v) {
        Some(effect) => {
            let p = period.filter(|p| crate::prefs::valid_period(*p));
            let cmds = start_effect(
                m,
                colour,
                effect,
                Some(p.unwrap_or(effect.default_period())),
            );
            if p.is_none() {
                m.effect_period = None;
            }
            cmds
        }
        None => effect_cmds_in(m, colour, Setting::Effect, v),
    }
}

/// Starts again the effect the last run left in the prefs, when the app opens and finds the G6: the model shows it
/// running, in the colour and Music colour source it had, and the worker gets the run, whose colour put back at the
/// end is that colour (the CLI's red only when none was set).
pub fn resume_cmds(m: &mut Model, saved: SavedEffect) -> Vec<Cmd> {
    // Music isn't started where there is no meter for it to follow.
    if m.effect.is_some()
        || !crate::prefs::valid_period(saved.period)
        || (saved.effect == Effect::Music && !m.os.meter)
    {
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

/// The two buttons of the Profiles page and of the settings dialog's Profiles page. Neither is a G6 setting: each is
/// the command line's option of the same name, with the same file format and checks (`g6_cli::profile`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProfileFile {
    /// Save the settings the G6 reports to a file: `g6 --profile-save FILE`.
    Save,
    /// Check a file's settings, then write them: `g6 --profile-load FILE`.
    Load,
}

impl ProfileFile {
    pub const ALL: [ProfileFile; 2] = [ProfileFile::Save, ProfileFile::Load];

    /// The command line's option.
    #[cfg(test)]
    pub fn flag(self) -> &'static str {
        match self {
            ProfileFile::Save => "--profile-save",
            ProfileFile::Load => "--profile-load",
        }
    }

    /// The button's label.
    pub fn label(self) -> &'static str {
        match self {
            ProfileFile::Save => "Save…",
            ProfileFile::Load => "Load…",
        }
    }
}

/// The setting and value the window writes `a` with: [`Setting::action`] the other way round, for the actions a
/// settings profile holds (and the colour). `None` for an action no setting of the window stands for.
pub fn setting_of(a: &Action) -> Option<(Setting, Val)> {
    use Setting as S;
    let index = |names: &[&str], name: &str| names.iter().position(|n| *n == name);
    let int = |i: usize| Val::Int(i as i64);
    Some(match a {
        A::DirectMode(b) => (S::DirectMode, Val::On(*b)),
        A::SpdifOutDirectMode(b) => (S::SpdifDirect, Val::On(*b)),
        A::DacFilter(f) => (
            S::DacFilter,
            int(DacFilter::ALL.iter().position(|x| x == f)?),
        ),
        A::LineOutHeadphoneVirtualization(b) => (S::LineOutVirt, Val::On(*b)),
        A::DecoderMode(d) => (S::DecoderMode, int(index(&facts::DECODER_MODES, d.name())?)),
        A::ModeSwitch(ModeSwitch::Sbx, b) => (S::Sbx, Val::On(*b)),
        A::ModeSwitch(ModeSwitch::ScoutMode, b) => (S::ScoutMode, Val::On(*b)),
        A::SbxSwitch(c, b) => (S::EffectOn(c.index() as u8), Val::On(*b)),
        A::SbxLevel(c, n) => (S::EffectLevel(c.index() as u8), Val::Int(*n)),
        A::SmartVolumeMode(m) => (S::SmartMode, int(index(&facts::SMART_MODES, m.name())?)),
        A::Eq(b) => (S::Eq, Val::On(*b)),
        A::EqPreamp(db) => (S::EqPreamp, Val::Int(tenths(*db))),
        A::EqBand(label, db) => (
            S::EqBand(
                EQ_BAND_LABELS
                    .iter()
                    .position(|l| l.eq_ignore_ascii_case(label))? as u8,
            ),
            Val::Int(tenths(g6_proto::numtext::parse_float(db)?)),
        ),
        A::MicBoost(db) => (S::MicBoost, Val::Int(*db)),
        A::NoiseReduction(b) => (S::NoiseReductionSwitch, Val::On(*b)),
        A::NoiseReductionLevel(n) => (S::NoiseReduction, Val::Int(*n)),
        A::Aec(b) => (S::Aec, Val::On(*b)),
        A::MicSmartVolume(b) => (S::MicSmartVolume, Val::On(*b)),
        A::MicEq(b) => (S::MicEq, Val::On(*b)),
        A::MicEqPreset(p) => (
            S::MicEqPreset,
            int(mic_eq_presets().iter().position(|x| x == p)?),
        ),
        A::VoiceMorph(b) => (S::VoiceMorph, Val::On(*b)),
        A::VoiceMorphVoice(v) => (
            S::VoiceMorphVoice,
            int(voices().iter().position(|x| x == v)?),
        ),
        A::LightingDisable => (S::Lighting, Val::On(false)),
        A::LightingRgb(c) => {
            let [r, g, b] = c.map(|x| u8::try_from(x).ok());
            (S::Colour, rgb_val([r?, g?, b?]))
        }
        A::LightingVolumeRing(b) => (S::VolumeRing, Val::On(*b)),
        _ => return None,
    })
}

/// The reports an action sends, worked out without the G6 (as `Action::check` does); `None` when it can't be built.
fn offline_reports(a: &Action) -> Option<Vec<g6_proto::wire::Batch>> {
    struct Offline;
    impl g6_proto::plan::Host for Offline {
        fn toggle_target(&mut self) -> Result<Output, g6_proto::wire::ProtoError> {
            Ok(Output::Speakers)
        }
        fn current_output(&mut self) -> Output {
            Output::Headphones
        }
    }
    a.batches(&mut Offline).ok()
}

/// A settings profile's checked actions (`g6_cli::profile::load_profile_actions`) as the window's writes, in order.
/// Each is the setting whose own write sends the very reports the command line would: one that would send anything
/// else, or that no control of the window stands for, refuses the profile, so nothing is written.
pub fn profile_intents(actions: &[Action], m: &Model) -> Result<Vec<(Setting, Val)>, String> {
    let mut out = Vec::new();
    for a in actions {
        let mapped = setting_of(a).filter(|(s, v)| {
            let ours = s.action(*v, m).ok();
            ours.as_ref().and_then(offline_reports).is_some()
                && ours.as_ref().and_then(offline_reports) == offline_reports(a)
        });
        let Some(sv) = mapped else {
            return Err(format!(
                "the window can't send {a:?} as the command line would"
            ));
        };
        out.push(sv);
    }
    Ok(out)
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
#[path = "intent_tests.rs"]
mod tests;
