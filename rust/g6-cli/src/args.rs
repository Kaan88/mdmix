//! The command line: every option with its value names, choices and default, and the help grouped by topic.
//! [`crate::argparse`] first reads the raw arguments (abbreviated flags, values that start with "-", the error text
//! of a bad value) and clap then fills in [`Cli`]. A repeated flag keeps its last value; `--eq-band` collects every
//! pair.

use clap::{ArgAction, CommandFactory, FromArgMatches, Parser};

use crate::argparse::Early;

use g6_proto::eq_presets::preset_ids;
use g6_proto::model::{
    Channels, DacFilter, DecoderMode, MicEqPreset, Output, SmartVolumeMode, VoiceMorphVoice,
};
use g6_proto::numtext::{float_text, parse_float, parse_int, quoted};
use g6_proto::params::EQ_BAND_LABELS;
use g6_proto::plan::{MixerSetting, Request, SbxSetting, Volume};
use g6_proto::sbx_profiles::profile_ids;

/// The version of this crate.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The program name shown in usage lines and errors.
pub const PROG: &str = "g6";

const GENERAL: &str = "General";
const PLAYBACK_HID: &str = "Playback device settings";
const PLAYBACK_AUDIO: &str = "Playback volume and speaker layout";
const DECODER: &str = "Decoder";
const LIGHTING: &str = "Lighting";
const MIXER: &str = "Mixer";
const RECORDING_HID: &str = "Recording device settings";
const RECORDING_AUDIO: &str = "Recording volume";
const SBX: &str = "SBX effects";
const EQUALIZER: &str = "Equalizer";
const PROFILES: &str = "Saved settings";
/// The heading of the default-device, balance and test-sound options, in this system's words. The volumes and mutes
/// are under their own headings and work on Windows, macOS and Linux; these options do not all work everywhere, and
/// the heading says where they do.
pub const WINDOWS: &str = if cfg!(target_os = "macos") {
    "macOS sound settings (the test sounds: Windows only)"
} else if cfg!(target_os = "linux") {
    "Default device and balance (Windows, macOS) and test sounds (Windows): not on Linux yet"
} else {
    "Windows sound settings (default device and balance also on macOS; not on Linux yet)"
};

const ED: [&str; 2] = ["Enabled", "Disabled"];
const CHANNELS: [&str; 3] = ["Both", "Left", "Right"];

// A whole number is read first and then checked against the allowed values, which an error names in full.
fn int_choice(s: &str, choices: impl Iterator<Item = i64> + Clone) -> Result<i64, String> {
    let v = any_int(s)?;
    if choices.clone().any(|c| c == v) {
        return Ok(v);
    }
    let names: Vec<String> = choices.map(|c| format!("'{c}'")).collect();
    Err(format!(
        "invalid choice: '{v}' (choose from {})",
        names.join(", ")
    ))
}

fn int_0_100(s: &str) -> Result<i64, String> {
    int_choice(s, 0..=100)
}

fn int_0_100_step_10(s: &str) -> Result<i64, String> {
    int_choice(s, (0..=100).step_by(10))
}

fn int_0_30_step_10(s: &str) -> Result<i64, String> {
    int_choice(s, (0..=30).step_by(10))
}

fn int_0_100_step_20(s: &str) -> Result<i64, String> {
    int_choice(s, (0..=100).step_by(20))
}

fn int_balance(s: &str) -> Result<i64, String> {
    let v = any_int(s)?;
    if (-100..=100).contains(&v) {
        Ok(v)
    } else {
        Err(format!("invalid balance: '{v}' (from -100 to 100)"))
    }
}

fn any_int(s: &str) -> Result<i64, String> {
    parse_int(s).ok_or_else(|| format!("invalid int value: {}", quoted(s)))
}

fn any_float(s: &str) -> Result<f64, String> {
    parse_float(s).ok_or_else(|| format!("invalid float value: {}", quoted(s)))
}

/// A time option: NaN and the infinities are refused.
fn seconds(s: &str) -> Result<f64, String> {
    let v = any_float(s)?;
    if v.is_finite() {
        Ok(v)
    } else {
        Err(format!(
            "must be a finite number of seconds, got {}",
            quoted(s)
        ))
    }
}

/// An effect period: [`seconds`] that are not negative (0 is the effect's default).
fn period_seconds(s: &str) -> Result<f64, String> {
    let v = seconds(s)?;
    if v < 0.0 {
        Err(format!("must be 0 or more seconds, got {}", quoted(s)))
    } else {
        Ok(v)
    }
}

fn filter_names() -> [&'static str; 4] {
    DacFilter::ALL.map(DacFilter::name)
}

fn mic_eq_preset_names() -> Vec<&'static str> {
    MicEqPreset::all().map(MicEqPreset::name).collect()
}

fn voice_morph_voice_names() -> Vec<&'static str> {
    VoiceMorphVoice::all().map(VoiceMorphVoice::name).collect()
}

fn voice_morph_voice_help() -> String {
    format!(
        "Choose the Voice Morph voice, heard while Voice Morph is on. VOICE is one of {}.",
        voice_morph_voice_names().join(", ")
    )
}

fn eq_band_help() -> String {
    format!(
        "Set one band to a gain in dB, e.g. --eq-band 1k -2.5; may be repeated. FREQ is one of {}.",
        EQ_BAND_LABELS.join(", ")
    )
}

fn eq_preset_help() -> String {
    format!(
        "Load a named equalizer preset (preamp and all ten bands), e.g. \"Rock\" or \"hip hop\". --eq-preamp and \
         --eq-band in the same command are applied afterwards. The curve for the output currently in use is taken, \
         as read from the G6. Presets: {}.",
        preset_ids().collect::<Vec<_>>().join(", ")
    )
}

fn sbx_profile_help() -> String {
    format!(
        "Load one of SBC's SBX profiles: the five SBX effects' switches and levels, the Smart Volume mode, Scout Mode and the SBX switch, e.g. \"Gaming\" or \"adventure and action\". The other --sbx-* options in the same command are applied afterwards. The settings for the output currently in use are taken, as read from the G6. Profiles: {}.",
        profile_ids().collect::<Vec<_>>().join(", ")
    )
}

/// One field per option, named after the flag, in the order the help lists them.
#[derive(Parser, Debug, Clone, Default)]
#[command(
    name = PROG,
    bin_name = PROG,
    override_usage = "g6 [OPTIONS]",
    about = "Control a Sound BlasterX G6 from the command line",
    version = VERSION,
    args_override_self = true,
    disable_version_flag = true,
    disable_help_flag = true
)]
pub struct Cli {
    #[arg(short = 'h', long, action = ArgAction::Help, help = "Print this help and exit.")]
    pub help: Option<bool>,

