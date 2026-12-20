//! From "what to change" to "what to send, in which order".
//!
//! A [`Request`] holds the settings to change. [`Request::actions`] puts them in write order, the one place that
//! order is kept, and each [`Action`] builds its bytes only when it is applied, so a bad value fails after the
//! writes before it have gone out.

use crate::commands as cmd;
use crate::eq_presets;
use crate::memory::{self, OutputSettings};
use crate::model::{
    AudioUnit, Channels, DacFilter, DecoderMode, MicEqPreset, ModeSwitch, Output, SbxControl,
    SmartVolumeMode, VoiceMorphVoice,
};
use crate::numtext::{parse_float, quoted};
use crate::sbx_profiles;
use crate::wire::{Batch, HidReport, ProtoError, UsbRequest, refuse};

/// A volume and the channels it goes to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Volume {
    pub percent: i64,
    pub channels: Channels,
}

/// The switch and the level of one SBX feature.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct SbxSetting {
    pub enabled: Option<bool>,
    pub level: Option<i64>,
}

/// The mute and the volume of one mixer unit.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct MixerSetting {
    pub mute: Option<bool>,
    pub volume: Option<Volume>,
}

/// The settings to change; `None` and `false` leave a setting alone. A mute is `true` for muted.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Request {
    pub toggle_output: bool,
    pub set_output: Option<Output>,
    pub playback_mute: Option<bool>,
    pub playback_volume: Option<Volume>,
    pub speakers_to_stereo: bool,
    pub speakers_to_5_1: bool,
    pub speakers_to_7_1: bool,
    pub headphones_to_stereo: bool,
    pub headphones_to_5_1: bool,
    pub headphones_to_7_1: bool,
    pub direct_mode: Option<bool>,
    pub spdif_out_direct_mode: Option<bool>,
    pub dac_filter: Option<DacFilter>,
    pub decoder_mode: Option<DecoderMode>,
    pub lighting_disable: bool,
    /// Checked when applied.
    pub lighting_rgb: Option<[i64; 3]>,
    pub lighting_volume_ring: Option<bool>,
    pub mixer_playback_mute: Option<bool>,
    /// In [`AudioUnit::MIXER`] order.
    pub mixer: [MixerSetting; 7],
    pub recording_mute: Option<bool>,
    pub mic_recording_volume: Option<Volume>,
    pub mic_boost_db: Option<i64>,
    pub mic_monitoring_mute: Option<bool>,
    pub mic_monitoring_volume: Option<Volume>,
    /// The noise reduction switch (95 04), which `--recording-voice-clarity` sets.
    pub noise_reduction: Option<bool>,
    pub noise_reduction_level: Option<i64>,
    pub aec: Option<bool>,
    pub mic_smart_volume: Option<bool>,
    pub mic_eq: Option<bool>,
    pub mic_eq_preset: Option<MicEqPreset>,
    /// An SBX profile name (see [`sbx_profiles::find_sbx_profile`]) and the output whose settings to write; without
    /// one, the output in use. Written before the single SBX settings, so those win.
    pub sbx_profile: Option<(String, Option<Output>)>,
    pub voice_morph: Option<bool>,
    pub voice_morph_voice: Option<VoiceMorphVoice>,
    /// In [`SbxControl::ALL`] order.
    pub sbx_effects: [SbxSetting; 5],
    pub smart_volume_mode: Option<SmartVolumeMode>,
    pub sbx: Option<bool>,
    pub scout_mode: Option<bool>,
    pub eq: Option<bool>,
    /// A preset name (see [`eq_presets::find_eq_preset`]) and the output whose curve to write; without one, the
    /// output in use.
    pub eq_preset: Option<(String, Option<Output>)>,
    pub eq_preamp: Option<f64>,
    /// Band label and gain as typed; both are checked when applied.
    pub eq_bands: Vec<(String, String)>,
    pub line_out_headphone_virtualization: Option<bool>,
}

