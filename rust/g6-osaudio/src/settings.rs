//! Windows sound settings of the G6 endpoints that are not volumes: which endpoint is the Windows default device and
//! default communication device. Pure parts here, the Core Audio calls in `win_settings.rs`.

use crate::Flow;

/// Which of Windows' default-device roles to set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultRole {
    /// "Set as Default Device": the console and multimedia roles (`eConsole`, `eMultimedia`).
    Device,
    /// "Set as Default Communication Device": `eCommunications`.
    Communication,
    /// Both of the above.
    Both,
}

impl DefaultRole {
    pub const ALL: [DefaultRole; 3] = [
        DefaultRole::Device,
        DefaultRole::Communication,
        DefaultRole::Both,
    ];

    pub fn name(self) -> &'static str {
        match self {
            DefaultRole::Device => "Device",
            DefaultRole::Communication => "Communication",
            DefaultRole::Both => "Both",
        }
    }

    pub fn from_name(s: &str) -> Option<DefaultRole> {
        Self::ALL.into_iter().find(|r| r.name() == s)
    }

    /// Whether the console/multimedia roles are set.
    pub fn device(self) -> bool {
        self != DefaultRole::Communication
    }

    /// Whether the communications role is set.
    pub fn communication(self) -> bool {
        self != DefaultRole::Device
    }
}

/// One G6 endpoint and which default roles it holds now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndpointDefaults {
    /// Short name ('Speakers', 'External Mic').
    pub name: String,
    pub flow: Flow,
    /// Default device (console role).
    pub default_device: bool,
    /// Default communication device.
    pub default_communication: bool,
}

/// Windows sound settings read next to the mixer; each part is `None` when it couldn't be read.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct OsSettings {
    pub defaults: Option<Vec<EndpointDefaults>>,
    /// Left/right balance of each G6 endpoint with two or more channels: (flow, short name, -100..100).
    pub balance: Option<Vec<(Flow, String, i64)>>,
}

/// The balance the first two channel volumes (0..1) stand for: 0 when they are equal, -100 when only the left one
/// is heard, 100 when only the right one is. `None` with fewer than two channels.
pub fn balance_of(channels: &[f32]) -> Option<i64> {
    let (l, r) = (f64::from(*channels.first()?), f64::from(*channels.get(1)?));
    let loud = l.max(r);
    if loud <= 0.0 {
        return Some(0);
    }
    let b = if l > r { -(1.0 - r / l) } else { 1.0 - l / r };
    Some((b * 100.0).round() as i64)
}

/// The left and right channel volumes for `balance` (-100..100, clamped), keeping the louder side at `loud`.
pub fn balance_levels(loud: f32, balance: i64) -> [f32; 2] {
    let b = balance.clamp(-100, 100) as f32 / 100.0;
    [loud * (1.0 - b.max(0.0)), loud * (1.0 + b.min(0.0))]
}

/// The rows `--status` adds to its Mixer section.
pub fn format_settings_rows(s: &OsSettings) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    if let Some(defaults) = &s.defaults {
        let pick = |f: fn(&EndpointDefaults) -> bool, flow: Flow| {
            defaults
                .iter()
                .filter(|d| d.flow == flow && f(d))
                .map(|d| d.name.clone())
                .collect::<Vec<_>>()
        };
        for (label, f) in [
            (
                "default device",
                (|d: &EndpointDefaults| d.default_device) as fn(&EndpointDefaults) -> bool,
            ),
            ("default communication", |d: &EndpointDefaults| {
                d.default_communication
            }),
        ] {
            let mut parts = Vec::new();
            for (flow, word) in [(Flow::Playback, "playback"), (Flow::Recording, "recording")] {
                let names = pick(f, flow);
                let text = if names.is_empty() {
                    "not a G6 endpoint".to_string()
                } else {
                    names.join(", ")
                };
                parts.push(format!("{word} {text}"));
            }
            rows.push((label.to_string(), parts.join("; ")));
        }
    }
    if let Some(list) = s.balance.as_ref().filter(|l| !l.is_empty()) {
        let text: Vec<String> = list.iter().map(|(_, n, b)| format!("{n} {b:+}")).collect();
        rows.push(("balance".to_string(), text.join(", ")));
    }
    rows
}

