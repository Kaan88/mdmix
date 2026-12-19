//! What the window shows: the last status read from the G6, whether the G6 is there, and the pages.
//!
//! The model is replaced by each whole status read. What a write asked for and hasn't been read back yet is kept apart,
//! in `desk::Desk`, and drawn over it.

use g6_proto::effects::Effect;
use g6_proto::status::DeviceStatus;
use mdshared_ui::glyph;

use crate::{facts, icons};

/// The pages of the sidebar, in Sound Blaster Command's order (SBX, Equalizer, Playback, Recording, Mixer,
/// Lighting). `Microphone` is the Recording page. `Chain` and `Profiles` come after a rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    Sbx,
    Equalizer,
    Playback,
    Mixer,
    Microphone,
    Lighting,
    Chain,
    Profiles,
}

impl Page {
    pub const ALL: [Page; 8] = [
        Page::Playback,
        Page::Sbx,
        Page::Equalizer,
        Page::Microphone,
        Page::Mixer,
        Page::Lighting,
        Page::Chain,
        Page::Profiles,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Page::Sbx => "SBX Acoustic Engine",
            Page::Equalizer => "Equalizer",
            Page::Playback => "Playback",
            Page::Mixer => "Mixer",
            Page::Microphone => "Recording",
            Page::Lighting => "Lighting",
            Page::Chain => "Signal chain",
            Page::Profiles => "Profiles",
        }
    }

    /// The line under the page's title.
    pub fn about(self) -> &'static str {
        match self {
            Page::Sbx => "Surround, Crystalizer, Bass, Smart Volume and Dialog+, and Scout Mode.",
            Page::Equalizer => "10 bands, ±12 dB.",
            Page::Playback => "Output, Direct mode, DAC filter and decoder.",
            Page::Mixer => "Levels, faders and mutes for monitoring, recording and playback.",
            Page::Microphone => {
                "The microphone (volume, boost, monitoring, Voice Clarity) and the other inputs."
            }
            Page::Lighting => "RGB colour, volume ring and effects.",
            Page::Chain => "The path of the sound. A stage opens its page.",
            Page::Profiles => "Save and load every sound setting, and what the G6 reports.",
        }
    }

    /// The name on the command line and in the settings file.
    pub fn key(self) -> &'static str {
        match self {
            Page::Sbx => "sbx",
            Page::Equalizer => "eq",
            Page::Playback => "playback",
            Page::Mixer => "mixer",
            Page::Microphone => "mic",
            Page::Lighting => "lighting",
            Page::Chain => "chain",
            Page::Profiles => "profiles",
        }
    }

    /// The page a name stands for; "system" and "settings", the Profiles page's names before it was one, still open
    /// it (old launch arguments and settings files).
    pub fn from_key(s: &str) -> Option<Page> {
        let s = s.trim().to_ascii_lowercase();
        if matches!(s.as_str(), "system" | "settings") {
            return Some(Page::Profiles);
        }
        Page::ALL.into_iter().find(|p| p.key() == s)
    }

    pub fn icon(self) -> &'static str {
        match self {
            Page::Sbx => icons::SPARK,
            Page::Equalizer => glyph::WAVE,
            Page::Playback => glyph::CHIP,
            Page::Mixer => glyph::MIXER,
            Page::Microphone => glyph::MIC,
            Page::Lighting => glyph::BULB,
            Page::Chain => glyph::CHAIN,
            Page::Profiles => glyph::SAVE,
        }
    }
}

/// Whether the G6 is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Conn {
    /// A status read is running; nothing has come back yet.
    Reading,
    /// A cache of the last status read is on screen; no read has answered yet. Its values are drawn but the
    /// controls are inert until the first read replaces them.
    Cached,
    Connected,
    /// The last read failed. The text says why.
    Away(String),
}

/// The level and mute of one mixer strip, as Core Audio reports them. `None` is unknown. Playback and recording
/// strips have a Windows percent; monitoring strips have a level in dB with the range the part reports (when it does,
/// which is what makes the level writable), so the fader has a position only then.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Strip {
    pub volume: Option<u8>,
    pub db: Option<f64>,
    pub muted: Option<bool>,
    /// `IAudioVolumeLevel::GetLevelRange` of a monitoring part; `None` for endpoints and for parts without one.
    pub db_range: Option<g6_osaudio::LevelRange>,
    /// How far a written volume may read back from the asked one (`EndpointEntry::percent_slack`); `None`: 1 %.
    pub slack: Option<u8>,
}

