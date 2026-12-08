//! Everything a run needs from outside the process besides stdout: the device, the status read, the toggle state
//! file, the clock and the output level meter. Tests swap in their own.

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crate::CliError;
use crate::hid_transport::HidTransport;
use crate::os_volume::OsVolume;
use crate::transport::{DryRunTransport, Transport};
use g6_device::{Hid, Lookup, STATUS_NOT_FOUND, detect_error};
use g6_osaudio::clock::{ClockError, ClockSource};
use g6_osaudio::settings::{DefaultRole, OsSettings, SpeakerSetup};
use g6_osaudio::{Flow, Mixer};
use g6_proto::model::Output;
use g6_proto::status::{DeviceStatus, Q_FLAGS, Q_OUTPUT, parse_mode_flags, parse_output};
use g6_proto::wire::HidReport;

/// The file in the temp directory that remembers the last output chosen by `--toggle-output`.
pub const TOGGLE_STATE_FILE_NAME: &str = "g6-cli-toggle-state";

/// What an OS setting says where there is none: the same words `g6-osaudio` gives, so a real "not here" is told
/// from a failure.
pub const OS_NOT_AVAILABLE: &str = g6_osaudio::settings::NOT_AVAILABLE;

pub trait Env {
    /// The G6, or in a dry run without one, a placeholder.
    fn open_device(
        &mut self,
        dry_run: bool,
        debug: bool,
        out: &mut dyn Write,
    ) -> Result<Box<dyn Transport>, CliError>;
    /// Reads the status over HID (reading only, so a dry run does it too).
    fn read_status(&mut self) -> Result<DeviceStatus, CliError>;
    /// [`Env::read_status`] for `--status`, with the first error a query met after the G6 was opened (`None`: every
    /// query went out and was read), so a status with gaps from a failed read is not shown as a whole one.
    fn read_status_checked(&mut self) -> Result<(DeviceStatus, Option<String>), CliError> {
        Ok((self.read_status()?, None))
    }
    /// The output in use, from one query (`None`: the G6 gave no answer it could be told from).
    fn read_output(&mut self) -> Result<Option<Output>, CliError> {
        Ok(self
            .read_status()?
            .output
            .as_deref()
            .and_then(Output::from_name))
    }
    /// Whether Direct mode is on, from one query (`None`: not told).
    fn read_direct_mode(&mut self) -> Result<Option<bool>, CliError> {
        Ok(self.read_status()?.direct_mode)
    }
    /// Volumes from the OS audio stack, `None` when unavailable. Called for `--status` only.
    fn read_mixer(&mut self) -> Option<Mixer> {
        None
    }
    /// Windows sound settings for `--status` (default devices, ...), `None` when unavailable.
    fn read_os_settings(&mut self) -> Option<OsSettings> {
        None
    }
    /// `--set-default-endpoint`: makes a G6 endpoint a Windows default device.
    fn set_default_endpoint(&mut self, endpoint: &str, role: DefaultRole) -> Result<(), String> {
        let _ = (endpoint, role);
        Err(OS_NOT_AVAILABLE.into())
    }
    /// `--playback-balance` and the mixer's `-balance` options; `endpoint` as for `g6_osaudio::set_endpoint_volume`.
    fn set_balance(
        &mut self,
        flow: Flow,
        endpoint: Option<&str>,
        balance: i64,
    ) -> Result<(), String> {
        let _ = (flow, endpoint, balance);
        Err(OS_NOT_AVAILABLE.into())
    }
    /// A volume or mute option, written through Windows (see [`crate::os_volume`]).
    fn os_volume(&mut self, write: &OsVolume) -> Result<(), String> {
        let _ = write;
        Err(OS_NOT_AVAILABLE.into())
    }
    /// The G6's ALSA clock source (Linux), which follows Direct mode; `None` where there is none
    /// (`g6_osaudio::clock::read`).
    fn read_clock_source(&mut self) -> Option<Result<ClockSource, String>> {
        None
    }
    /// Sets the clock source to go with Direct mode `direct` (`g6_osaudio::clock::follow`).
    fn follow_clock_source(&mut self, direct: bool) -> Result<Option<u32>, ClockError> {
        let _ = direct;
        Ok(None)
    }
    /// How many G6s are connected over HID, by enumeration alone; `None` when not told.
    fn hid_g6_count(&mut self) -> Option<usize> {
        None
    }
    /// The speaker layout options: the Windows speaker setup of the G6 playback endpoint.
    fn set_speaker_setup(&mut self, setup: SpeakerSetup) -> Result<(), String> {
        let _ = setup;
        Err(OS_NOT_AVAILABLE.into())
    }
    /// `--playback-speaker-test`: noise on one channel (`None`: each in turn) of the G6 playback endpoint.
    fn speaker_test(
        &mut self,
        channel: Option<&str>,
        report: &mut dyn FnMut(&str),
    ) -> Result<(), String> {
        let _ = (channel, report);
        Err(OS_NOT_AVAILABLE.into())
    }
    /// `--recording-voice-morph-test`: records from the G6's External Mic, then plays it back on the G6.
    fn voice_test(&mut self, seconds: f64, report: &mut dyn FnMut(&str)) -> Result<(), String> {
        let _ = (seconds, report);
        Err(OS_NOT_AVAILABLE.into())
    }
    /// Where the saved lighting profiles and swatches are kept.
    fn lighting_store_path(&self) -> Option<PathBuf> {
        g6_device::lighting_store::lighting_store_path()
    }
    /// Where `--toggle-output` remembers the last state.
    fn toggle_state_path(&self) -> PathBuf;
    /// Where the output switch keeps each output's SBX switches and EQ (shared with the window).
    fn output_memory_path(&self) -> Option<PathBuf> {
        g6_device::output_memory_path()
    }
    /// Seconds on a monotonic clock.
    fn monotonic(&mut self) -> f64;
    fn sleep(&mut self, seconds: f64);
    /// The G6's output peak meter (0..1), where the OS has one.
    fn output_meter(&mut self) -> Option<Box<dyn FnMut() -> f64>>;
    /// From here on Ctrl+C is reported by [`Env::interrupted`] instead of ending the process. Called before a
    /// lighting effect starts streaming.
    fn watch_interrupt(&mut self) -> Result<(), CliError> {
        Ok(())
    }
    /// Whether Ctrl+C has been pressed since [`Env::watch_interrupt`].
    fn interrupted(&mut self) -> bool {
        false
    }
}

