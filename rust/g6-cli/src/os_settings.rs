//! The Windows sound settings the command line changes besides the G6 itself (`g6-osaudio`): default devices, ...
//! They go after the G6 writes; a dry run says what it would do and changes nothing.

use crate::args::Cli;
use crate::env::Env;
use crate::{CliError, Io};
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
    Ok(())
}

impl Cli {
    /// Drops every Windows setting (for [`Cli::needs_device`]).
    pub fn clear_os_settings(&mut self) {
        self.set_default_endpoint = None;
    }
}