impl Strip {
    pub fn percent(volume: u8, muted: bool) -> Strip {
        Strip {
            volume: Some(volume),
            db: None,
            muted: Some(muted),
            db_range: None,
            slack: None,
        }
    }
}

/// The mixer values the pages show: monitoring (Line In, External Mic, SPDIF In, Mic), recording sources
/// (Line In, External Mic, SPDIF In, What U Hear, Mic) and the playback master. They come from Windows
/// (`g6_osaudio::read_mixer`), read on the worker thread; a strip Windows doesn't list stays unknown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MixerView {
    pub master: Strip,
    pub monitoring: [Strip; 4],
    pub recording: [Strip; 5],
    pub mix_muted: Option<bool>,
    /// Windows' speaker setup of the default output ("Stereo", "5.1", "7.1", or another name or a hex mask).
    pub speaker_layout: Option<String>,
    /// Windows' default format of the playback master's endpoint and the ones it takes ("Audio Quality"); Windows
    /// only, read with the mixer and not cached.
    pub playback_format: Option<g6_osaudio::FormatChoices>,
    /// The same for each recording endpoint, in [`RECORDING`]'s order.
    pub recording_formats: [Option<g6_osaudio::FormatChoices>; 5],
    /// Windows' name of the playback master's endpoint ("Speakers"), to match the settings below to it.
    pub master_name: Option<String>,
    /// Left/right balance (-100..100) of the endpoints in [`OS_ENDPOINTS`] order; not cached.
    pub balance: [Option<i64>; 6],
    /// Whether each endpoint (in [`OS_ENDPOINTS`] order) is Windows' default device and default communication
    /// device of its direction; not cached.
    pub defaults: [Option<(bool, bool)>; 6],
}

/// The endpoints with a balance and a "Set Default": the playback master (index 0), then [`RECORDING`]'s.
pub const OS_ENDPOINTS: usize = 6;

/// The endpoint `i` of [`OS_ENDPOINTS`] stands for: its direction, the name a write takes (`None`: the playback
/// master) and the name shown.
pub fn os_endpoint(i: u8) -> (g6_osaudio::Flow, Option<&'static str>, &'static str) {
    match i {
        0 => (g6_osaudio::Flow::Playback, None, "Playback"),
        n => {
            let name = RECORDING[usize::from(n - 1).min(RECORDING.len() - 1)];
            (g6_osaudio::Flow::Recording, Some(name), name)
        }
    }
}

/// The recording endpoints with an "Audio Quality" in SBC: External Mic (Microphone), then Line In, SPDIF In and
/// What U Hear (Other Input), as indexes into [`RECORDING`].
pub const QUALITY_INPUTS: [u8; 4] = [1, 0, 2, 3];

pub const MONITORING: [&str; 4] = ["Line In", "External Mic", "SPDIF In", "Mic"];
pub const RECORDING: [&str; 5] = ["Line In", "External Mic", "SPDIF In", "What U Hear", "Mic"];

impl MixerView {
    /// Maps what Core Audio read onto the strips by name. The master is the default playback endpoint (or the
    /// first one).
    pub fn from_os(m: &g6_osaudio::Mixer) -> MixerView {
        let find = |list: &[(String, g6_osaudio::EndpointEntry)], name: &str| {
            list.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, e)| strip_of(e))
        };
        let master_entry = m
            .playback
            .iter()
            .find(|(_, e)| e.default)
            .or_else(|| m.playback.first());
        let master = master_entry.map(|(_, e)| strip_of(e)).unwrap_or_default();
        let mut v = MixerView {
            master,
            master_name: master_entry.map(|(k, _)| k.clone()),
            mix_muted: master.muted,
            speaker_layout: m.speaker_layout.clone().filter(|l| !l.is_empty()),
            ..MixerView::default()
        };
        for (i, name) in RECORDING.iter().enumerate() {
            v.recording[i] = find(&m.recording, name).unwrap_or_default();
        }
        for (i, name) in MONITORING.iter().enumerate() {
            v.monitoring[i] = m
                .monitoring
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, e)| Strip {
                    volume: None,
                    db: e.level_db,
                    muted: e.muted,
                    db_range: e.level_range,
                    slack: None,
                })
                .unwrap_or_default();
        }
        v
    }

    /// Puts Windows' balance and default devices into the view, matched to the strips by name.
    pub fn with_settings(mut self, os: &g6_osaudio::settings::OsSettings) -> MixerView {
        for i in 0..OS_ENDPOINTS as u8 {
            let (flow, name, _) = os_endpoint(i);
            let Some(name) = name
                .map(str::to_string)
                .or_else(|| self.master_name.clone())
            else {
                continue;
            };
            let k = usize::from(i);
            if let Some(list) = &os.balance {
                self.balance[k] = list
                    .iter()
                    .find(|(f, n, _)| *f == flow && n.eq_ignore_ascii_case(&name))
                    .map(|(_, _, b)| *b);
            }
            if let Some(list) = &os.defaults {
                self.defaults[k] = list
                    .iter()
                    .find(|d| d.flow == flow && d.name.eq_ignore_ascii_case(&name))
                    .map(|d| (d.default_device, d.default_communication));
            }
        }
        self
    }

    /// Which of `facts::LAYOUTS` Windows has set, when it is one of them.
    pub fn layout_index(&self) -> Option<usize> {
        crate::facts::index_of(&crate::facts::LAYOUTS, self.speaker_layout.as_deref())
    }
}