/// One write: one setting, or for [`Action::EqPreset`] the preamp and the ten bands of a curve.
#[derive(Clone, PartialEq, Debug)]
pub enum Action {
    ToggleOutput,
    SetOutput(Output),
    PlaybackMute(bool),
    PlaybackVolume(Volume),
    SpeakersToStereo,
    SpeakersTo5_1,
    SpeakersTo7_1,
    HeadphonesToStereo,
    HeadphonesTo5_1,
    HeadphonesTo7_1,
    DirectMode(bool),
    SpdifOutDirectMode(bool),
    DacFilter(DacFilter),
    DecoderMode(DecoderMode),
    LightingDisable,
    LightingRgb([i64; 3]),
    LightingVolumeRing(bool),
    MixerPlaybackMute(bool),
    MixerMute(AudioUnit, bool),
    MixerVolume(AudioUnit, Volume),
    RecordingMute(bool),
    MicRecordingVolume(Volume),
    MicBoost(i64),
    MicMonitoringMute(bool),
    MicMonitoringVolume(Volume),
    NoiseReduction(bool),
    NoiseReductionLevel(i64),
    Aec(bool),
    MicSmartVolume(bool),
    MicEq(bool),
    MicEqPreset(MicEqPreset),
    SbxProfile(String, Option<Output>),
    VoiceMorph(bool),
    VoiceMorphVoice(VoiceMorphVoice),
    SbxSwitch(SbxControl, bool),
    SbxLevel(SbxControl, i64),
    SmartVolumeMode(SmartVolumeMode),
    ModeSwitch(ModeSwitch, bool),
    Eq(bool),
    EqPreset(String, Option<Output>),
    EqPreamp(f64),
    EqBand(String, String),
    LineOutHeadphoneVirtualization(bool),
}

/// What some actions need to ask the program that applies them.
pub trait Host {
    /// For [`Action::ToggleOutput`]: the output to switch to (the host remembers it for next time).
    fn toggle_target(&mut self) -> Result<Output, ProtoError>;
    /// For a preset without an output: the output in use, Headphones when it can't be told.
    fn current_output(&mut self) -> Output;
    /// [`Host::current_output`] for a host that refuses a preset when the output can't be told, rather than
    /// taking Headphones. By default the same as `current_output`.
    fn known_output(&mut self) -> Result<Output, ProtoError> {
        Ok(self.current_output())
    }
    /// Right before switching to `target`: the settings to write back on it after the switch (see
    /// [`crate::memory`]), or `None` to send the switch alone. A host that keeps no memory sends the switch alone.
    fn output_restore(&mut self, target: Output) -> Result<Option<OutputSettings>, ProtoError> {
        let _ = target;
        Ok(None)
    }
    /// Right before S/PDIF-out Direct goes on: whether Direct mode is on now (`None`: not known). Only a known
    /// `Some(true)` makes the switch turn Direct mode off as well, as SBC does.
    fn direct_mode_on(&mut self) -> Result<Option<bool>, ProtoError> {
        Ok(None)
    }
}

