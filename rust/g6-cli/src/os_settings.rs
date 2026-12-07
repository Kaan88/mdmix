//! The Windows sound settings the command line changes besides the G6 itself (`g6-osaudio`): default devices, ...
//! They go after the G6 writes; a dry run says what it would do and changes nothing.

use crate::args::Cli;
use crate::env::Env;
use crate::env::OS_NOT_AVAILABLE;
use crate::{CliError, Io};
use g6_osaudio::Flow;
use g6_osaudio::settings::{DefaultRole, SpeakerSetup};
use g6_proto::plan::Action;

fn done(r: Result<(), String>) -> Result<(), CliError> {
    r.map_err(CliError::Msg)
}

/// Applies every Windows setting given on the command line, in help order.
pub fn apply_os_settings(cli: &Cli, env: &mut dyn Env, io: &mut Io) -> Result<(), CliError> {
    if let Some(endpoint) = &cli.set_default_endpoint {
        let role = DefaultRole::from_name(&cli.set_default_endpoint_role)
            .expect("the parser only lets known roles through");
        let what = match role {
            DefaultRole::Device => "default device",
            DefaultRole::Communication => "default communication device",
            DefaultRole::Both => "default device and default communication device",
        };
        if cli.dry_run {
            writeln!(io.out, "dry run: would make {endpoint} the Windows {what}")?;
        } else {
            done(env.set_default_endpoint(endpoint, role))?;
            writeln!(io.out, "Windows: {endpoint} is now the {what}")?;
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
                "dry run: would set the Windows balance of {name} to {b:+}"
            )?;
        } else {
            done(env.set_balance(flow, endpoint, b))?;
            writeln!(io.out, "Windows: balance of {name} set to {b:+}")?;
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
            let out = &mut *io.out;
            let mut failed = None;
            let r = env.speaker_test(channel, &mut |step| {
                if let Err(e) = writeln!(out, "speaker test: {step}") {
                    failed.get_or_insert(e);
                }
            });
            done(r)?;
            if let Some(e) = failed {
                return Err(e.into());
            }
        }
    }
    Ok(())
}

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
    if dry_run {
        writeln!(
            io.out,
            "dry run: would set the Windows speaker setup of the G6 playback endpoint to {name}"
        )?;
        return Ok(());
    }
    match env.set_speaker_setup(setup) {
        Ok(()) => writeln!(io.out, "Windows: speaker setup set to {name}")?,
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
        self.playback_speaker_test = None;
        self.playback_balance = None;
        self.mixer_recording_line_in_balance = None;
        self.mixer_recording_external_mic_balance = None;
        self.mixer_recording_spdif_in_balance = None;
        self.mixer_recording_what_u_hear_balance = None;
    }
}