fn strip_of(e: &g6_osaudio::EndpointEntry) -> Strip {
    Strip {
        slack: e.percent_slack.map(|s| s.clamp(1, 100) as u8),
        ..Strip::percent(e.level_percent.clamp(0, 100) as u8, e.muted)
    }
}

#[derive(Clone, Debug)]
pub struct Model {
    pub status: DeviceStatus,
    /// A status has been read at least once, so `status` is the device's and not the empty start.
    pub have_status: bool,
    pub conn: Conn,
    pub mixer: Option<MixerView>,
    /// Why there is no mixer, where the system said (Linux: no G6 card, `amixer` missing, ...).
    pub mixer_why: Option<String>,
    /// What the last read actually answered. A read can leave queries out (the G6 settling after a write, an output
    /// switch above all); `status` keeps the value known before for each of them, so nothing blanks, but a kept
    /// value is not an answer: `Setting::confirmed` looks here and says "unanswered" rather than "the device has
    /// another one", so a pending value keeps waiting for a real answer.
    pub heard: DeviceStatus,
    /// Some value on screen was kept from an earlier read because the last one left it out.
    pub stale: bool,
    /// The static colour written last in this session: the G6 can't be asked for it.
    pub colour: Option<[u8; 3]>,
    /// The lighting effect this window is streaming to the G6, if any. The G6 stores no effect, so this is the
    /// session's own: it never comes from a status read and never goes into the cache.
    pub effect: Option<Effect>,
    /// The running effect's period in seconds when one was set from the Lighting page; `None` is the effect's own
    /// default (the CLI's, `Effect::default_period`). Reset by choosing another effect.
    pub effect_period: Option<f64>,
    /// Music's colour: true cycles the wheel, false keeps this window's colour.
    pub music_wheel: bool,
    /// The swatches and lighting profiles kept in the per-user data folder (`g6_device::lighting_store`), loaded
    /// when the window opens and saved on each change. Not the G6's: nothing of it is read from the device.
    pub saved: g6_device::lighting_store::LightingStore,
    /// What this system's sound settings and desktop offer; the pages show only what it can do.
    pub os: crate::os::Os,
    /// The start at sign-in entry, as it was when the settings dialog opened or changed it.
    pub autostart: crate::autostart::State,
}

impl Model {
    /// Whether the mixer says which input is selected, on a system where only that one has a volume: then an input
    /// without a volume is one that isn't selected. Without a mixer, or with no input's volume read, nothing is
    /// known, and every input shows dashes as on Windows.
    pub fn only_selected_input(&self) -> bool {
        self.os.selected_input_only
            && self
                .mixer
                .as_ref()
                .is_some_and(|v| v.recording.iter().any(|s| s.volume.is_some()))
    }

    /// The period the effect `e` runs with: the one set from the page, else its default.
    pub fn period_of(&self, e: Effect) -> f64 {
        self.effect_period.unwrap_or_else(|| e.default_period())
    }

