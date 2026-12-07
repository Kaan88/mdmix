//! The Windows sound settings the command line changes besides the G6 itself (`g6-osaudio`): default devices, ...
//! They go after the G6 writes; a dry run says what it would do and changes nothing.

use crate::args::Cli;
use crate::env::Env;
use crate::{CliError, Io};
use g6_osaudio::Flow;
use g6_osaudio::settings::DefaultRole;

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
    Ok(())
}

impl Cli {
    /// Drops every Windows setting (for [`Cli::needs_device`]).
    pub fn clear_os_settings(&mut self) {
        self.set_default_endpoint = None;
        self.playback_balance = None;
        self.mixer_recording_line_in_balance = None;
        self.mixer_recording_external_mic_balance = None;
        self.mixer_recording_spdif_in_balance = None;
        self.mixer_recording_what_u_hear_balance = None;
    }
}