    // General
    #[arg(long, help_heading = GENERAL, action = ArgAction::SetTrue,
          help = "Show what would be sent instead of sending it. --status and --profile-save still read from the G6.")]
    pub dry_run: bool,
    #[arg(long, help_heading = GENERAL, action = ArgAction::SetTrue,
          help = "Also print the raw bytes that are sent (and any replies).")]
    pub debug: bool,
    #[arg(long, help_heading = GENERAL, action = ArgAction::Version,
          help = "Print the version and exit.")]
    pub version: Option<bool>,
    #[arg(long, help_heading = GENERAL, action = ArgAction::SetTrue,
          help = "Read the G6's state (read-only) and print it. This happens before any change given in the same \
                  command.")]
    pub status: bool,
    #[arg(long, help_heading = GENERAL, action = ArgAction::SetTrue,
          help = "With --status: print JSON instead of text.")]
    pub json: bool,

    // Playback device settings
    #[arg(long, help_heading = PLAYBACK_HID, action = ArgAction::SetTrue,
          help = "Flip between Speakers and Headphones, away from the output the G6 reports now (when the G6 can't be read, away from the one the previous --toggle-output chose). Like --set-output, it writes back the SBX switches and EQ kept for that output.")]
    pub toggle_output: bool,
    #[arg(long, help_heading = PLAYBACK_HID, value_name = "{Speakers|Headphones}",
          value_parser = ["Speakers", "Headphones"], hide_possible_values = true,
          help = "Select the sound output. As SBC does, the SBX switches and EQ of the output left are kept (in the per-user data folder, shared with g6-gui) and those kept for the output selected are written back after the switch; a dry run reads nothing and writes nothing back.")]
    pub set_output: Option<String>,
    #[arg(long, help_heading = PLAYBACK_HID, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true, help = "Turn Direct mode on or off. It bypasses SBX, Scout mode and the equalizer. The G6 reconnects on USB when it changes.")]
    pub playback_direct_mode: Option<String>,
    #[arg(long, help_heading = PLAYBACK_HID, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true, help = "Turn Direct mode for the S/PDIF output on or off.")]
    pub playback_spdif_out_direct_mode: Option<String>,
    #[arg(long, help_heading = PLAYBACK_HID,
          value_name = "{FAST_ROLL_OFF_MINIMUM_PHASE|SLOW_ROLL_OFF_MINIMUM_PHASE|FAST_ROLL_OFF_LINEAR_PHASE|SLOW_ROLL_OFF_LINEAR_PHASE}",
          value_parser = filter_names(), hide_possible_values = true,
          help = "Choose the DAC filter.")]
    pub playback_filter: Option<String>,
    #[arg(long, help_heading = PLAYBACK_HID, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true,
          help = "Let headphone virtualization also act on the line output.")]
    pub playback_line_out_headphone_virtualization: Option<String>,

    // Playback volume and speaker layout
    #[arg(long, help_heading = PLAYBACK_AUDIO, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true, help = "Mute or unmute playback (Enabled = muted).")]
    pub playback_mute: Option<String>,
    #[arg(long, help_heading = PLAYBACK_AUDIO, value_name = "{0..100}", value_parser = int_0_100,
          help = "Playback volume in percent.")]
    pub playback_volume: Option<i64>,
    #[arg(long, help_heading = PLAYBACK_AUDIO, value_name = "{Both|Left|Right}", value_parser = CHANNELS,
          default_value = "Both", hide_possible_values = true, hide_default_value = true,
          help = "Channels that --playback-volume applies to (default: both).")]
    pub playback_volume_channels: String,
    #[arg(long, help_heading = PLAYBACK_AUDIO, action = ArgAction::SetTrue, help = "Use stereo on the speaker output. Sends nothing to the G6 (SBC only re-sends the current playback volume, which changes nothing); on Windows it sets the speaker setup of the G6 playback endpoint (Sound control panel, Configure). Windows keeps one setup for the endpoint, so the speaker and headphone options set the same one.")]
    pub playback_speakers_to_stereo: bool,
    #[arg(long = "playback-speakers-to-5-1", help_heading = PLAYBACK_AUDIO, action = ArgAction::SetTrue,
          help = "Use 5.1 on the speaker output. Sends nothing to the G6 (SBC only re-sends the current playback volume, which changes nothing); on Windows it sets the speaker setup of the G6 playback endpoint (Sound control panel, Configure). Windows keeps one setup for the endpoint, so the speaker and headphone options set the same one.")]
    pub playback_speakers_to_5_1: bool,
    #[arg(long = "playback-speakers-to-7-1", help_heading = PLAYBACK_AUDIO, action = ArgAction::SetTrue,
          help = "Use 7.1 on the speaker output. Sends nothing to the G6 (SBC only re-sends the current playback volume, which changes nothing); on Windows it sets the speaker setup of the G6 playback endpoint (Sound control panel, Configure). Windows keeps one setup for the endpoint, so the speaker and headphone options set the same one.")]
    pub playback_speakers_to_7_1: bool,
    #[arg(long, help_heading = PLAYBACK_AUDIO, action = ArgAction::SetTrue,
          help = "Use stereo on the headphone output. Sends nothing to the G6 (SBC only re-sends the current playback volume, which changes nothing); on Windows it sets the speaker setup of the G6 playback endpoint (Sound control panel, Configure). Windows keeps one setup for the endpoint, so the speaker and headphone options set the same one.")]
    pub playback_headphones_to_stereo: bool,
    #[arg(long = "playback-headphones-to-5-1", help_heading = PLAYBACK_AUDIO, action = ArgAction::SetTrue,
          help = "Use 5.1 on the headphone output. Sends nothing to the G6 (SBC only re-sends the current playback volume, which changes nothing); on Windows it sets the speaker setup of the G6 playback endpoint (Sound control panel, Configure). Windows keeps one setup for the endpoint, so the speaker and headphone options set the same one.")]
    pub playback_headphones_to_5_1: bool,
    #[arg(long = "playback-headphones-to-7-1", help_heading = PLAYBACK_AUDIO, action = ArgAction::SetTrue,
          help = "Use 7.1 on the headphone output. Sends nothing to the G6 (SBC only re-sends the current playback volume, which changes nothing); on Windows it sets the speaker setup of the G6 playback endpoint (Sound control panel, Configure). Windows keeps one setup for the endpoint, so the speaker and headphone options set the same one.")]
    pub playback_headphones_to_7_1: bool,

    // Decoder
    #[arg(long, help_heading = DECODER, value_name = "{Normal|Full|Night}", value_parser = ["Normal", "Full", "Night"],
          hide_possible_values = true, help = "Choose the decoder mode.")]
    pub decoder_mode: Option<String>,

    // Lighting
    #[arg(long, help_heading = LIGHTING, action = ArgAction::SetTrue, help = "Switch the RGB lighting off.")]
    pub lighting_disable: bool,
    #[arg(long, help_heading = LIGHTING, num_args = 3, value_names = ["{0..255}", "{0..255}", "{0..255}"],
          value_parser = any_int, allow_hyphen_values = true,
          // given twice, the second colour replaces the first
          action = ArgAction::Set, help = "Switch the RGB lighting on with this colour (three values, each 0 to 255).")]
    pub lighting_rgb: Option<Vec<i64>>,
    #[arg(long, help_heading = LIGHTING, value_name = "{Enabled,Disabled}", value_parser = ED,
          hide_possible_values = true,
          help = "Turn the light ring around the volume knob on or off.")]
    pub lighting_volume_ring: Option<String>,
    #[arg(long, help_heading = LIGHTING, value_name = "{pulsate,cycle,music}",
          value_parser = ["pulsate", "cycle", "music"], hide_possible_values = true,
          help = "Animate the RGB light from this computer; the G6 cannot store an effect. The command keeps \
                  running until Ctrl+C or --lighting-effect-duration and then leaves the plain colour set. pulsate \
                  fades --lighting-rgb (default red) in and out, cycle walks round the colour wheel, music follows \
                  the loudness of the G6's output (Windows only) in the --lighting-rgb colour, or in changing \
                  colours without one.")]
    pub lighting_effect: Option<String>,
    #[arg(long, help_heading = LIGHTING, value_name = "SECONDS", value_parser = period_seconds,
          help = "Length of one round of the effect, in seconds. Defaults: pulsate 2, cycle 6, music colour \
                  change 12.")]
    pub lighting_effect_period: Option<f64>,
    #[arg(long, help_heading = LIGHTING, value_name = "SECONDS", value_parser = seconds,
          help = "Stop the effect after this many seconds (default: keep going until Ctrl+C).")]
    pub lighting_effect_duration: Option<f64>,
    #[arg(long, help_heading = LIGHTING, value_name = "NAME",
          help = "Apply a lighting profile saved with --lighting-profile-save; lighting options given on the command line are applied after it.")]
    pub lighting_profile: Option<String>,
    #[arg(long, help_heading = LIGHTING, value_name = "NAME",
          help = "Save the lighting options of this command (--lighting-rgb or --lighting-disable, --lighting-effect, --lighting-effect-period, --lighting-volume-ring) as a named profile in the per-user data folder (shared with g6-gui), replacing one of the same name; they are applied as well. A dry run saves nothing.")]
    pub lighting_profile_save: Option<String>,
    #[arg(long, help_heading = LIGHTING, value_name = "NAME", help = "Delete a saved lighting profile.")]
    pub lighting_profile_delete: Option<String>,
    #[arg(long, help_heading = LIGHTING, action = ArgAction::SetTrue,
          help = "List the saved lighting profiles and colour swatches.")]
    pub lighting_profile_list: bool,

    // Mixer
    #[arg(long, help_heading = MIXER, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true, help = "Mute or unmute the mixer's playback channel (Enabled = muted).")]
    pub mixer_playback_mute: Option<String>,
    #[arg(long, help_heading = MIXER, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true, help = "Mute or unmute line-in monitoring (Enabled = muted).")]
    pub mixer_monitoring_line_in_mute: Option<String>,
    #[arg(long, help_heading = MIXER, value_name = "{0|10|20|..|100}", value_parser = int_0_100_step_10,
          help = "Line-in monitoring volume in percent, in steps of 10.")]
    pub mixer_monitoring_line_in_volume: Option<i64>,
    #[arg(long, help_heading = MIXER, value_name = "{Both|Left|Right}", value_parser = CHANNELS,
          default_value = "Both", hide_possible_values = true, hide_default_value = true,
          help = "Channels that --mixer-monitoring-line-in-volume applies to (default: both).")]
    pub mixer_monitoring_line_in_volume_channels: String,
    #[arg(long, help_heading = MIXER, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true, help = "Mute or unmute external microphone monitoring (Enabled = muted).")]
    pub mixer_monitoring_external_mic_mute: Option<String>,
    #[arg(long, help_heading = MIXER, value_name = "{0|10|20|..|100}", value_parser = int_0_100_step_10,
          help = "External microphone monitoring volume in percent, in steps of 10.")]
    pub mixer_monitoring_external_mic_volume: Option<i64>,
    #[arg(long, help_heading = MIXER, value_name = "{Both|Left|Right}", value_parser = CHANNELS,
          default_value = "Both", hide_possible_values = true, hide_default_value = true,
          help = "Channels that --mixer-monitoring-external-mic-volume applies to (default: both).")]
    pub mixer_monitoring_external_mic_volume_channels: String,
    #[arg(long, help_heading = MIXER, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true, help = "Mute or unmute S/PDIF-in monitoring (Enabled = muted).")]
    pub mixer_monitoring_spdif_in_mute: Option<String>,
    #[arg(long, help_heading = MIXER, value_name = "{0|10|20|..|100}", value_parser = int_0_100_step_10,
          help = "S/PDIF-in monitoring volume in percent, in steps of 10.")]
    pub mixer_monitoring_spdif_in_volume: Option<i64>,
    #[arg(long, help_heading = MIXER, value_name = "{Both|Left|Right}", value_parser = CHANNELS,
          default_value = "Both", hide_possible_values = true, hide_default_value = true,
          help = "Channels that --mixer-monitoring-spdif-in-volume applies to (default: both).")]
    pub mixer_monitoring_spdif_in_volume_channels: String,
    #[arg(long, help_heading = MIXER, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true, help = "Mute or unmute line-in recording (Enabled = muted).")]
    pub mixer_recording_line_in_mute: Option<String>,
    #[arg(long, help_heading = MIXER, value_name = "{0|10|20|..|100}", value_parser = int_0_100_step_10,
          help = "Line-in recording volume in percent, in steps of 10.")]
    pub mixer_recording_line_in_volume: Option<i64>,
    #[arg(long, help_heading = MIXER, value_name = "{Both|Left|Right}", value_parser = CHANNELS,
          default_value = "Both", hide_possible_values = true, hide_default_value = true,
          help = "Channels that --mixer-recording-line-in-volume applies to (default: both).")]
    pub mixer_recording_line_in_volume_channels: String,
    #[arg(long, help_heading = MIXER, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true, help = "Mute or unmute external microphone recording (Enabled = muted).")]
    pub mixer_recording_external_mic_mute: Option<String>,
    #[arg(long, help_heading = MIXER, value_name = "{0|10|20|..|100}", value_parser = int_0_100_step_10,
          help = "External microphone recording volume in percent, in steps of 10.")]
    pub mixer_recording_external_mic_volume: Option<i64>,
    #[arg(long, help_heading = MIXER, value_name = "{Both|Left|Right}", value_parser = CHANNELS,
          default_value = "Both", hide_possible_values = true, hide_default_value = true,
          help = "Channels that --mixer-recording-external-mic-volume applies to (default: both).")]
    pub mixer_recording_external_mic_volume_channels: String,
    #[arg(long, help_heading = MIXER, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true, help = "Mute or unmute S/PDIF-in recording (Enabled = muted).")]
    pub mixer_recording_spdif_in_mute: Option<String>,
    #[arg(long, help_heading = MIXER, value_name = "{0|10|20|..|100}", value_parser = int_0_100_step_10,
          help = "S/PDIF-in recording volume in percent, in steps of 10.")]
    pub mixer_recording_spdif_in_volume: Option<i64>,
    #[arg(long, help_heading = MIXER, value_name = "{Both|Left|Right}", value_parser = CHANNELS,
          default_value = "Both", hide_possible_values = true, hide_default_value = true,
          help = "Channels that --mixer-recording-spdif-in-volume applies to (default: both).")]
    pub mixer_recording_spdif_in_volume_channels: String,
    #[arg(long, help_heading = MIXER, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true, help = "Mute or unmute recording of what you hear (Enabled = muted).")]
    pub mixer_recording_what_u_hear_mute: Option<String>,
    #[arg(long, help_heading = MIXER, value_name = "{0|10|20|..|100}", value_parser = int_0_100_step_10,
          help = "What-you-hear recording volume in percent, in steps of 10.")]
    pub mixer_recording_what_u_hear_volume: Option<i64>,
    #[arg(long, help_heading = MIXER, value_name = "{Both|Left|Right}", value_parser = CHANNELS,
          default_value = "Both", hide_possible_values = true, hide_default_value = true,
          help = "Channels that --mixer-recording-what-u-hear-volume applies to (default: both).")]
    pub mixer_recording_what_u_hear_volume_channels: String,

    // Recording device settings
    #[arg(long, help_heading = RECORDING_HID, value_name = "{0|10|20|30}", value_parser = int_0_30_step_10,
          help = "Microphone boost in dB.")]
    pub recording_mic_boost_db: Option<i64>,
    #[arg(long, help_heading = RECORDING_HID, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true, help = "Turn noise reduction on or off (SBC's Noise Reduction switch; the G6 shows Voice Clarity on while any microphone effect is on).")]
    pub recording_voice_clarity: Option<String>,
    #[arg(long, help_heading = RECORDING_HID, value_name = "{0|20|40|..|100}", value_parser = int_0_100_step_20,
          help = "Noise reduction strength in percent, in steps of 20.")]
    pub recording_voice_clarity_noise_reduction: Option<i64>,
    #[arg(long, help_heading = RECORDING_HID, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true,
          help = "Turn acoustic echo cancellation on or off.")]
    pub recording_voice_clarity_aec: Option<String>,
    #[arg(long, help_heading = RECORDING_HID, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true, help = "Turn the microphone smart volume on or off.")]
    pub recording_voice_clarity_smart_volume: Option<String>,
    #[arg(long, help_heading = RECORDING_HID, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true, help = "Turn the microphone equalizer on or off.")]
    pub recording_voice_clarity_mic_eq: Option<String>,
    #[arg(long, help_heading = RECORDING_HID,
          value_name = "{PRESET_1|PRESET_2|PRESET_3|PRESET_4|PRESET_5|PRESET_6|PRESET_7|PRESET_8|PRESET_9|PRESET_10|PRESET_DM_1}",
          value_parser = mic_eq_preset_names(), hide_possible_values = true,
          help = "Choose the microphone equalizer preset.")]
    pub recording_voice_clarity_mic_eq_preset: Option<String>,
    #[arg(long, help_heading = RECORDING_HID, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true, help = "Turn Voice Morph on or off (a running Sound Blaster Command can turn it back on).")]
    pub recording_voice_morph: Option<String>,
    #[arg(long, help_heading = RECORDING_HID, value_name = "VOICE",
          value_parser = voice_morph_voice_names(), hide_possible_values = true,
          help = voice_morph_voice_help())]
    pub recording_voice_morph_voice: Option<String>,

    // Recording volume
    #[arg(long, help_heading = RECORDING_AUDIO, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true, help = "Mute or unmute recording (Enabled = muted).")]
    pub recording_mute: Option<String>,
    #[arg(long, help_heading = RECORDING_AUDIO, value_name = "{0|10|20|..|100}", value_parser = int_0_100_step_10,
          help = "Microphone recording volume in percent, in steps of 10.")]
    pub recording_mic_recording_volume: Option<i64>,
    #[arg(long, help_heading = RECORDING_AUDIO, value_name = "{Both|Left|Right}", value_parser = CHANNELS,
          default_value = "Both", hide_possible_values = true, hide_default_value = true,
          help = "Channels that --recording-mic-recording-volume applies to (default: both).")]
    pub recording_mic_recording_volume_channels: String,
    #[arg(long, help_heading = RECORDING_AUDIO, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true, help = "Mute or unmute microphone monitoring (Enabled = muted).")]
    pub recording_mic_monitoring_mute: Option<String>,
    #[arg(long, help_heading = RECORDING_AUDIO, value_name = "{0|10|20|..|100}", value_parser = int_0_100_step_10,
          help = "Microphone monitoring volume in percent, in steps of 10.")]
    pub recording_mic_monitoring_volume: Option<i64>,
    #[arg(long, help_heading = RECORDING_AUDIO, value_name = "{Both|Left|Right}", value_parser = CHANNELS,
          default_value = "Both", hide_possible_values = true, hide_default_value = true,
          help = "Channels that --recording-mic-monitoring-volume applies to (default: both).")]
    pub recording_mic_monitoring_volume_channels: String,

    // SBX effects
    #[arg(long, help_heading = SBX, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true,
          help = "Turn the Surround effect on or off.")]
    pub sbx_surround: Option<String>,
    #[arg(long, help_heading = SBX, value_name = "{0..100}", value_parser = int_0_100,
          help = "Strength of the Surround effect, 0 to 100.")]
    pub sbx_surround_value: Option<i64>,
    #[arg(long, help_heading = SBX, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true,
          help = "Turn the Crystalizer effect on or off.")]
    pub sbx_crystalizer: Option<String>,
    #[arg(long, help_heading = SBX, value_name = "{0..100}", value_parser = int_0_100,
          help = "Strength of the Crystalizer effect, 0 to 100.")]
    pub sbx_crystalizer_value: Option<i64>,
    #[arg(long, help_heading = SBX, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true,
          help = "Turn the Bass effect on or off.")]
    pub sbx_bass: Option<String>,
    #[arg(long, help_heading = SBX, value_name = "{0..100}", value_parser = int_0_100,
          help = "Strength of the Bass effect, 0 to 100.")]
    pub sbx_bass_value: Option<i64>,
    #[arg(long, help_heading = SBX, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true,
          help = "Turn the Smart Volume effect on or off.")]
    pub sbx_smart_volume: Option<String>,
    #[arg(long, help_heading = SBX, value_name = "{0..100}", value_parser = int_0_100,
          help = "Level of the Smart Volume effect, 0 to 100.")]
    pub sbx_smart_volume_value: Option<i64>,
    #[arg(long, help_heading = SBX, value_name = "{Night|Loud|Normal}", value_parser = ["Night", "Loud", "Normal"],
          hide_possible_values = true,
          help = "Use a Smart Volume preset instead of a level; takes precedence over --sbx-smart-volume-value. Normal goes back to a level: 50, or --sbx-smart-volume-value when given.")]
    pub sbx_smart_volume_special_value: Option<String>,
    #[arg(long, help_heading = SBX, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true,
          help = "Turn the Dialog+ effect on or off.")]
    pub sbx_dialog_plus: Option<String>,
    #[arg(long, help_heading = SBX, value_name = "{0..100}", value_parser = int_0_100,
          help = "Strength of the Dialog+ effect, 0 to 100.")]
    pub sbx_dialog_plus_value: Option<i64>,
    #[arg(long, help_heading = SBX, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true,
          help = "Main SBX switch. Cannot be on together with Scout mode. Turning SBX off also turns the equalizer off: the G6 runs the equalizer on the SBX processor.")]
    pub sbx: Option<String>,
    #[arg(long, help_heading = SBX, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true, help = "Turn Scout mode on or off. Cannot be on together with SBX.")]
    pub scout_mode: Option<String>,
    #[arg(long, help_heading = SBX, value_name = "NAME", help = sbx_profile_help())]
    pub sbx_profile: Option<String>,
    #[arg(long, help_heading = SBX, value_name = "{Speakers,Headphones}",
          value_parser = ["Speakers", "Headphones"], hide_possible_values = true,
          help = "Take the profile's settings for this output instead of the one in use.")]
    pub sbx_profile_output: Option<String>,

    // Equalizer
    #[arg(long, help_heading = EQUALIZER, value_name = "{Enabled|Disabled}", value_parser = ED,
          hide_possible_values = true, help = "Turn the equalizer on or off. Turning it on also turns SBX on. Direct mode bypasses it.")]
    pub eq: Option<String>,
    #[arg(long, help_heading = EQUALIZER, value_name = "DB", value_parser = any_float,
          help = "Equalizer preamp gain in dB.")]
    pub eq_preamp: Option<f64>,
    #[arg(long, help_heading = EQUALIZER, num_args = 2, value_names = ["FREQ", "DB"],
          action = ArgAction::Append, allow_hyphen_values = true, help = eq_band_help())]
    /// Every FREQ DB pair given, flattened (clap's derive can't keep them grouped; each `--eq-band` takes exactly
    /// two values, so pairs are recovered two by two).
    pub eq_band: Option<Vec<String>>,
    #[arg(long, help_heading = EQUALIZER, value_name = "NAME",
          help = eq_preset_help())]
    pub eq_preset: Option<String>,
    #[arg(long, help_heading = EQUALIZER, value_name = "{Speakers,Headphones}",
          value_parser = ["Speakers", "Headphones"], hide_possible_values = true,
          help = "Take the preset's curve for this output instead of the one in use.")]
    pub eq_preset_output: Option<String>,

    // Windows sound settings
    #[arg(long, help_heading = WINDOWS, value_name = "ENDPOINT",
          help = "Make a G6 endpoint the Windows default device and/or default communication device of its direction (as the Sound control panel's \"Set as Default\" does). ENDPOINT is the endpoint's name without the device part: Speakers, External Mic, SPDIF In, What U Hear or Line In. --status shows the current ones.")]
    pub set_default_endpoint: Option<String>,
    #[arg(long, help_heading = WINDOWS, value_name = "{Device|Communication|Both}",
          value_parser = ["Device", "Communication", "Both"], hide_possible_values = true, default_value = "Both",
          help = "Which default --set-default-endpoint sets.")]
    pub set_default_endpoint_role: String,

    #[arg(long, help_heading = WINDOWS, value_name = "{-100..100}", value_parser = int_balance, allow_hyphen_values = true,
          help = "Left/right balance of the G6 playback endpoint (the default one when it is a G6, else the first) in Windows (-100 left only, 0 centred, 100 right only); --status shows it.")]
    pub playback_balance: Option<i64>,
    #[arg(long, help_heading = WINDOWS, value_name = "{-100..100}", value_parser = int_balance, allow_hyphen_values = true,
          help = "Left/right balance of Line In in Windows (-100 left only, 0 centred, 100 right only); --status shows it.")]
    pub mixer_recording_line_in_balance: Option<i64>,
    #[arg(long, help_heading = WINDOWS, value_name = "{-100..100}", value_parser = int_balance, allow_hyphen_values = true,
          help = "Left/right balance of External Mic in Windows (-100 left only, 0 centred, 100 right only); --status shows it.")]
    pub mixer_recording_external_mic_balance: Option<i64>,
    #[arg(long, help_heading = WINDOWS, value_name = "{-100..100}", value_parser = int_balance, allow_hyphen_values = true,
          help = "Left/right balance of SPDIF In in Windows (-100 left only, 0 centred, 100 right only); --status shows it.")]
    pub mixer_recording_spdif_in_balance: Option<i64>,
    #[arg(long, help_heading = WINDOWS, value_name = "{-100..100}", value_parser = int_balance, allow_hyphen_values = true,
          help = "Left/right balance of What U Hear in Windows (-100 left only, 0 centred, 100 right only); --status shows it.")]
    pub mixer_recording_what_u_hear_balance: Option<i64>,

    #[arg(long, help_heading = WINDOWS, value_name = "{all|FL|FR|C|LFE|BL|BR|SL|SR}",
          value_parser = ["all", "FL", "FR", "C", "LFE", "BL", "BR", "SL", "SR"], hide_possible_values = true,
          help = "Play a short burst of noise through the G6 playback endpoint on one channel, or on each channel of the current Windows speaker setup in turn (all), about 1.3 s per channel, at the Windows volume. Played by this program (WASAPI shared mode); nothing is sent to the G6.")]
    pub playback_speaker_test: Option<String>,
    #[arg(long, help_heading = WINDOWS, action = ArgAction::SetTrue,
          help = "Hear your microphone as others do (SBC's Voice Morph \"Test\"): record 3 s from the G6's External Mic, then play it back through the G6. The G6 applies its microphone effects, Voice Morph among them, before the sound reaches the computer, so the playback carries them. Nothing is sent to the G6.")]
    pub recording_voice_morph_test: bool,

    // Saved settings
    #[arg(long, help_heading = PROFILES, value_name = "FILE",
          help = "Read the G6's settings and store them in FILE.")]
    pub profile_save: Option<String>,
    #[arg(long, help_heading = PROFILES, value_name = "FILE",
          help = "Apply the settings stored in FILE; settings given on the command line are applied after them.")]
    pub profile_load: Option<String>,
}