    /// Before the first read.
    pub fn starting() -> Model {
        Model {
            status: DeviceStatus::default(),
            have_status: false,
            conn: Conn::Reading,
            mixer: None,
            mixer_why: None,
            heard: DeviceStatus::default(),
            stale: false,
            colour: None,
            effect: None,
            effect_period: None,
            music_wheel: true,
            saved: Default::default(),
            os: crate::os::Os::HERE,
            autostart: crate::autostart::State::Off,
        }
    }

    /// The last status read is on screen while the first fresh read runs: the values the window had when it closed,
    /// with every device control inert until the read replaces them.
    pub fn cached(mut status: DeviceStatus, mixer: Option<MixerView>) -> Model {
        facts::drop_direct_zeros(&mut status);
        Model {
            heard: status.clone(),
            status,
            have_status: true,
            conn: Conn::Cached,
            mixer,
            mixer_why: None,
            stale: false,
            colour: None,
            effect: None,
            effect_period: None,
            music_wheel: true,
            saved: Default::default(),
            os: crate::os::Os::HERE,
            autostart: crate::autostart::State::Off,
        }
    }

    pub fn with_status(mut status: DeviceStatus, mixer: Option<MixerView>) -> Model {
        facts::drop_direct_zeros(&mut status);
        Model {
            heard: status.clone(),
            status,
            have_status: true,
            conn: Conn::Connected,
            mixer,
            mixer_why: None,
            stale: false,
            colour: None,
            effect: None,
            effect_period: None,
            music_wheel: true,
            saved: Default::default(),
            os: crate::os::Os::HERE,
            autostart: crate::autostart::State::Off,
        }
    }

    /// A read finished. A failed read keeps the last status on screen and says the G6 is away.
    /// The mixer is replaced with every read, failed or not, so a read where Windows gave none shows "—" again.
    pub fn apply(&mut self, read: Result<DeviceStatus, String>, mixer: Option<MixerView>) {
        match read {
            Ok(mut status) => {
                let mut heard = status.clone();
                facts::drop_direct_zeros(&mut heard);
                // What this read left out keeps the value known before, so a control never blanks while the G6
                // settles; `heard` says what was really answered.
                self.stale = self.have_status && keep_known(&mut status, &self.status);
                facts::drop_direct_zeros(&mut status);
                self.heard = heard;
                self.status = status;
                self.have_status = true;
                self.conn = Conn::Connected;
                self.mixer = mixer;
            }
            Err(why) => {
                self.conn = Conn::Away(why);
                // Windows' mixer is read on its own: a G6 read that failed doesn't make it stale.
                self.mixer = mixer;
            }
        }
    }

    /// The last read left the output out: the one shown is kept from before.
    #[cfg(test)]
    pub fn output_unanswered(&self) -> bool {
        self.have_status && self.heard.output.is_none()
    }

    /// Direct mode is on: SBX, Scout Mode and the EQ are bypassed.
    pub fn direct(&self) -> bool {
        self.status.direct_mode == Some(true)
    }
}

