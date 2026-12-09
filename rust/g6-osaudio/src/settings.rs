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

/// The two channel volumes a balance write sets, from the endpoint's current ones: the louder side keeps the louder
/// current volume. An endpoint at volume 0 has no ratio left to keep (Windows' master volume is the loudest
/// channel, so every channel is 0) and any ratio written there would read back as balance 0, so it is refused with
/// a reason rather than written as a silent no-op.
pub fn balance_write(levels: &[f32], balance: i64) -> Result<[f32; 2], String> {
    let [l, r] = match levels {
        [l, r, ..] => [*l, *r],
        _ => return Err("This G6 endpoint has one channel, so it has no balance.".into()),
    };
    let loud = l.max(r);
    if loud <= 0.0 {
        return Err(
            "This G6 endpoint's volume is 0, so it has no balance to set; raise its volume first."
                .into(),
        );
    }
    Ok(balance_levels(loud, balance))
}

/// Writes a balance's two channel levels in order with `set(channel, level)`. When one is refused, every channel
/// already written is put back to its level in `old`, and the error says whether the balance is as it was or now
/// partly changed (a write half done is never left unsaid). Windows' `IAudioEndpointVolume` in `win_settings.rs`,
/// fakes in the tests.
#[cfg(any(windows, test))]
pub(crate) fn write_balance(
    old: &[f32],
    new: [f32; 2],
    mut set: impl FnMut(u32, f32) -> Result<(), String>,
) -> Result<(), String> {
    for (ch, level) in (0u32..).zip(new) {
        let Err(e) = set(ch, level) else {
            continue;
        };
        let refused = format!("Windows did not take the balance: {e}.");
        if ch == 0 {
            return Err(format!("{refused} Nothing was changed."));
        }
        let mut failed = Vec::new();
        for back in 0..ch {
            let Some(was) = old.get(back as usize) else {
                failed.push(format!("channel {back}: its old level is not known"));
                continue;
            };
            if let Err(e) = set(back, *was) {
                failed.push(format!("channel {back}: {e}"));
            }
        }
        return Err(if failed.is_empty() {
            format!("{refused} The balance was put back as it was.")
        } else {
            format!(
                "{refused} Putting it back failed too ({}), so the balance is now partly changed.",
                failed.join("; ")
            )
        });
    }
    Ok(())
}

/// One default role as `make_default` saw it: the default endpoint's id before and after (`None`: unreadable) and
/// the `SetDefaultEndpoint` error, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleOutcome {
    pub role: &'static str,
    pub before: Option<String>,
    pub set_error: Option<String>,
    pub after: Option<String>,
}