/// The clap command.
pub fn command() -> clap::Command {
    Cli::command()
}

/// Why [`parse`] gave no [`Cli`].
#[derive(Debug)]
pub enum ParseError {
    /// clap's help or version display.
    Clap(clap::Error),
    /// A usage error: report this message on stderr and exit with 2.
    Usage(String),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::Clap(e) => write!(f, "{e}"),
            ParseError::Usage(m) => write!(f, "error: {m}"),
        }
    }
}

/// The clap ids in the order the options are read: help first, `--version` after `--debug`.
fn registration_order() -> Vec<&'static str> {
    let mut order = vec!["help"];
    for (dest, _) in Cli::default().py_values() {
        order.push(dest);
        if dest == "debug" {
            order.push("version");
        }
    }
    order
}

/// Parse `argv` (without the program name).
pub fn parse(argv: &[String]) -> Result<Cli, ParseError> {
    let mut cmd = command();
    cmd.build();
    let spelled = match crate::argparse::read(&cmd, &registration_order(), argv) {
        Ok(spelled) => spelled,
        Err(Early::Help) => vec!["--help".into()],
        Err(Early::Version) => vec!["--version".into()],
        Err(Early::Usage(m)) => return Err(ParseError::Usage(m)),
    };
    let matches = cmd
        .try_get_matches_from_mut(std::iter::once(PROG.to_string()).chain(spelled))
        .map_err(ParseError::Clap)?;
    Cli::from_arg_matches(&matches).map_err(|e| ParseError::Clap(e.format(&mut cmd)))
}