/// Fills what `new` left out with what `old` had. Returns whether anything was filled.
fn keep_known(new: &mut DeviceStatus, old: &DeviceStatus) -> bool {
    fn keep<T: Clone>(n: &mut Option<T>, o: &Option<T>) -> bool {
        let fill = n.is_none() && o.is_some();
        if fill {
            n.clone_from(o);
        }
        fill
    }
    let mut kept = false;
    // Inside a part that was answered, each value on its own.
    if let (Some(n), Some(o)) = (new.sbx.as_mut(), old.sbx.as_ref()) {
        for (n, o) in n.iter_mut().zip(o) {
            kept |= keep(&mut n.enabled, &o.enabled);
            kept |= keep(&mut n.level, &o.level);
        }
    }
    if let (Some(n), Some(o)) = (new.eq_bands_db.as_mut(), old.eq_bands_db.as_ref()) {
        for (n, o) in n.iter_mut().zip(o) {
            kept |= keep(n, o);
        }
    }
    if let (Some(n), Some(o)) = (new.recording.as_mut(), old.recording.as_ref()) {
        kept |= keep(&mut n.noise_reduction, &o.noise_reduction);
        kept |= keep(&mut n.noise_reduction_level, &o.noise_reduction_level);
        kept |= keep(
            &mut n.acoustic_echo_cancellation,
            &o.acoustic_echo_cancellation,
        );
        kept |= keep(&mut n.smart_volume, &o.smart_volume);
        kept |= keep(&mut n.mic_eq, &o.mic_eq);
        kept |= keep(&mut n.voice_morph, &o.voice_morph);
    }
    kept |= keep(&mut new.firmware, &old.firmware);
    kept |= keep(&mut new.output, &old.output);
    kept |= keep(&mut new.decoder_mode, &old.decoder_mode);
    kept |= keep(&mut new.dac_filter, &old.dac_filter);
    kept |= keep(&mut new.direct_mode, &old.direct_mode);
    kept |= keep(&mut new.spdif_direct, &old.spdif_direct);
    kept |= keep(
        &mut new.line_out_headphone_virtualization,
        &old.line_out_headphone_virtualization,
    );
    kept |= keep(&mut new.rgb_enabled, &old.rgb_enabled);
    kept |= keep(&mut new.ring_enabled, &old.ring_enabled);
    kept |= keep(&mut new.mode_flags, &old.mode_flags);
    kept |= keep(&mut new.sbx, &old.sbx);
    kept |= keep(&mut new.smart_volume_mode, &old.smart_volume_mode);
    kept |= keep(&mut new.eq_enabled, &old.eq_enabled);
    kept |= keep(&mut new.eq_preamp_db, &old.eq_preamp_db);
    kept |= keep(&mut new.eq_bands_db, &old.eq_bands_db);
    kept |= keep(&mut new.mic_boost_db, &old.mic_boost_db);
    kept |= keep(&mut new.sbx_enabled, &old.sbx_enabled);
    kept |= keep(&mut new.scout_mode, &old.scout_mode);
    kept |= keep(&mut new.voice_clarity, &old.voice_clarity);
    kept |= keep(&mut new.recording, &old.recording);
    kept |= keep(&mut new.mic_eq_preset, &old.mic_eq_preset);
    kept |= keep(&mut new.voice_morph_voice, &old.voice_morph_voice);
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_keys_round_trip() {
        for p in Page::ALL {
            assert_eq!(Page::from_key(p.key()), Some(p));
            assert_eq!(Page::from_key(&p.key().to_uppercase()), Some(p));
        }
        assert_eq!(Page::from_key("nope"), None);
    }

    #[test]
    fn a_failed_read_keeps_the_last_status() {
        let mut m = Model::starting();
        assert!(!m.have_status);
        m.apply(Err("no G6".into()), None);
        assert_eq!(m.conn, Conn::Away("no G6".into()));
        let s = DeviceStatus {
            firmware: Some("1".into()),
            ..DeviceStatus::default()
        };
        m.apply(Ok(s), None);
        assert!(m.conn == Conn::Connected && m.have_status);
        m.apply(Err("gone".into()), None);
        assert!(m.conn != Conn::Connected);
        assert_eq!(m.status.firmware.as_deref(), Some("1"));
    }

    #[test]
    fn windows_levels_map_onto_the_strips_by_name() {
        use g6_osaudio::{EndpointEntry, Mixer, MonitoringEntry};
        let ep = |pct, muted, default| EndpointEntry {
            level_percent: pct,
            level_db: -10.0,
            muted,
            default,
            percent_slack: None,
        };
        let os = Mixer {
            playback: vec![
                ("Headphones".into(), ep(10, false, false)),
                ("Speakers".into(), ep(37, true, true)),
            ],
            recording: vec![
                ("external mic".into(), ep(80, false, false)),
                ("What U Hear".into(), ep(100, true, true)),
            ],
            monitoring: vec![(
                "Line In".into(),
                MonitoringEntry {
                    level_db: Some(-9.0),
                    muted: Some(true),
                    level_range: None,
                },
            )],
            speaker_layout: Some("5.1".into()),
        };
        let v = MixerView::from_os(&os);
        assert_eq!(v.master, Strip::percent(37, true));
        assert_eq!(v.mix_muted, Some(true));
        assert_eq!(v.recording[1], Strip::percent(80, false));
        assert_eq!(v.recording[3], Strip::percent(100, true));
        assert_eq!(v.recording[0], Strip::default());
        assert_eq!(v.monitoring[0].db, Some(-9.0));
        assert_eq!(v.monitoring[0].volume, None);
        assert_eq!(v.monitoring[1], Strip::default());
        assert_eq!(v.layout_index(), Some(1));
        let odd = MixerView {
            speaker_layout: Some("Quadraphonic".into()),
            ..MixerView::default()
        };
        assert_eq!(odd.layout_index(), None);
    }

    #[test]
    fn a_raw_zero_decoder_and_filter_in_direct_mode_are_not_settings() {
        let s = |direct, dec: &str, filter: &str| DeviceStatus {
            direct_mode: Some(direct),
            decoder_mode: Some(dec.into()),
            dac_filter: Some(filter.into()),
            ..DeviceStatus::default()
        };
        let m = Model::with_status(s(true, "0x00000000", "0x00"), None);
        assert_eq!(
            (&m.status.decoder_mode, &m.status.dac_filter),
            (&None, &None)
        );
        // Other raw codes stay visible, and so does a zero when Direct mode is off.
        let m = Model::with_status(s(true, "0x12345678", "0x07"), None);
        assert!(m.status.decoder_mode.is_some() && m.status.dac_filter.is_some());
        let m = Model::with_status(s(false, "0x00000000", "0x00"), None);
        assert!(m.status.decoder_mode.is_some() && m.status.dac_filter.is_some());
    }

    #[test]
    fn a_read_replaces_the_mixer_even_when_the_g6_read_failed() {
        let mut m = Model::starting();
        let v = MixerView::default();
        let s = DeviceStatus {
            firmware: Some("1".into()),
            ..DeviceStatus::default()
        };
        m.apply(Ok(s.clone()), Some(v.clone()));
        assert_eq!(m.mixer, Some(v.clone()));
        m.apply(Err("gone".into()), None);
        assert!(m.mixer.is_none());
        m.apply(Err("gone".into()), Some(v.clone()));
        assert_eq!(m.mixer, Some(v));
        m.apply(Ok(s), None);
        assert!(m.mixer.is_none());
    }

    #[test]
    fn a_read_without_the_output_keeps_the_one_known_and_marks_it_unanswered() {
        let mut m = Model::starting();
        let s = DeviceStatus {
            firmware: Some("1".into()),
            output: Some("Headphones".into()),
            ..DeviceStatus::default()
        };
        m.apply(Ok(s.clone()), None);
        assert!(!m.output_unanswered());
        m.apply(Ok(DeviceStatus { output: None, ..s }), None);
        assert_eq!(m.status.output.as_deref(), Some("Headphones"));
        // Kept for the picture, but not an answer from this read.
        assert!(m.output_unanswered());
        m.apply(
            Ok(DeviceStatus {
                output: Some("Speakers".into()),
                ..DeviceStatus::default()
            }),
            None,
        );
        assert!(!m.output_unanswered());
    }

    #[test]
    fn a_read_that_leaves_values_out_keeps_the_ones_known() {
        let mut m = Model::starting();
        let s = DeviceStatus {
            output: Some("Speakers".into()),
            decoder_mode: Some("Normal".into()),
            eq_bands_db: Some([Some(1.0); 10]),
            ..DeviceStatus::default()
        };
        m.apply(Ok(s), None);
        assert!(!m.stale);
        let mut bands = [Some(2.0); 10];
        bands[3] = None;
        m.apply(
            Ok(DeviceStatus {
                output: Some("Headphones".into()),
                eq_bands_db: Some(bands),
                ..DeviceStatus::default()
            }),
            None,
        );
        assert!(m.stale);
        assert_eq!(m.status.output.as_deref(), Some("Headphones"));
        assert_eq!(m.status.decoder_mode.as_deref(), Some("Normal"));
        assert_eq!(m.heard.decoder_mode, None);
        let b = m.status.eq_bands_db.unwrap();
        assert_eq!((b[0], b[3]), (Some(2.0), Some(1.0)));
    }

    #[test]
    fn a_cached_status_is_shown_but_not_confirmed_until_a_read() {
        let mut m = Model::cached(
            DeviceStatus {
                firmware: Some("1".into()),
                output: Some("Headphones".into()),
                ..DeviceStatus::default()
            },
            None,
        );
        assert_eq!(m.conn, Conn::Cached);
        assert!(m.have_status);
        assert_eq!(m.status.output.as_deref(), Some("Headphones"));
        m.apply(
            Ok(DeviceStatus {
                firmware: Some("1".into()),
                output: Some("Speakers".into()),
                ..DeviceStatus::default()
            }),
            None,
        );
        assert_eq!(m.conn, Conn::Connected);
        assert_eq!(m.status.output.as_deref(), Some("Speakers"));
    }
}