/// The speaker setups the G6's speaker layout options pick in Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeakerSetup {
    Stereo,
    FivePointOne,
    SevenPointOne,
}

impl SpeakerSetup {
    /// The KSAUDIO_SPEAKER_* channel mask Windows' "Configure speakers" dialog stores for it (5.1 and 7.1 as the
    /// "surround" masks recent Windows versions use).
    pub fn mask(self) -> u32 {
        match self {
            SpeakerSetup::Stereo => 0x3,
            SpeakerSetup::FivePointOne => 0x60F,
            SpeakerSetup::SevenPointOne => 0x63F,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            SpeakerSetup::Stereo => "Stereo",
            SpeakerSetup::FivePointOne => "5.1",
            SpeakerSetup::SevenPointOne => "7.1",
        }
    }

    pub fn channels(self) -> u16 {
        self.mask().count_ones() as u16
    }
}

#[cfg(not(windows))]
const NOT_AVAILABLE: &str = "Windows' sound settings can't be changed on this platform.";

/// Makes the G6 endpoint with this short name ('Speakers', 'External Mic', 'SPDIF In', 'What U Hear', 'Line In') the
/// Windows default device and/or default communication device of its direction (`IPolicyConfig::SetDefaultEndpoint`).
pub fn set_default_endpoint(endpoint: &str, role: DefaultRole) -> Result<(), String> {
    #[cfg(windows)]
    {
        crate::win_settings::set_default_endpoint(endpoint, role)
    }
    #[cfg(not(windows))]
    {
        let _ = (endpoint, role);
        Err(NOT_AVAILABLE.into())
    }
}

/// Sets the left/right balance of a G6 endpoint (`IAudioEndpointVolume::SetChannelVolumeLevelScalar` on its first
/// two channels): -100 is left only, 0 both alike, 100 right only. The louder side keeps the louder of the two
/// current channel volumes, so the overall level stays. `endpoint` as for [`crate::set_endpoint_volume`].
pub fn set_balance(flow: Flow, endpoint: Option<&str>, balance: i64) -> Result<(), String> {
    #[cfg(windows)]
    {
        crate::win_settings::set_balance(flow, endpoint, balance)
    }
    #[cfg(not(windows))]
    {
        let _ = (flow, endpoint, balance);
        Err(NOT_AVAILABLE.into())
    }
}

/// Sets the speaker setup of the G6 playback endpoint, as Windows' "Configure speakers" dialog does: the
/// endpoint's `PKEY_AudioEndpoint_PhysicalSpeakers` mask and its shared-mode device format (channel count and mask),
/// both through `IPolicyConfig`: the format first (`SetDeviceFormat`), the mask only once that is taken (and the
/// old format put back if the mask is refused); nothing is written when the format is not an extensible one.
/// `--status` reads it back as the mixer's
/// speaker layout.
pub fn set_speaker_setup(setup: SpeakerSetup) -> Result<(), String> {
    #[cfg(windows)]
    {
        crate::win_settings::set_speaker_setup(setup)
    }
    #[cfg(not(windows))]
    {
        let _ = setup;
        Err(NOT_AVAILABLE.into())
    }
}

/// The speaker test: noise, one channel at a time, through the G6 playback endpoint (WASAPI shared mode, the
/// endpoint's own format and speaker setup). `channel` is a short name from [`crate::signal::SPEAKER_BITS`] ("FL",
/// "SR", ...) or `None` for every channel of the setup; about 1.3 s per channel. `report` hears each step.
pub fn speaker_test(channel: Option<&str>, report: &mut dyn FnMut(&str)) -> Result<(), String> {
    #[cfg(windows)]
    {
        crate::win_stream::speaker_test(channel, report)
    }
    #[cfg(not(windows))]
    {
        let _ = (channel, report);
        Err(NOT_AVAILABLE.into())
    }
}