/// Whether Windows now holds `want` (an endpoint id) as the default endpoint in every role asked for, judged by the
/// ids read back after every role was tried. The `Err` keeps apart the roles read back as another endpoint, those
/// that could not be read back, and those that are `want` now, so a partial switch is never hidden behind the first
/// failing call. It says what holds now, not what changed: a role whose old default was unreadable can't be told
/// to have changed.
pub fn check_defaults(short: &str, want: &str, roles: &[RoleOutcome]) -> Result<(), String> {
    let is = |r: &&RoleOutcome| r.after.as_deref() == Some(want);
    if roles.iter().all(|r| is(&r)) {
        return Ok(());
    }
    let missed: Vec<&RoleOutcome> = roles
        .iter()
        .filter(|r| r.after.is_some() && !is(r))
        .collect();
    let unread: Vec<&RoleOutcome> = roles.iter().filter(|r| r.after.is_none()).collect();
    let now: Vec<&RoleOutcome> = roles.iter().filter(is).collect();
    let names = |v: &[&RoleOutcome]| {
        let n = v.iter().map(|r| r.role).collect::<Vec<_>>().join(", ");
        format!("{n} role{}", if v.len() == 1 { "" } else { "s" })
    };
    let errors = |v: &[&RoleOutcome]| {
        let e: Vec<String> = v
            .iter()
            .filter_map(|r| r.set_error.as_ref().map(|e| format!("{}: {e}", r.role)))
            .collect();
        if e.is_empty() {
            String::new()
        } else {
            format!(" ({})", e.join("; "))
        }
    };
    let mut parts = Vec::new();
    if !missed.is_empty() {
        parts.push(format!(
            "Windows did not make {short} the default for the {}{}.",
            names(&missed),
            errors(&missed)
        ));
    }
    if !unread.is_empty() {
        parts.push(format!(
            "The default for the {} could not be read back{}.",
            names(&unread),
            errors(&unread)
        ));
    }
    parts.push(if now.is_empty() && !unread.is_empty() {
        format!("{short} is not confirmed as the default for any role.")
    } else if now.is_empty() {
        format!("{short} is not the default for any role.")
    } else {
        format!("{short} is now the default for the {}.", names(&now))
    });
    Err(parts.join(" "))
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
            // macOS has no default communication device.
            if label == "default communication" && cfg!(target_os = "macos") {
                continue;
            }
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

/// The reads and writes a speaker setup change makes on one playback endpoint; Windows' `IPolicyConfig` in
/// `win_settings.rs`, fakes in the tests. `Format` is the endpoint's device and mix format pair.
#[cfg(any(windows, test))]
pub(crate) trait SpeakerEndpoint {
    type Format: Copy;
    /// The device and mix formats now, `Err` when they can't be read or can't carry a channel mask.
    fn formats(&mut self) -> Result<Self::Format, String>;
    /// `f` with the setup's channel count and mask.
    fn with_setup(&self, f: &Self::Format, setup: SpeakerSetup) -> Self::Format;
    fn set_formats(&mut self, f: &Self::Format) -> Result<(), String>;
    /// The channel mask of the device format Windows holds now (read back), `None` when unreadable.
    fn format_mask(&mut self) -> Option<u32>;
    fn set_physical_speakers(&mut self, mask: u32) -> Result<(), String>;
    /// `PKEY_AudioEndpoint_PhysicalSpeakers` now: `Ok(None)` when the key is missing (VT_EMPTY), `Err` when it
    /// could not be read at all, which is not the same as a missing key.
    fn physical_speakers(&mut self) -> Result<Option<u32>, String>;
}

/// What a speaker setup mask reads as, for messages.
#[cfg(any(windows, test))]
fn layout_name(mask: Option<u32>) -> String {
    crate::speaker_layout(mask).unwrap_or_else(|| "an unreadable setup".into())
}

/// The speaker setup write, judged by what Windows holds afterwards rather than by the calls' return codes:
/// `IPolicyConfig::SetDeviceFormat` can store the device format and still fail (0x80070490, Element not found, on
/// an endpoint without an FX property store for the mix format), so every outcome is read back. The format first,
/// then `PhysicalSpeakers`; a refused mask that isn't already in place puts the old format back. `Ok` means the
/// device format now carries the setup's mask; every `Err` says what Windows has now.
#[cfg(any(windows, test))]
pub(crate) fn apply_speaker_setup<E: SpeakerEndpoint>(
    ep: &mut E,
    setup: SpeakerSetup,
) -> Result<(), String> {
    let old = ep
        .formats()
        .map_err(|e| format!("{e}; the speaker setup was left alone."))?;
    let old_mask = ep.format_mask();
    let want = setup.mask();
    let wrote = ep.set_formats(&ep.with_setup(&old, setup));
    let now = ep.format_mask();
    if now != Some(want) {
        let why = wrote
            .err()
            .unwrap_or_else(|| "the format did not change".into());
        return Err(if now == old_mask {
            format!(
                "Windows did not take a {}-channel device format ({why}); the speaker setup is still {}.",
                setup.channels(),
                layout_name(now)
            )
        } else {
            format!(
                "Windows did not take a {}-channel device format ({why}); the speaker setup is now {}.",
                setup.channels(),
                layout_name(now)
            )
        });
    }
    // The format is in place, whatever SetDeviceFormat returned. The mask key is optional: a refused write is
    // fine when the key already holds the setup or the endpoint has no such key at all.
    let Err(mut e) = ep.set_physical_speakers(want) else {
        return Ok(());
    };
    match ep.physical_speakers() {
        Ok(Some(m)) if m == want => return Ok(()),
        Ok(None) => return Ok(()),
        Ok(Some(_)) => {}
        // Unreadable is not "no such key": the key may hold an old mask, so the format goes back as for a refusal.
        Err(r) => e = format!("{e}; the key could not be read back: {r}"),
    }
    let back = ep.set_formats(&old);
    let after = ep.format_mask();
    Err(if after == old_mask {
        format!(
            "Windows did not take the speaker setup ({e}); the old format was put back, so it is still {}.",
            layout_name(after)
        )
    } else {
        let why = back.err().map(|b| format!(" ({b})")).unwrap_or_default();
        format!(
            "Windows did not take the speaker setup ({e}) and the old format could not be put back{why}; the speaker setup is now {}.",
            layout_name(after)
        )
    })
}

/// What a sound setting this system's backend does not change says. The CLI passes it on as an error, except for the
/// speaker layout options (`g6-cli/src/os_settings.rs`), which take it as "not here" and go on.
pub const NOT_AVAILABLE: &str = if cfg!(windows) {
    "Windows' sound settings are not available here."
} else if cfg!(target_os = "macos") {
    "mdmix does not change this sound setting on macOS."
} else if cfg!(target_os = "linux") {
    "mdmix does not change this sound setting on Linux yet."
} else {
    "mdmix does not change this system's sound settings."
};

/// Makes the G6 endpoint with this short name ('Speakers', 'External Mic', 'SPDIF In', 'What U Hear', 'Line In') the
/// Windows default device and/or default communication device of its direction (`IPolicyConfig::SetDefaultEndpoint`).
pub fn set_default_endpoint(endpoint: &str, role: DefaultRole) -> Result<(), String> {
    #[cfg(windows)]
    {
        crate::win_settings::set_default_endpoint(endpoint, role)
    }
    #[cfg(target_os = "macos")]
    {
        crate::mac_logic::set_default_endpoint(&mut crate::mac::CoreAudio, endpoint, role)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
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
    #[cfg(target_os = "macos")]
    {
        crate::mac_logic::set_balance(&mut crate::mac::CoreAudio, flow, endpoint, balance)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (flow, endpoint, balance);
        Err(NOT_AVAILABLE.into())
    }
}

/// Sets the speaker setup of the G6 playback endpoint, as Windows' "Configure speakers" dialog does: the
/// endpoint's `PKEY_AudioEndpoint_PhysicalSpeakers` mask and its shared-mode device format (channel count and mask),
/// both through `IPolicyConfig`: the format first (`SetDeviceFormat`), the mask only once that is taken (and the
/// old format put back if the mask is refused and not already in place); nothing is written when the format is not
/// an extensible one. Success and failure are judged by reading the endpoint back (see [`apply_speaker_setup`]).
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
    speaker_test_until(channel, report, &|| false)
}

/// [`speaker_test`] that stops as soon as `stop` says so (asked every few milliseconds), with
/// [`SPEAKER_TEST_CANCELLED`] as the error.
pub fn speaker_test_until(
    channel: Option<&str>,
    report: &mut dyn FnMut(&str),
    stop: &dyn Fn() -> bool,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        crate::win_stream::speaker_test(channel, report, stop)
    }
    #[cfg(not(windows))]
    {
        let _ = (channel, report, stop);
        Err(NOT_AVAILABLE.into())
    }
}