impl Request {
    /// Why the request can't be applied as a whole, before anything is sent. Direct mode and S/PDIF-out Direct
    /// exclude each other on the G6, so asking for both on would leave one of them off.
    pub fn conflict(&self) -> Option<&'static str> {
        (self.direct_mode == Some(true) && self.spdif_out_direct_mode == Some(true)).then_some(
            "--playback-direct-mode Enabled and --playback-spdif-out-direct-mode Enabled exclude each other; choose one",
        )
    }

    /// The actions, in write order.
    pub fn actions(&self) -> Vec<Action> {
        use Action as A;
        let mut v: Vec<Action> = Vec::new();

        // playback path
        if self.toggle_output {
            v.push(A::ToggleOutput);
        } else {
            v.extend(self.set_output.map(A::SetOutput));
        }
        v.extend(self.playback_mute.map(A::PlaybackMute));
        v.extend(self.playback_volume.map(A::PlaybackVolume));
        let layouts = [
            (self.speakers_to_stereo, A::SpeakersToStereo),
            (self.speakers_to_5_1, A::SpeakersTo5_1),
            (self.speakers_to_7_1, A::SpeakersTo7_1),
            (self.headphones_to_stereo, A::HeadphonesToStereo),
            (self.headphones_to_5_1, A::HeadphonesTo5_1),
            (self.headphones_to_7_1, A::HeadphonesTo7_1),
        ];
        v.extend(layouts.into_iter().filter(|(on, _)| *on).map(|(_, a)| a));
        v.extend(self.direct_mode.map(A::DirectMode));
        v.extend(self.spdif_out_direct_mode.map(A::SpdifOutDirectMode));
        v.extend(self.dac_filter.map(A::DacFilter));
        v.extend(self.decoder_mode.map(A::DecoderMode));

        // light
        v.extend(self.lighting_disable.then_some(A::LightingDisable));
        v.extend(self.lighting_rgb.map(A::LightingRgb));
        v.extend(self.lighting_volume_ring.map(A::LightingVolumeRing));

        // mixer: per unit, the mute before the volume
        v.extend(self.mixer_playback_mute.map(A::MixerPlaybackMute));
        for (unit, m) in AudioUnit::MIXER.into_iter().zip(self.mixer) {
            v.extend(m.mute.map(|x| A::MixerMute(unit, x)));
            v.extend(m.volume.map(|x| A::MixerVolume(unit, x)));
        }

        // microphone
        v.extend(self.recording_mute.map(A::RecordingMute));
        v.extend(self.mic_recording_volume.map(A::MicRecordingVolume));
        v.extend(self.mic_boost_db.map(A::MicBoost));
        v.extend(self.mic_monitoring_mute.map(A::MicMonitoringMute));
        v.extend(self.mic_monitoring_volume.map(A::MicMonitoringVolume));
        v.extend(self.noise_reduction.map(A::NoiseReduction));
        v.extend(self.noise_reduction_level.map(A::NoiseReductionLevel));
        v.extend(self.aec.map(A::Aec));
        v.extend(self.mic_smart_volume.map(A::MicSmartVolume));
        v.extend(self.mic_eq.map(A::MicEq));
        v.extend(self.mic_eq_preset.map(A::MicEqPreset));
        v.extend(self.voice_morph.map(A::VoiceMorph));
        v.extend(self.voice_morph_voice.map(A::VoiceMorphVoice));

        v.extend(
            self.sbx_profile
                .clone()
                .map(|(name, output)| A::SbxProfile(name, output)),
        );
        // SBX features, switch before level. Smart Volume's Normal mode writes a level of 50 %, so it goes before the
        // level, which then wins; Loud and Night follow the level
        for (f, s) in SbxControl::ALL.into_iter().zip(self.sbx_effects) {
            let smart = f == SbxControl::SmartVolume;
            let (normal, special): (Vec<_>, Vec<_>) = self
                .smart_volume_mode
                .filter(|_| smart)
                .into_iter()
                .partition(|m| *m == SmartVolumeMode::Normal);
            v.extend(s.enabled.map(|x| A::SbxSwitch(f, x)));
            v.extend(normal.into_iter().map(A::SmartVolumeMode));
            v.extend(s.level.map(|x| A::SbxLevel(f, x)));
            v.extend(special.into_iter().map(A::SmartVolumeMode));
        }

        // SBX and Scout Mode exclude each other, so whichever is being switched on goes last
        let mut modes = [
            (ModeSwitch::Sbx, self.sbx),
            (ModeSwitch::ScoutMode, self.scout_mode),
        ];
        modes.sort_by_key(|(_, on)| *on == Some(true));
        for (which, on) in modes {
            v.extend(on.map(|x| A::ModeSwitch(which, x)));
        }

        // equalizer: a preset before single values, so a preamp or band given with it wins
        v.extend(self.eq.map(A::Eq));
        v.extend(
            self.eq_preset
                .clone()
                .map(|(name, output)| A::EqPreset(name, output)),
        );
        v.extend(self.eq_preamp.map(A::EqPreamp));
        v.extend(
            self.eq_bands
                .iter()
                .map(|(label, db)| A::EqBand(label.clone(), db.clone())),
        );

        v.extend(
            self.line_out_headphone_virtualization
                .map(A::LineOutHeadphoneVirtualization),
        );
        v
    }
}

fn hid(reports: Vec<HidReport>) -> Vec<Batch> {
    vec![Batch::Hid(reports)]
}

fn usb(requests: Vec<UsbRequest>) -> Vec<Batch> {
    vec![Batch::Usb(requests)]
}