/// The voice test (SBC's Voice Morph "Test"): records `seconds` from the G6's External Mic and plays it back on the
/// G6 playback endpoint, front left and right. The G6 applies its microphone effects (Voice Morph among them) on
/// the capture path, so the recording already carries them.
pub fn voice_test(seconds: f64, report: &mut dyn FnMut(&str)) -> Result<(), String> {
    #[cfg(windows)]
    {
        crate::win_stream::voice_test(seconds, report)
    }
    #[cfg(not(windows))]
    {
        let _ = (seconds, report);
        Err(NOT_AVAILABLE.into())
    }
}

/// As [`set_default_endpoint`], for the endpoint `endpoint` names in `flow` (`None`: the default, or first, G6
/// endpoint of that direction, as [`crate::set_endpoint_volume`] picks it).
pub fn set_default_endpoint_of(
    flow: Flow,
    endpoint: Option<&str>,
    role: DefaultRole,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        crate::win_settings::set_default_endpoint_of(flow, endpoint, role)
    }
    #[cfg(not(windows))]
    {
        let _ = (flow, endpoint, role);
        Err(NOT_AVAILABLE.into())
    }
}

/// The Windows settings `--status` shows, `None` where there is nothing to read.
pub fn read_settings() -> Option<OsSettings> {
    #[cfg(windows)]
    {
        Some(crate::win_settings::read_settings())
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles() {
        assert!(DefaultRole::Both.device() && DefaultRole::Both.communication());
        assert!(!DefaultRole::Device.communication());
        assert!(!DefaultRole::Communication.device());
        assert_eq!(
            DefaultRole::from_name("Communication"),
            Some(DefaultRole::Communication)
        );
    }

    #[test]
    fn rows_name_the_defaults() {
        let d = |name: &str, flow, dev, com| EndpointDefaults {
            name: name.into(),
            flow,
            default_device: dev,
            default_communication: com,
        };
        let s = OsSettings {
            defaults: Some(vec![
                d("Speakers", Flow::Playback, true, false),
                d("External Mic", Flow::Recording, true, true),
                d("Line In", Flow::Recording, false, false),
            ]),
            balance: None,
        };
        let rows = format_settings_rows(&s);
        assert_eq!(rows[0].1, "playback Speakers; recording External Mic");
        assert_eq!(
            rows[1].1,
            "playback not a G6 endpoint; recording External Mic"
        );
        assert!(format_settings_rows(&OsSettings::default()).is_empty());
        let s = OsSettings {
            balance: Some(vec![
                (Flow::Playback, "Speakers".into(), -20),
                (Flow::Recording, "Line In".into(), 0),
            ]),
            ..OsSettings::default()
        };
        assert_eq!(format_settings_rows(&s)[0].1, "Speakers -20, Line In +0");
    }

    #[test]
    fn speaker_setups_match_the_layout_names() {
        for s in [
            SpeakerSetup::Stereo,
            SpeakerSetup::FivePointOne,
            SpeakerSetup::SevenPointOne,
        ] {
            assert_eq!(
                crate::speaker_layout(Some(s.mask())).as_deref(),
                Some(s.name())
            );
        }
        assert_eq!(SpeakerSetup::SevenPointOne.channels(), 8);
        assert_eq!(SpeakerSetup::FivePointOne.channels(), 6);
    }

    #[test]
    fn balance_round_trips() {
        assert_eq!(balance_of(&[0.5, 0.5]), Some(0));
        assert_eq!(balance_of(&[0.5, 0.0]), Some(-100));
        assert_eq!(balance_of(&[0.4, 0.8]), Some(50));
        assert_eq!(balance_of(&[0.0, 0.0]), Some(0));
        assert_eq!(balance_of(&[0.3]), None);
        assert_eq!(balance_levels(0.8, 0), [0.8, 0.8]);
        assert_eq!(balance_levels(0.8, -100), [0.8, 0.0]);
        assert_eq!(balance_levels(0.8, 50), [0.4, 0.8]);
        assert_eq!(balance_levels(1.0, 500), [0.0, 1.0]);
        for b in [-100, -37, 0, 12, 100] {
            assert_eq!(balance_of(&balance_levels(0.6, b)), Some(b));
        }
    }
}
