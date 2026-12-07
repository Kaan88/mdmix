//! The `g6` command line. The device sits behind [`transport::Transport`] and the rest of the system behind
//! [`env::Env`], so the whole flow runs in tests without a G6.

#![forbid(unsafe_code)]

pub mod argparse;
pub mod args;
pub mod env;
pub mod hid_transport;
pub mod lighting_profiles;
pub mod os_settings;
pub mod os_volume;
pub mod profile;
pub mod pyval;
pub mod run;
pub mod status_fmt;
pub mod transport;

use std::fmt;
use std::io::{self, Write};

use g6_proto::wire::ProtoError;

pub use args::VERSION;

/// Why a run stopped early.
#[derive(Debug)]
pub enum CliError {
    /// Exit with this code; whatever there was to say has been said (`--help`, usage errors).
    Exit(i32),
    /// Print `error: {message}` and exit with 1.
    Msg(String),
}

impl CliError {
    pub fn msg(text: impl Into<String>) -> Self {
        CliError::Msg(text.into())
    }

    /// The process exit code.
    pub fn code(&self) -> i32 {
        match self {
            CliError::Exit(code) => *code,
            CliError::Msg(_) => 1,
        }
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CliError::Exit(code) => write!(f, "exit {code}"),
            CliError::Msg(m) => f.write_str(m),
        }
    }
}

impl From<io::Error> for CliError {
    fn from(e: io::Error) -> Self {
        CliError::Msg(e.to_string())
    }
}

impl From<ProtoError> for CliError {
    fn from(e: ProtoError) -> Self {
        CliError::Msg(e.0)
    }
}

/// What `main` does with how a run ended: prints `error: ...` on `err` for a message error, and returns the
/// process exit code.
pub fn finish(result: Result<(), CliError>, err: &mut dyn Write) -> i32 {
    match result {
        Ok(()) => 0,
        Err(e) => {
            if let CliError::Msg(m) = &e {
                let _ = writeln!(err, "error: {m}");
            }
            e.code()
        }
    }
}

/// A file problem as one line: the path, then what went wrong.
pub fn os_error_text(e: &io::Error, path: &str) -> String {
    let reason = match e.kind() {
        io::ErrorKind::NotFound => "no such file or directory".to_string(),
        io::ErrorKind::PermissionDenied => "permission denied".to_string(),
        io::ErrorKind::IsADirectory => "is a directory".to_string(),
        _ => e.to_string(),
    };
    format!("{path}: {reason}")
}

pub fn os_error(e: &io::Error, path: &str) -> CliError {
    CliError::Msg(os_error_text(e, path))
}

/// Where a run prints: standard output and standard error.
pub struct Io<'a> {
    pub out: &'a mut dyn Write,
    pub err: &'a mut dyn Write,
}