/// The switch, then what was kept for the output switched to.
fn output_switch(o: Output, host: &mut dyn Host) -> Result<Vec<Batch>, ProtoError> {
    let restore = host.output_restore(o)?;
    let mut batches = hid(cmd::select_output(o));
    if let Some(s) = restore {
        let restore = memory::restore(&s)?;
        if !restore.is_empty() {
            batches.push(Batch::Hid(restore));
        }
    }
    Ok(batches)
}

impl Action {
    /// The Direct mode the G6 is left in by this action's `batches`, when they change it: `DirectMode` itself, and
    /// S/PDIF-out Direct going on when its batch turns Direct mode off too. `None` for everything else. (Linux's
    /// ALSA clock source follows it.)
    pub fn direct_mode_after(&self, batches: &[Batch]) -> Option<bool> {
        match self {
            Action::DirectMode(on) => Some(*on),
            Action::SpdifOutDirectMode(true) => {
                let off = cmd::direct_mode(false);
                batches
                    .iter()
                    .any(|b| matches!(b, Batch::Hid(r) if r.windows(off.len()).any(|w| w == off.as_slice())))
                    .then_some(false)
            }
            _ => None,
        }
    }

    /// One of the six speaker layout actions, which send nothing.
    pub fn is_speaker_layout(&self) -> bool {
        matches!(
            self,
            Action::SpeakersToStereo
                | Action::SpeakersTo5_1
                | Action::SpeakersTo7_1
                | Action::HeadphonesToStereo
                | Action::HeadphonesTo5_1
                | Action::HeadphonesTo7_1
        )
    }

    /// One of the volume and mute actions, which send USB Audio Control requests rather than HID reports.
    pub fn is_usb(&self) -> bool {
        use Action as A;
        matches!(
            self,
            A::PlaybackMute(_)
                | A::MixerPlaybackMute(_)
                | A::PlaybackVolume(_)
                | A::MixerMute(..)
                | A::MixerVolume(..)
                | A::RecordingMute(_)
                | A::MicRecordingVolume(_)
                | A::MicMonitoringMute(_)
                | A::MicMonitoringVolume(_)
        )
    }

    /// Checks the action's own values (band labels, gains, levels, colours, preset names) without asking or sending
    /// anything, so a command line can be refused before its first write. What only the G6 can tell (the output in
    /// use, Direct mode) is not checked here.
    pub fn check(&self) -> Result<(), ProtoError> {
        /// Answers every question without reading anything.
        struct Offline;
        impl Host for Offline {
            fn toggle_target(&mut self) -> Result<Output, ProtoError> {
                Ok(Output::Speakers)
            }
            fn current_output(&mut self) -> Output {
                Output::Headphones
            }
        }
        self.batches(&mut Offline).map(|_| ())
    }

