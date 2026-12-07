//! The Windows sound settings the command line changes besides the G6 itself (`g6-osaudio`): default devices, ...
//! They go after the G6 writes; a dry run says what it would do and changes nothing.

use crate::args::Cli;
use crate::env::Env;
use crate::env::OS_NOT_AVAILABLE;
use crate::{CliError, Io};
use g6_osaudio::settings::{DefaultRole, SpeakerSetup};
use g6_osaudio::{Flow, OS_NAME};
use g6_proto::plan::Action;

fn done(r: Result<(), String>) -> Result<(), CliError> {
    r.map_err(CliError::Msg)
}

/// Applies every Windows setting given on the command line, in help order.
pub fn apply_os_settings(cli: &Cli, env: &mut dyn Env, io: &mut Io) -> Result<(), CliError> {
    crate::lighting_profiles::apply_store_changes(cli, env, io)?;
    if let Some(endpoint) = &cli.set_default_endpoint {
        let role = DefaultRole::from_name(&cli.set_default_endpoint_role)
            .expect("the parser only lets known roles through");
        let what = match role {
            DefaultRole::Device => "default device",
            DefaultRole::Communication => "default communication device",
            // macOS has one default role, which Both sets.
            DefaultRole::Both if cfg!(target_os = "macos") => "default device",
            DefaultRole::Both => "default device and default communication device",
        };
        if cli.dry_run {
            writeln!(
                io.out,
                "dry run: would make {endpoint} the {OS_NAME} {what}"
            )?;
        } else {
            done(env.set_default_endpoint(endpoint, role))?;
            writeln!(io.out, "{OS_NAME}: {endpoint} is now the {what}")?;
        }
    }
    let balances = [
        (cli.playback_balance, Flow::Playback, None),
        (
            cli.mixer_recording_line_in_balance,
            Flow::Recording,
            Some("Line In"),
        ),
        (
            cli.mixer_recording_external_mic_balance,
            Flow::Recording,
            Some("External Mic"),
        ),
        (
            cli.mixer_recording_spdif_in_balance,
            Flow::Recording,
            Some("SPDIF In"),
        ),
        (
            cli.mixer_recording_what_u_hear_balance,
            Flow::Recording,
            Some("What U Hear"),
        ),
    ];
    for (value, flow, endpoint) in balances {
        let Some(b) = value else { continue };
        let name = endpoint.unwrap_or("the G6 playback endpoint");
        if cli.dry_run {
            writeln!(
                io.out,
                "dry run: would set the {OS_NAME} balance of {name} to {b:+}"
            )?;
        } else {
            done(env.set_balance(flow, endpoint, b))?;
            writeln!(io.out, "{OS_NAME}: balance of {name} set to {b:+}")?;
        }
    }
    if let Some(which) = &cli.playback_speaker_test {
        let channel = (which != "all").then_some(which.as_str());
        if cli.dry_run {
            writeln!(
                io.out,
                "dry run: would play the speaker test ({which}) on the G6"
            )?;
        } else {
            report_steps(io, "speaker test", |report| {
                env.speaker_test(channel, report)
            })?;
        }
    }
    if cli.recording_voice_morph_test {
        if cli.dry_run {
            writeln!(
                io.out,
                "dry run: would record {VOICE_TEST_SECONDS} s from the G6's External Mic and play it back"
            )?;
        } else {
            report_steps(io, "voice test", |report| {
                env.voice_test(VOICE_TEST_SECONDS, report)
            })?;
        }
    }
    Ok(())
}

/// How long `--recording-voice-morph-test` records.
pub const VOICE_TEST_SECONDS: f64 = 3.0;

/// Runs `f`, printing each step it reports as `{what}: {step}`.
fn report_steps(
    io: &mut Io,
    what: &str,
    f: impl FnOnce(&mut dyn FnMut(&str)) -> Result<(), String>,
) -> Result<(), CliError> {
    let out = &mut *io.out;
    let mut failed = None;
    let r = f(&mut |step| {
        if let Err(e) = writeln!(out, "{what}: {step}") {
            failed.get_or_insert(e);
        }
    });
    done(r)?;
    match failed {
        Some(e) => Err(e.into()),
        None => Ok(()),
    }
}

/// What a speaker layout option says on macOS.
pub const MAC_NO_SPEAKER_SETUP: &str =
    "speaker layout: macOS shows the G6 as a stereo device, so there is no speaker setup to set.";

/// A speaker layout option: nothing goes to the G6 (SBC sends nothing either); Windows' speaker setup of the G6
/// playback endpoint is set instead. Where there is no Windows that is said and the run goes on, as before.
pub fn apply_speaker_layout(
    action: &Action,
    dry_run: bool,
    env: &mut dyn Env,
    io: &mut Io,
) -> Result<(), CliError> {
    use Action as A;
    let setup = match action {
        A::SpeakersToStereo | A::HeadphonesToStereo => SpeakerSetup::Stereo,
        A::SpeakersTo5_1 | A::HeadphonesTo5_1 => SpeakerSetup::FivePointOne,
        A::SpeakersTo7_1 | A::HeadphonesTo7_1 => SpeakerSetup::SevenPointOne,
        _ => return Ok(()),
    };
    let name = setup.name();
    writeln!(io.out, "speaker layout: nothing is sent to the G6")?;
    if cfg!(target_os = "macos") {
        // macOS shows the G6 as a stereo device: there is no speaker setup to set, so the run goes on.
        let _ = env;
        writeln!(io.out, "{MAC_NO_SPEAKER_SETUP}")?;
        return Ok(());
    }
    if dry_run {
        writeln!(
            io.out,
            "dry run: would set the {OS_NAME} speaker setup of the G6 playback endpoint to {name}"
        )?;
        return Ok(());
    }
    match env.set_speaker_setup(setup) {
        Ok(()) => writeln!(io.out, "{OS_NAME}: speaker setup set to {name}")?,
        Err(e) if e == OS_NOT_AVAILABLE => writeln!(
            io.out,
            "speaker layout: {e} Set it in the OS sound settings."
        )?,
        Err(e) => return Err(CliError::Msg(e)),
    }
    Ok(())
}

impl Cli {
    /// Drops every Windows setting (for [`Cli::needs_device`]).
    pub fn clear_os_settings(&mut self) {
        self.set_default_endpoint = None;
        self.lighting_profile_save = None;
        self.lighting_profile_delete = None;
        self.lighting_profile_list = false;
        self.playback_speaker_test = None;
        self.recording_voice_morph_test = false;
        self.playback_balance = None;
        self.mixer_recording_line_in_balance = None;
        self.mixer_recording_external_mic_balance = None;
        self.mixer_recording_spdif_in_balance = None;
        self.mixer_recording_what_u_hear_balance = None;
    }
}