/// What a stopped speaker test answers.
pub const SPEAKER_TEST_CANCELLED: &str = "The speaker test was stopped.";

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
    #[cfg(target_os = "macos")]
    {
        crate::mac_logic::set_default_endpoint_of(&mut crate::mac::CoreAudio, flow, endpoint, role)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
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
    #[cfg(target_os = "macos")]
    {
        Some(crate::mac_logic::read_settings(&mut crate::mac::CoreAudio))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    /// A fake endpoint's channels for [`write_balance`]: the levels, the calls made, and the calls to refuse.
    struct Channels {
        levels: Vec<f32>,
        calls: Vec<(u32, f32)>,
        refuse: Vec<usize>,
    }

    impl Channels {
        fn set(&mut self, ch: u32, level: f32) -> Result<(), String> {
            let n = self.calls.len();
            self.calls.push((ch, level));
            if self.refuse.contains(&n) {
                return Err(format!("E_FAIL on call {n}"));
            }
            self.levels[ch as usize] = level;
            Ok(())
        }
    }

    #[test]
    fn a_balance_write_refused_half_way_puts_back_what_it_changed() {
        let old = vec![0.8, 0.8];
        // Both taken.
        let mut c = Channels {
            levels: old.clone(),
            calls: vec![],
            refuse: vec![],
        };
        assert_eq!(
            write_balance(&old, [0.8, 0.4], |ch, l| c.set(ch, l)),
            Ok(())
        );
        assert_eq!(c.levels, [0.8, 0.4]);
        // Channel 0 refused: nothing else is tried.
        let mut c = Channels {
            levels: old.clone(),
            calls: vec![],
            refuse: vec![0],
        };
        let e = write_balance(&old, [0.4, 0.8], |ch, l| c.set(ch, l)).unwrap_err();
        assert!(e.ends_with("Nothing was changed."), "{e}");
        assert_eq!(c.calls, [(0, 0.4)]);
        assert_eq!(c.levels, old);
        // Channel 0 taken, channel 1 refused: channel 0 is put back.
        let mut c = Channels {
            levels: old.clone(),
            calls: vec![],
            refuse: vec![1],
        };
        let e = write_balance(&old, [0.4, 0.2], |ch, l| c.set(ch, l)).unwrap_err();
        assert!(e.contains("E_FAIL on call 1"), "{e}");
        assert!(e.ends_with("The balance was put back as it was."), "{e}");
        assert_eq!(c.calls, [(0, 0.4), (1, 0.2), (0, 0.8)]);
        assert_eq!(c.levels, old);
        // And the putting back refused too: the error says the balance is partly changed.
        let mut c = Channels {
            levels: old.clone(),
            calls: vec![],
            refuse: vec![1, 2],
        };
        let e = write_balance(&old, [0.4, 0.2], |ch, l| c.set(ch, l)).unwrap_err();
        assert!(e.contains("partly changed"), "{e}");
        assert!(e.contains("channel 0: E_FAIL on call 2"), "{e}");
        assert_eq!(c.levels, [0.4, 0.8]);
    }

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
        if cfg!(target_os = "macos") {
            assert_eq!(rows.len(), 1, "macOS has no default communication device");
        } else {
            assert_eq!(
                rows[1].1,
                "playback not a G6 endpoint; recording External Mic"
            );
        }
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

    #[test]
    fn a_balance_at_volume_0_is_refused() {
        assert_eq!(balance_write(&[0.8, 0.4], 0), Ok([0.8, 0.8]));
        assert_eq!(balance_write(&[0.4, 0.8], -100), Ok([0.8, 0.0]));
        let e = balance_write(&[0.0, 0.0], 50).unwrap_err();
        assert!(e.contains("volume is 0"), "{e}");
        assert!(
            balance_write(&[0.5], 0)
                .unwrap_err()
                .contains("one channel")
        );
    }

    fn role(
        role: &'static str,
        before: Option<&str>,
        err: Option<&str>,
        after: Option<&str>,
    ) -> RoleOutcome {
        RoleOutcome {
            role,
            before: before.map(str::to_string),
            set_error: err.map(str::to_string),
            after: after.map(str::to_string),
        }
    }

    #[test]
    fn defaults_are_judged_by_reading_them_back() {
        let id = "{0.0.0.00000000}.{g6}";
        let ok = [
            role("console", None, None, Some(id)),
            role("multimedia", None, Some("refused"), Some(id)),
        ];
        assert_eq!(check_defaults("Speakers", id, &ok), Ok(()));
        let none = [
            role("console", None, None, None),
            role("multimedia", None, None, None),
        ];
        assert_eq!(
            check_defaults("Speakers", id, &none).unwrap_err(),
            "The default for the console, multimedia roles could not be read back. Speakers is not confirmed as the default for any role."
        );
    }

    #[test]
    fn a_failing_role_still_reports_the_roles_that_are_default_now() {
        let id = "{g6}";
        let roles = [
            role("console", None, None, Some(id)),
            role("multimedia", Some("{other}"), None, None),
            role(
                "communications",
                Some("{other}"),
                Some("E_FAIL"),
                Some("{other}"),
            ),
        ];
        assert_eq!(
            check_defaults("Speakers", id, &roles).unwrap_err(),
            "Windows did not make Speakers the default for the communications role (communications: E_FAIL). The default for the multimedia role could not be read back. Speakers is now the default for the console role."
        );
    }

    /// A fake endpoint: formats are just masks; `fail_format` errors SetDeviceFormat after (`stores`) or without
    /// storing it, `phys` is the PhysicalSpeakers key (`None`: missing).
    struct Fake {
        format: u32,
        phys: Option<u32>,
        fail_format: Option<bool>,
        fail_restore: bool,
        fail_phys: bool,
        fail_phys_read: bool,
        writes: u32,
    }

    fn fake(format: u32, phys: Option<u32>) -> Fake {
        Fake {
            format,
            phys,
            fail_format: None,
            fail_restore: false,
            fail_phys: false,
            fail_phys_read: false,
            writes: 0,
        }
    }

    impl SpeakerEndpoint for Fake {
        type Format = u32;
        fn formats(&mut self) -> Result<u32, String> {
            Ok(self.format)
        }
        fn with_setup(&self, _: &u32, s: SpeakerSetup) -> u32 {
            s.mask()
        }
        fn set_formats(&mut self, f: &u32) -> Result<(), String> {
            self.writes += 1;
            if self.writes > 1 && self.fail_restore {
                return Err("restore refused".into());
            }
            match self.fail_format.filter(|_| self.writes == 1) {
                Some(stores) => {
                    if stores {
                        self.format = *f;
                    }
                    Err("Element not found. (0x80070490)".into())
                }
                None => {
                    self.format = *f;
                    Ok(())
                }
            }
        }
        fn format_mask(&mut self) -> Option<u32> {
            Some(self.format)
        }
        fn set_physical_speakers(&mut self, m: u32) -> Result<(), String> {
            if self.fail_phys {
                return Err("Element not found. (0x80070490)".into());
            }
            self.phys = Some(m);
            Ok(())
        }
        fn physical_speakers(&mut self) -> Result<Option<u32>, String> {
            if self.fail_phys_read {
                return Err("read refused".into());
            }
            Ok(self.phys)
        }
    }

    #[test]
    fn speaker_setup_writes_both() {
        let mut f = fake(0x3, Some(0x3));
        assert_eq!(
            apply_speaker_setup(&mut f, SpeakerSetup::FivePointOne),
            Ok(())
        );
        assert_eq!((f.format, f.phys), (0x60F, Some(0x60F)));
    }

    #[test]
    fn a_format_error_that_stored_the_format_is_success() {
        // The owner's G6: SetDeviceFormat said 0x80070490 but Windows took 5.1.
        let mut f = fake(0x3, Some(0x3));
        f.fail_format = Some(true);
        assert_eq!(
            apply_speaker_setup(&mut f, SpeakerSetup::FivePointOne),
            Ok(())
        );
        assert_eq!((f.format, f.phys), (0x60F, Some(0x60F)));
    }

    #[test]
    fn a_format_error_that_stored_nothing_says_what_is_there() {
        let mut f = fake(0x3, Some(0x3));
        f.fail_format = Some(false);
        let e = apply_speaker_setup(&mut f, SpeakerSetup::SevenPointOne).unwrap_err();
        assert!(
            e.contains("still Stereo") && e.contains("0x80070490"),
            "{e}"
        );
        assert_eq!((f.format, f.phys), (0x3, Some(0x3)));
    }

    #[test]
    fn a_missing_physical_speakers_key_is_not_fatal() {
        let mut f = fake(0x3, None);
        f.fail_phys = true;
        assert_eq!(
            apply_speaker_setup(&mut f, SpeakerSetup::FivePointOne),
            Ok(())
        );
        assert_eq!(f.format, 0x60F);
    }

    #[test]
    fn an_unreadable_physical_speakers_key_is_not_a_missing_one() {
        let mut f = fake(0x3, None);
        f.fail_phys = true;
        f.fail_phys_read = true;
        let e = apply_speaker_setup(&mut f, SpeakerSetup::FivePointOne).unwrap_err();
        assert!(
            e.contains("read refused") && e.contains("put back") && e.contains("still Stereo"),
            "{e}"
        );
        assert_eq!(f.format, 0x3);
    }

    #[test]
    fn a_refused_mask_puts_the_format_back() {
        let mut f = fake(0x3, Some(0x3));
        f.fail_phys = true;
        let e = apply_speaker_setup(&mut f, SpeakerSetup::FivePointOne).unwrap_err();
        assert!(e.contains("put back") && e.contains("still Stereo"), "{e}");
        assert_eq!(f.format, 0x3);
    }

    #[test]
    fn a_failed_restore_says_what_windows_has() {
        let mut f = fake(0x3, Some(0x3));
        f.fail_phys = true;
        f.fail_restore = true;
        let e = apply_speaker_setup(&mut f, SpeakerSetup::FivePointOne).unwrap_err();
        assert!(
            e.contains("now 5.1") && e.contains("restore refused"),
            "{e}"
        );
    }
}