    /// The batches this action sends, in order.
    pub fn batches(&self, host: &mut dyn Host) -> Result<Vec<Batch>, ProtoError> {
        use Action as A;
        Ok(match self {
            A::ToggleOutput => {
                let o = host.toggle_target()?;
                output_switch(o, host)?
            }
            A::SetOutput(o) => output_switch(*o, host)?,
            A::PlaybackMute(m) | A::MixerPlaybackMute(m) => usb(cmd::mute(AudioUnit::Playback, *m)),
            A::PlaybackVolume(v) => usb(cmd::volume(AudioUnit::Playback, v.percent, v.channels)?),
            A::SpeakersToStereo
            | A::SpeakersTo5_1
            | A::SpeakersTo7_1
            | A::HeadphonesToStereo
            | A::HeadphonesTo5_1
            // SBC changes the layout on the computer's side only; the G6 gets nothing but a re-send of the playback
            // volume it already has (g6-sbc-mit-a, "Speaker config"), so there is nothing to send
            | A::HeadphonesTo7_1 => Vec::new(),
            A::DirectMode(on) => hid(cmd::direct_mode(*on)),
            // the two Direct modes exclude each other: SBC switches Direct mode off right after, when it is on
            A::SpdifOutDirectMode(true) => {
                let direct_on = host.direct_mode_on()?;
                let mut r = cmd::spdif_direct(true);
                if direct_on == Some(true) {
                    r.extend(cmd::direct_mode(false));
                }
                hid(r)
            }
            A::SpdifOutDirectMode(false) => hid(cmd::spdif_direct(false)),
            A::DacFilter(f) => hid(cmd::dac_filter(*f)),
            A::DecoderMode(m) => hid(cmd::decoder(*m)),
            A::LightingDisable => hid(cmd::lighting_off()),
            A::LightingRgb([r, g, b]) => hid(cmd::static_colour(*r, *g, *b)?),
            A::LightingVolumeRing(lit) => hid(cmd::volume_ring(*lit)),
            A::MixerMute(unit, m) => usb(cmd::mute(*unit, *m)),
            A::MixerVolume(unit, v) => usb(cmd::volume(*unit, v.percent, v.channels)?),
            A::RecordingMute(m) => usb(cmd::mute(AudioUnit::RecordMic, *m)),
            A::MicRecordingVolume(v) => {
                usb(cmd::volume(AudioUnit::RecordMic, v.percent, v.channels)?)
            }
            A::MicBoost(db) => hid(cmd::mic_boost(*db)?),
            A::MicMonitoringMute(m) => usb(cmd::mute(AudioUnit::MonitorMic, *m)),
            A::MicMonitoringVolume(v) => {
                usb(cmd::volume(AudioUnit::MonitorMic, v.percent, v.channels)?)
            }
            A::NoiseReduction(on) => hid(cmd::noise_reduction(*on)),
            A::NoiseReductionLevel(p) => hid(cmd::noise_reduction_level(*p)?),
            A::Aec(on) => hid(cmd::echo_cancellation(*on)),
            A::MicSmartVolume(on) => hid(cmd::mic_smart_volume(*on)),
            A::MicEq(on) => hid(cmd::mic_eq(*on)),
            A::MicEqPreset(p) => hid(cmd::mic_eq_preset(*p)),
            A::SbxProfile(name, output) => {
                let output = match output {
                    Some(o) => *o,
                    None => host.known_output()?,
                };
                let mut v = Vec::new();
                for a in sbx_profiles::sbx_profile(name, output)?.actions() {
                    v.extend(a.batches(host)?);
                }
                v
            }
            A::VoiceMorph(on) => hid(cmd::voice_morph(*on)),
            A::VoiceMorphVoice(v) => hid(cmd::voice_morph_voice(*v)),
            A::SbxSwitch(f, on) => hid(cmd::sbx_switch(*f, *on)),
            A::SbxLevel(f, p) => hid(cmd::sbx_level(*f, *p)?),
            A::SmartVolumeMode(m) => hid(cmd::smart_volume_mode(*m)),
            A::ModeSwitch(which, on) => hid(cmd::mode_switch(*which, *on)),
            A::Eq(on) => hid(cmd::eq_switch(*on)),
            A::EqPreset(name, output) => {
                let output = match output {
                    Some(o) => *o,
                    None => host.known_output()?,
                };
                let (preamp, bands) = eq_presets::eq_preset_values(name, output)?;
                let mut v = hid(cmd::eq_preamp(preamp)?);
                for (label, db) in bands {
                    v.push(Batch::Hid(cmd::eq_band(label, db)?));
                }
                v
            }
            A::EqPreamp(db) => hid(cmd::eq_preamp(*db)?),
            A::EqBand(label, db) => {
                // the gain is read before the band is looked up
                let Some(db) = parse_float(db) else {
                    return refuse(format!("could not convert string to float: {}", quoted(db)));
                };
                hid(cmd::eq_band(label, db)?)
            }
            A::LineOutHeadphoneVirtualization(on) => hid(cmd::line_out_virtualization(*on)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Direct(Option<bool>);

    impl Host for Direct {
        fn toggle_target(&mut self) -> Result<Output, ProtoError> {
            Ok(Output::Speakers)
        }
        fn current_output(&mut self) -> Output {
            Output::Speakers
        }
        fn direct_mode_on(&mut self) -> Result<Option<bool>, ProtoError> {
            Ok(self.0)
        }
    }

    #[test]
    fn is_usb_says_which_actions_send_usb_requests() {
        use crate::model::{AudioUnit, Channels};
        let v = Volume {
            percent: 40,
            channels: Channels::default(),
        };
        let all = [
            Action::PlaybackMute(true),
            Action::MixerPlaybackMute(false),
            Action::PlaybackVolume(v),
            Action::MixerMute(AudioUnit::RecordMic, true),
            Action::MixerVolume(AudioUnit::MonitorMic, v),
            Action::RecordingMute(true),
            Action::MicRecordingVolume(v),
            Action::MicMonitoringMute(true),
            Action::MicMonitoringVolume(v),
            Action::SetOutput(Output::Headphones),
            Action::ToggleOutput,
            Action::SpeakersTo5_1,
            Action::DirectMode(true),
            Action::SpdifOutDirectMode(true),
            Action::Eq(true),
            Action::MicBoost(10),
            Action::LightingRgb([1, 2, 3]),
            Action::SbxProfile("GAMING".into(), None),
        ];
        for a in all {
            let usb = a
                .batches(&mut Direct(Some(true)))
                .map(|b| b.iter().any(|b| matches!(b, Batch::Usb(_))))
                .unwrap_or(false);
            assert_eq!(a.is_usb(), usb, "{a:?}");
        }
    }

    #[test]
    fn direct_mode_after_follows_what_the_batches_send() {
        let after = |a: Action, on: Option<bool>| {
            let b = a.batches(&mut Direct(on)).unwrap();
            a.direct_mode_after(&b)
        };
        assert_eq!(after(Action::DirectMode(true), None), Some(true));
        assert_eq!(after(Action::DirectMode(false), None), Some(false));
        // S/PDIF-out Direct turns Direct mode off only when it was on
        assert_eq!(
            after(Action::SpdifOutDirectMode(true), Some(true)),
            Some(false)
        );
        assert_eq!(after(Action::SpdifOutDirectMode(true), Some(false)), None);
        assert_eq!(after(Action::SpdifOutDirectMode(true), None), None);
        assert_eq!(after(Action::SpdifOutDirectMode(false), Some(true)), None);
        assert_eq!(after(Action::Eq(true), None), None);
    }

    #[test]
    fn check_refuses_bad_values_without_a_host() {
        assert!(Action::EqBand("1k".into(), "nope".into()).check().is_err());
        assert!(Action::EqBand("3k".into(), "1".into()).check().is_err());
        assert!(Action::EqBand("1k".into(), "-2.5".into()).check().is_ok());
        assert!(
            Action::EqPreset("NoSuchPreset".into(), None)
                .check()
                .is_err()
        );
        assert!(Action::ToggleOutput.check().is_ok());
        assert!(Action::SpdifOutDirectMode(true).check().is_ok());
    }

    #[test]
    fn smart_volume_normal_goes_before_the_level_and_the_others_after() {
        let order = |m| {
            let mut sbx_effects = [SbxSetting::default(); 5];
            sbx_effects[SbxControl::SmartVolume.index()].level = Some(70);
            Request {
                smart_volume_mode: Some(m),
                sbx_effects,
                ..Request::default()
            }
            .actions()
        };
        let level = Action::SbxLevel(SbxControl::SmartVolume, 70);
        let normal = SmartVolumeMode::Normal;
        assert_eq!(
            order(normal),
            [Action::SmartVolumeMode(normal), level.clone()]
        );
        let night = SmartVolumeMode::Night;
        assert_eq!(order(night), [level, Action::SmartVolumeMode(night)]);
    }

    #[test]
    fn both_direct_modes_on_is_a_conflict() {
        let mut r = Request {
            direct_mode: Some(true),
            spdif_out_direct_mode: Some(true),
            ..Request::default()
        };
        assert!(r.conflict().is_some());
        r.direct_mode = Some(false);
        assert!(r.conflict().is_none());
    }

    #[test]
    fn spdif_direct_on_turns_direct_off_only_when_known_on() {
        let reports = |d| match &Action::SpdifOutDirectMode(true)
            .batches(&mut Direct(d))
            .unwrap()[..]
        {
            [Batch::Hid(r)] => r.len(),
            other => panic!("{other:?}"),
        };
        assert_eq!(reports(Some(true)), 4);
        assert_eq!(reports(Some(false)), 2);
        assert_eq!(reports(None), 2);
        // Direct mode off is the switch alone
        let off = Action::DirectMode(false)
            .batches(&mut Direct(Some(true)))
            .unwrap();
        assert_eq!(off, vec![Batch::Hid(cmd::direct_mode(false))]);
    }
}