/// The device lookup of a dry run, from what the HID enumeration found: the G6's interface 4 (then the dry run
/// goes by its real path), or the placeholder device with the reason. There is no USB lookup yet, so a G6 that
/// HID finds counts as found, and one that HID doesn't find is reported as not found at all.
pub fn open_dry_run_device(
    lookup: Result<Lookup, CliError>,
    debug: bool,
    out: &mut dyn Write,
) -> Result<Box<dyn Transport>, CliError> {
    let reason = match lookup {
        Ok(Lookup::Found(path)) => {
            let shown = path.to_string_lossy();
            writeln!(out, "G6 found, HID path {shown}")?;
            return Ok(Box::new(DryRunTransport::new(debug)));
        }
        Ok(Lookup::NoInterface) => detect_error(true),
        Ok(Lookup::NoDevice) => detect_error(false),
        Err(e) => e.to_string(),
    };
    writeln!(
        out,
        "dry run: no usable G6, carrying on without a device ({reason})"
    )?;
    Ok(Box::new(DryRunTransport::new(debug)))
}

/// The temp directory: TMPDIR, TEMP and TMP win over the system's own, in that order, if they name a directory.
pub fn temp_dir() -> PathBuf {
    ["TMPDIR", "TEMP", "TMP"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .find(|p| p.is_dir())
        .unwrap_or_else(std::env::temp_dir)
}

/// The real system: the G6 over HID. The mixer readback and the output meter come from `g6-osaudio`.
pub struct SystemEnv {
    start: Instant,
}

impl Default for SystemEnv {
    fn default() -> Self {
        SystemEnv {
            start: Instant::now(),
        }
    }
}

/// One status query to the G6 and its answer, if one came.
fn ask_g6(payload: &[u8]) -> Result<Option<HidReport>, CliError> {
    let mut hid = Hid::new().map_err(|e| CliError::Msg(e.0))?;
    match hid.find_path().map_err(|e| CliError::Msg(e.0))? {
        Some(path) => Ok(hid.ask(&path, payload)),
        None => Err(CliError::msg(STATUS_NOT_FOUND)),
    }
}

/// The Ctrl+C flag. The handler can be installed once per process, so both live here: the first
/// `watch_interrupt` sets them up.
static CTRL_C: OnceLock<Result<Arc<AtomicBool>, String>> = OnceLock::new();

fn ctrl_c_pressed() -> bool {
    matches!(CTRL_C.get(), Some(Ok(flag)) if flag.load(Ordering::SeqCst))
}

impl Env for SystemEnv {
    fn open_device(
        &mut self,
        dry_run: bool,
        debug: bool,
        out: &mut dyn Write,
    ) -> Result<Box<dyn Transport>, CliError> {
        if !dry_run {
            return Ok(Box::new(HidTransport::detect(debug, out)?));
        }
        // the G6 is looked for in a dry run too (reading only); a dry run works without one
        let lookup = Hid::new()
            .and_then(|mut hid| hid.lookup())
            .map_err(|e| CliError::Msg(e.0));
        open_dry_run_device(lookup, debug, out)
    }

    fn read_status(&mut self) -> Result<DeviceStatus, CliError> {
        Ok(self.read_status_checked()?.0)
    }

    fn read_status_checked(&mut self) -> Result<(DeviceStatus, Option<String>), CliError> {
        let mut hid = Hid::new().map_err(|e| CliError::Msg(e.0))?;
        match hid.find_path().map_err(|e| CliError::Msg(e.0))? {
            Some(path) => {
                // each query opens the G6 and counts a failed open as no answer: open it once first, so a G6 this
                // user may not open says so instead of answering nothing
                drop(hid.open(&path).map_err(|e| CliError::Msg(open_error(&e)))?);
                let (status, error) = hid.read_status_checked(&path);
                Ok((status, error.map(|e| e.0)))
            }
            None => Err(CliError::msg(STATUS_NOT_FOUND)),
        }
    }

    fn read_output(&mut self) -> Result<Option<Output>, CliError> {
        Ok(ask_g6(Q_OUTPUT)?
            .as_ref()
            .and_then(parse_output)
            .as_deref()
            .and_then(Output::from_name))
    }

    fn read_direct_mode(&mut self) -> Result<Option<bool>, CliError> {
        Ok(ask_g6(Q_FLAGS)?
            .as_ref()
            .and_then(parse_mode_flags)
            .map(|f| f.direct_mode))
    }

    fn read_mixer(&mut self) -> Option<Mixer> {
        g6_osaudio::read_mixer()
    }

    fn read_os_settings(&mut self) -> Option<OsSettings> {
        g6_osaudio::settings::read_settings()
    }

    fn set_default_endpoint(&mut self, endpoint: &str, role: DefaultRole) -> Result<(), String> {
        g6_osaudio::settings::set_default_endpoint(endpoint, role)
    }

    fn set_balance(
        &mut self,
        flow: Flow,
        endpoint: Option<&str>,
        balance: i64,
    ) -> Result<(), String> {
        g6_osaudio::settings::set_balance(flow, endpoint, balance)
    }

    fn set_speaker_setup(&mut self, setup: SpeakerSetup) -> Result<(), String> {
        g6_osaudio::settings::set_speaker_setup(setup)
    }

    fn read_clock_source(&mut self) -> Option<Result<ClockSource, String>> {
        g6_osaudio::clock::read()
    }

    fn follow_clock_source(&mut self, direct: bool) -> Result<Option<u32>, ClockError> {
        g6_osaudio::clock::follow(direct)
    }

    fn hid_g6_count(&mut self) -> Option<usize> {
        Hid::new().and_then(|mut h| h.count()).ok()
    }

    fn os_volume(&mut self, write: &OsVolume) -> Result<(), String> {
        write.apply()
    }

    fn speaker_test(
        &mut self,
        channel: Option<&str>,
        report: &mut dyn FnMut(&str),
    ) -> Result<(), String> {
        g6_osaudio::settings::speaker_test(channel, report)
    }

    fn voice_test(&mut self, seconds: f64, report: &mut dyn FnMut(&str)) -> Result<(), String> {
        g6_osaudio::settings::voice_test(seconds, report)
    }

    fn toggle_state_path(&self) -> PathBuf {
        temp_dir().join(TOGGLE_STATE_FILE_NAME)
    }

    fn monotonic(&mut self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    /// Sleeps in short steps, so that Ctrl+C is noticed at once.
    fn sleep(&mut self, seconds: f64) {
        if !(seconds > 0.0 && seconds.is_finite()) {
            return;
        }
        let end = Instant::now() + Duration::from_secs_f64(seconds);
        while !ctrl_c_pressed() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            std::thread::sleep(left.min(Duration::from_millis(20)));
        }
    }

    fn watch_interrupt(&mut self) -> Result<(), CliError> {
        let installed = CTRL_C.get_or_init(|| {
            let flag = Arc::new(AtomicBool::new(false));
            let seen = Arc::clone(&flag);
            // the first Ctrl+C asks the effect to stop and restore the colour; a second one means it is stuck
            ctrlc::set_handler(move || {
                if seen.swap(true, Ordering::SeqCst) {
                    std::process::exit(130);
                }
            })
            .map_err(|e| format!("cannot watch for Ctrl+C: {e}"))?;
            Ok(flag)
        });
        installed
            .as_ref()
            .map(|_| ())
            .map_err(|e| CliError::msg(e.clone()))
    }

    fn interrupted(&mut self) -> bool {
        ctrl_c_pressed()
    }

    fn output_meter(&mut self) -> Option<Box<dyn FnMut() -> f64>> {
        let meter = g6_osaudio::open_output_meter()?;
        Some(Box::new(move || meter.peak()))
    }
}

/// Why the status can't be read when the G6 is listed but won't open.
pub fn open_error(e: &g6_device::DeviceError) -> String {
    format!(
        "the G6 was found but could not be opened ({e}); check that this user may open it (on Linux a udev rule is          needed) and that no other program holds it"
    )
}