/// The help text.
pub fn render_help() -> String {
    command().render_help().to_string()
}

/// Settings that only change how an action runs; not an action on their own.
const NON_ACTION: [&str; 8] = [
    "dry_run",
    "debug",
    "json",
    "lighting_effect_period",
    "lighting_effect_duration",
    "eq_preset_output",
    "sbx_profile_output",
    "set_default_endpoint_role",
];

fn to_bool(s: &str) -> bool {
    // the parser only lets "Enabled" and "Disabled" through
    s == "Enabled"
}

fn channels(s: &str) -> Channels {
    Channels::from_name(s).expect("the parser only lets known channels through")
}

impl Cli {
    /// Every option's name and its value as text (`None` when not given, `True`/`False` for switches), in help order.
    pub fn py_values(&self) -> Vec<(&'static str, String)> {
        let none = || "None".to_string();
        let s = |v: &Option<String>| v.as_deref().map_or_else(none, quoted);
        let i = |v: &Option<i64>| v.map_or_else(none, |v| v.to_string());
        let f = |v: &Option<f64>| v.map_or_else(none, float_text);
        let b = |v: bool| if v { "True" } else { "False" }.to_string();
        let list = |items: Vec<String>| format!("[{}]", items.join(", "));
        let rgb = self
            .lighting_rgb
            .as_ref()
            .map_or_else(none, |v| list(v.iter().map(i64::to_string).collect()));
        let bands = self.eq_band.as_ref().map_or_else(none, |v| {
            list(
                v.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| list(pair.iter().map(|x| quoted(x)).collect()))
                    .collect(),
            )
        });
        vec![
            ("dry_run", b(self.dry_run)),
            ("debug", b(self.debug)),
            ("status", b(self.status)),
            ("json", b(self.json)),
            ("toggle_output", b(self.toggle_output)),
            ("set_output", s(&self.set_output)),
            ("playback_mute", s(&self.playback_mute)),
            ("playback_volume", i(&self.playback_volume)),
            (
                "playback_volume_channels",
                quoted(&self.playback_volume_channels),
            ),
            (
                "playback_speakers_to_stereo",
                b(self.playback_speakers_to_stereo),
            ),
            ("playback_speakers_to_5_1", b(self.playback_speakers_to_5_1)),
            ("playback_speakers_to_7_1", b(self.playback_speakers_to_7_1)),
            (
                "playback_headphones_to_stereo",
                b(self.playback_headphones_to_stereo),
            ),
            (
                "playback_headphones_to_5_1",
                b(self.playback_headphones_to_5_1),
            ),
            (
                "playback_headphones_to_7_1",
                b(self.playback_headphones_to_7_1),
            ),
            ("playback_direct_mode", s(&self.playback_direct_mode)),
            (
                "playback_spdif_out_direct_mode",
                s(&self.playback_spdif_out_direct_mode),
            ),
            ("playback_filter", s(&self.playback_filter)),
            (
                "playback_line_out_headphone_virtualization",
                s(&self.playback_line_out_headphone_virtualization),
            ),
            ("decoder_mode", s(&self.decoder_mode)),
            ("lighting_disable", b(self.lighting_disable)),
            ("lighting_rgb", rgb),
            ("lighting_volume_ring", s(&self.lighting_volume_ring)),
            ("lighting_effect", s(&self.lighting_effect)),
            ("lighting_effect_period", f(&self.lighting_effect_period)),
            (
                "lighting_effect_duration",
                f(&self.lighting_effect_duration),
            ),
            ("lighting_profile", s(&self.lighting_profile)),
            ("lighting_profile_save", s(&self.lighting_profile_save)),
            ("lighting_profile_delete", s(&self.lighting_profile_delete)),
            ("lighting_profile_list", b(self.lighting_profile_list)),
            ("mixer_playback_mute", s(&self.mixer_playback_mute)),
            (
                "mixer_monitoring_line_in_mute",
                s(&self.mixer_monitoring_line_in_mute),
            ),
            (
                "mixer_monitoring_line_in_volume",
                i(&self.mixer_monitoring_line_in_volume),
            ),
            (
                "mixer_monitoring_line_in_volume_channels",
                quoted(&self.mixer_monitoring_line_in_volume_channels),
            ),
            (
                "mixer_monitoring_external_mic_mute",
                s(&self.mixer_monitoring_external_mic_mute),
            ),
            (
                "mixer_monitoring_external_mic_volume",
                i(&self.mixer_monitoring_external_mic_volume),
            ),
            (
                "mixer_monitoring_external_mic_volume_channels",
                quoted(&self.mixer_monitoring_external_mic_volume_channels),
            ),
            (
                "mixer_monitoring_spdif_in_mute",
                s(&self.mixer_monitoring_spdif_in_mute),
            ),
            (
                "mixer_monitoring_spdif_in_volume",
                i(&self.mixer_monitoring_spdif_in_volume),
            ),
            (
                "mixer_monitoring_spdif_in_volume_channels",
                quoted(&self.mixer_monitoring_spdif_in_volume_channels),
            ),
            (
                "mixer_recording_line_in_mute",
                s(&self.mixer_recording_line_in_mute),
            ),
            (
                "mixer_recording_line_in_volume",
                i(&self.mixer_recording_line_in_volume),
            ),
            (
                "mixer_recording_line_in_volume_channels",
                quoted(&self.mixer_recording_line_in_volume_channels),
            ),
            (
                "mixer_recording_external_mic_mute",
                s(&self.mixer_recording_external_mic_mute),
            ),
            (
                "mixer_recording_external_mic_volume",
                i(&self.mixer_recording_external_mic_volume),
            ),
            (
                "mixer_recording_external_mic_volume_channels",
                quoted(&self.mixer_recording_external_mic_volume_channels),
            ),
            (
                "mixer_recording_spdif_in_mute",
                s(&self.mixer_recording_spdif_in_mute),
            ),
            (
                "mixer_recording_spdif_in_volume",
                i(&self.mixer_recording_spdif_in_volume),
            ),
            (
                "mixer_recording_spdif_in_volume_channels",
                quoted(&self.mixer_recording_spdif_in_volume_channels),
            ),
            (
                "mixer_recording_what_u_hear_mute",
                s(&self.mixer_recording_what_u_hear_mute),
            ),
            (
                "mixer_recording_what_u_hear_volume",
                i(&self.mixer_recording_what_u_hear_volume),
            ),
            (
                "mixer_recording_what_u_hear_volume_channels",
                quoted(&self.mixer_recording_what_u_hear_volume_channels),
            ),
            ("recording_mute", s(&self.recording_mute)),
            (
                "recording_mic_recording_volume",
                i(&self.recording_mic_recording_volume),
            ),
            (
                "recording_mic_recording_volume_channels",
                quoted(&self.recording_mic_recording_volume_channels),
            ),
            ("recording_mic_boost_db", i(&self.recording_mic_boost_db)),
            (
                "recording_mic_monitoring_mute",
                s(&self.recording_mic_monitoring_mute),
            ),
            (
                "recording_mic_monitoring_volume",
                i(&self.recording_mic_monitoring_volume),
            ),
            (
                "recording_mic_monitoring_volume_channels",
                quoted(&self.recording_mic_monitoring_volume_channels),
            ),
            ("recording_voice_clarity", s(&self.recording_voice_clarity)),
            (
                "recording_voice_clarity_noise_reduction",
                i(&self.recording_voice_clarity_noise_reduction),
            ),
            (
                "recording_voice_clarity_aec",
                s(&self.recording_voice_clarity_aec),
            ),
            (
                "recording_voice_clarity_smart_volume",
                s(&self.recording_voice_clarity_smart_volume),
            ),
            (
                "recording_voice_clarity_mic_eq",
                s(&self.recording_voice_clarity_mic_eq),
            ),
            (
                "recording_voice_clarity_mic_eq_preset",
                s(&self.recording_voice_clarity_mic_eq_preset),
            ),
            ("recording_voice_morph", s(&self.recording_voice_morph)),
            (
                "recording_voice_morph_voice",
                s(&self.recording_voice_morph_voice),
            ),
            ("sbx_surround", s(&self.sbx_surround)),
            ("sbx_surround_value", i(&self.sbx_surround_value)),
            ("sbx_crystalizer", s(&self.sbx_crystalizer)),
            ("sbx_crystalizer_value", i(&self.sbx_crystalizer_value)),
            ("sbx_bass", s(&self.sbx_bass)),
            ("sbx_bass_value", i(&self.sbx_bass_value)),
            ("sbx_smart_volume", s(&self.sbx_smart_volume)),
            ("sbx_smart_volume_value", i(&self.sbx_smart_volume_value)),
            (
                "sbx_smart_volume_special_value",
                s(&self.sbx_smart_volume_special_value),
            ),
            ("sbx_dialog_plus", s(&self.sbx_dialog_plus)),
            ("sbx_dialog_plus_value", i(&self.sbx_dialog_plus_value)),
            ("sbx", s(&self.sbx)),
            ("scout_mode", s(&self.scout_mode)),
            ("sbx_profile", s(&self.sbx_profile)),
            ("sbx_profile_output", s(&self.sbx_profile_output)),
            ("eq", s(&self.eq)),
            ("eq_preamp", f(&self.eq_preamp)),
            ("eq_band", bands),
            ("eq_preset", s(&self.eq_preset)),
            ("set_default_endpoint", s(&self.set_default_endpoint)),
            (
                "set_default_endpoint_role",
                quoted(&self.set_default_endpoint_role),
            ),
            ("playback_balance", i(&self.playback_balance)),
            (
                "mixer_recording_line_in_balance",
                i(&self.mixer_recording_line_in_balance),
            ),
            (
                "mixer_recording_external_mic_balance",
                i(&self.mixer_recording_external_mic_balance),
            ),
            (
                "mixer_recording_spdif_in_balance",
                i(&self.mixer_recording_spdif_in_balance),
            ),
            (
                "mixer_recording_what_u_hear_balance",
                i(&self.mixer_recording_what_u_hear_balance),
            ),
            ("playback_speaker_test", s(&self.playback_speaker_test)),
            (
                "recording_voice_morph_test",
                b(self.recording_voice_morph_test),
            ),
            ("profile_save", s(&self.profile_save)),
            ("profile_load", s(&self.profile_load)),
            ("eq_preset_output", s(&self.eq_preset_output)),
        ]
    }

    /// Whether anything is asked for besides options that only change how it is done.
    pub fn has_action(&self) -> bool {
        self.py_values().into_iter().any(|(name, value)| {
            value != "None"
                && value != "False"
                && !NON_ACTION.contains(&name)
                && !name.ends_with("_channels")
        })
    }

    /// The device changes requested, for [`Request::actions`].
    pub fn to_request(&self) -> Request {
        let b = |v: &Option<String>| v.as_deref().map(to_bool);
        let vol = |v: Option<i64>, ch: &str| {
            v.map(|percent| Volume {
                percent,
                channels: channels(ch),
            })
        };
        let mixer = |mute: &Option<String>, v: Option<i64>, ch: &str| MixerSetting {
            mute: b(mute),
            volume: vol(v, ch),
        };
        let sbx = |on: &Option<String>, level: Option<i64>| SbxSetting {
            enabled: b(on),
            level,
        };
        Request {
            toggle_output: self.toggle_output,
            set_output: self.set_output.as_deref().and_then(Output::from_name),
            playback_mute: b(&self.playback_mute),
            playback_volume: vol(self.playback_volume, &self.playback_volume_channels),
            speakers_to_stereo: self.playback_speakers_to_stereo,
            speakers_to_5_1: self.playback_speakers_to_5_1,
            speakers_to_7_1: self.playback_speakers_to_7_1,
            headphones_to_stereo: self.playback_headphones_to_stereo,
            headphones_to_5_1: self.playback_headphones_to_5_1,
            headphones_to_7_1: self.playback_headphones_to_7_1,
            direct_mode: b(&self.playback_direct_mode),
            spdif_out_direct_mode: b(&self.playback_spdif_out_direct_mode),
            dac_filter: self
                .playback_filter
                .as_deref()
                .and_then(DacFilter::from_name),
            decoder_mode: self
                .decoder_mode
                .as_deref()
                .and_then(DecoderMode::from_name),
            lighting_disable: self.lighting_disable,
            lighting_rgb: self.lighting_rgb.as_ref().map(|v| [v[0], v[1], v[2]]),
            lighting_volume_ring: b(&self.lighting_volume_ring),
            mixer_playback_mute: b(&self.mixer_playback_mute),
            mixer: [
                mixer(
                    &self.mixer_monitoring_line_in_mute,
                    self.mixer_monitoring_line_in_volume,
                    &self.mixer_monitoring_line_in_volume_channels,
                ),
                mixer(
                    &self.mixer_monitoring_external_mic_mute,
                    self.mixer_monitoring_external_mic_volume,
                    &self.mixer_monitoring_external_mic_volume_channels,
                ),
                mixer(
                    &self.mixer_monitoring_spdif_in_mute,
                    self.mixer_monitoring_spdif_in_volume,
                    &self.mixer_monitoring_spdif_in_volume_channels,
                ),
                mixer(
                    &self.mixer_recording_line_in_mute,
                    self.mixer_recording_line_in_volume,
                    &self.mixer_recording_line_in_volume_channels,
                ),
                mixer(
                    &self.mixer_recording_external_mic_mute,
                    self.mixer_recording_external_mic_volume,
                    &self.mixer_recording_external_mic_volume_channels,
                ),
                mixer(
                    &self.mixer_recording_spdif_in_mute,
                    self.mixer_recording_spdif_in_volume,
                    &self.mixer_recording_spdif_in_volume_channels,
                ),
                mixer(
                    &self.mixer_recording_what_u_hear_mute,
                    self.mixer_recording_what_u_hear_volume,
                    &self.mixer_recording_what_u_hear_volume_channels,
                ),
            ],
            recording_mute: b(&self.recording_mute),
            mic_recording_volume: vol(
                self.recording_mic_recording_volume,
                &self.recording_mic_recording_volume_channels,
            ),
            mic_boost_db: self.recording_mic_boost_db,
            mic_monitoring_mute: b(&self.recording_mic_monitoring_mute),
            mic_monitoring_volume: vol(
                self.recording_mic_monitoring_volume,
                &self.recording_mic_monitoring_volume_channels,
            ),
            noise_reduction: b(&self.recording_voice_clarity),
            noise_reduction_level: self.recording_voice_clarity_noise_reduction,
            aec: b(&self.recording_voice_clarity_aec),
            mic_smart_volume: b(&self.recording_voice_clarity_smart_volume),
            mic_eq: b(&self.recording_voice_clarity_mic_eq),
            mic_eq_preset: self
                .recording_voice_clarity_mic_eq_preset
                .as_deref()
                .and_then(MicEqPreset::from_name),
            sbx_profile: self.sbx_profile.clone().map(|id| {
                let output = self
                    .sbx_profile_output
                    .as_deref()
                    .and_then(Output::from_name);
                (id, output)
            }),
            voice_morph: b(&self.recording_voice_morph),
            voice_morph_voice: self
                .recording_voice_morph_voice
                .as_deref()
                .and_then(VoiceMorphVoice::from_name),
            sbx_effects: [
                sbx(&self.sbx_surround, self.sbx_surround_value),
                sbx(&self.sbx_crystalizer, self.sbx_crystalizer_value),
                sbx(&self.sbx_bass, self.sbx_bass_value),
                sbx(&self.sbx_smart_volume, self.sbx_smart_volume_value),
                sbx(&self.sbx_dialog_plus, self.sbx_dialog_plus_value),
            ],
            smart_volume_mode: self
                .sbx_smart_volume_special_value
                .as_deref()
                .and_then(SmartVolumeMode::from_name),
            sbx: b(&self.sbx),
            scout_mode: b(&self.scout_mode),
            eq: b(&self.eq),
            eq_preset: self.eq_preset.clone().map(|id| {
                let output = self.eq_preset_output.as_deref().and_then(Output::from_name);
                (id, output)
            }),
            eq_preamp: self.eq_preamp,
            eq_bands: self
                .eq_band
                .iter()
                .flat_map(|v| v.as_chunks::<2>().0)
                .map(|[freq, db]| (freq.clone(), db.clone()))
                .collect(),
            line_out_headphone_virtualization: b(&self.playback_line_out_headphone_virtualization),
        }
    }
}
