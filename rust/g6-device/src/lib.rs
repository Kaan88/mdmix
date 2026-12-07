//! The G6 over HID, through `hidapi`: finding it, writing reports, asking a status query.
//!
//! The G6 is vendor 0x041e, product 0x3256; its vendor reports go to USB interface 4 (interface 3 ignores them), so
//! the lookup takes the first entry on interface 4. A report goes out as the report id `0x00` and the 64 bytes.
//! Nothing here builds command bytes: callers pass what `g6-proto` built.
//!
//! USB Audio Control (volumes, mutes, speaker layout) isn't here yet: phase 4 of `doc/rust-port.md`.

#![forbid(unsafe_code)]

pub mod lighting_store;

use std::ffi::{CStr, CString};
use std::fmt;
use std::path::{Path, PathBuf};

use g6_proto::memory::{Memory, OutputSettings};
use g6_proto::model::Output;
use g6_proto::status::{DeviceStatus, collect_status};
use g6_proto::wire::{HidReport, REPORT_LEN};
use hidapi::{HidApi, HidDevice};

pub const VENDOR_ID: u16 = 0x041e;
pub const PRODUCT_ID: u16 = 0x3256;
/// The USB interface that takes the vendor reports.
pub const HID_INTERFACE: i32 = 4;
/// How long a status query waits for its answer.
pub const HID_READ_TIMEOUT_MS: i32 = 500;

/// What a status read says when the G6's HID interface cannot be found.
pub const STATUS_NOT_FOUND: &str = "no G6 HID interface found; check that the G6 is plugged in (on Linux, that a udev rule lets this user open it)";

/// The per-output memory file (`g6_proto::memory`), shared by the `g6` CLI and the window.
pub const OUTPUT_MEMORY_FILE: &str = "output-memory.txt";

/// The folder both programs keep per-user data in: the window's data folder, `%LOCALAPPDATA%\g6-gui` on Windows,
/// `~/Library/Application Support/g6-gui` on macOS, `$XDG_DATA_HOME/g6-gui` or `~/.local/share/g6-gui` elsewhere.
/// A base that is not an absolute path counts as not set. `None` when no base is known.
pub fn data_dir() -> Option<PathBuf> {
    let env = |k: &str| {
        std::env::var_os(k)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let base = if cfg!(windows) {
        env("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        env("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        env("XDG_DATA_HOME").or_else(|| env("HOME").map(|h| h.join(".local/share")))
    };
    base.map(|b| b.join("g6-gui"))
}

/// Where the per-output memory is kept.
pub fn output_memory_path() -> Option<PathBuf> {
    data_dir().map(|d| d.join(OUTPUT_MEMORY_FILE))
}

/// The memory as it is after a switch, not yet on disk: [`PendingMemory::commit`] writes it once the switch has been
/// sent, so a switch that failed leaves the file (and its last target) as it was.
#[derive(Debug)]
pub struct PendingMemory {
    path: PathBuf,
    text: String,
}

impl PendingMemory {
    pub fn commit(self) -> Result<(), String> {
        write_atomic(&self.path, &self.text)
    }
}

/// Before a switch to `target`: reads the memory at `path`, keeps the settings `before` shows for the output in
/// use, and returns what is kept for `target` with the memory to write once the switch went out. A file that can't
/// be read is an empty memory.
pub fn switch_output_memory(
    path: &Path,
    before: &DeviceStatus,
    target: Output,
) -> (Option<OutputSettings>, PendingMemory) {
    let mut memory = std::fs::read_to_string(path)
        .map(|t| Memory::from_text(&t))
        .unwrap_or_default();
    let restore = memory.switching(before, target);
    let pending = PendingMemory {
        path: path.to_path_buf(),
        text: memory.to_text(),
    };
    (restore, pending)
}

/// Writes `text` to a file next to `path`, flushes it to disk and renames it over `path`, creating the folder. The
/// temporary name is unique to this process and call, and is removed when anything fails.
fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let shown = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(shown)?;
    }
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.{n}.tmp", std::process::id()));
    let tmp = path.with_file_name(name);
    let written = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.map_err(shown)
}

/// Why the G6 could not be used over HID: `g6_seen` is whether its USB ids were listed at all.
pub fn detect_error(g6_seen: bool) -> String {
    let ids = format!("{VENDOR_ID:04x}:{PRODUCT_ID:04x}");
    if g6_seen {
        format!("a G6 ({ids}) is listed, but it has no HID interface number {HID_INTERFACE}")
    } else {
        format!(
            "no G6 ({ids}) is listed; check that it is plugged in. On Linux a udev rule that lets this user open \
             the device is needed as well"
        )
    }
}

/// A HID or lookup failure, as text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceError(pub String);

impl fmt::Display for DeviceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DeviceError {}

impl From<hidapi::HidError> for DeviceError {
    fn from(e: hidapi::HidError) -> Self {
        DeviceError(e.to_string())
    }
}

/// What enumerating the G6 found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lookup {
    /// The path of interface 4.
    Found(CString),
    /// The G6 is there, but not its interface 4.
    NoInterface,
    /// No G6.
    NoDevice,
}

/// The hidapi context. Its device list only ever holds G6 entries.
pub struct Hid {
    api: HidApi,
}

impl Hid {
    pub fn new() -> Result<Hid, DeviceError> {
        let mut api = HidApi::new()?;
        api.reset_devices()?;
        Ok(Hid { api })
    }

    /// Lists the G6's interfaces afresh and takes the first one numbered 4.
    pub fn lookup(&mut self) -> Result<Lookup, DeviceError> {
        self.api.reset_devices()?;
        self.api.add_devices(VENDOR_ID, PRODUCT_ID)?;
        let mut seen = false;
        for info in self.api.device_list() {
            if info.vendor_id() == VENDOR_ID && info.product_id() == PRODUCT_ID {
                seen = true;
                if info.interface_number() == HID_INTERFACE {
                    return Ok(Lookup::Found(info.path().to_owned()));
                }
            }
        }
        Ok(if seen {
            Lookup::NoInterface
        } else {
            Lookup::NoDevice
        })
    }

    /// The path of interface 4, if the G6 is there.
    pub fn find_path(&mut self) -> Result<Option<CString>, DeviceError> {
        Ok(match self.lookup()? {
            Lookup::Found(p) => Some(p),
            _ => None,
        })
    }

    pub fn open(&self, path: &CStr) -> Result<Handle, DeviceError> {
        Ok(Handle(self.api.open_path(path)?))
    }

    /// One query: open, write it (blocking mode), wait up to [`HID_READ_TIMEOUT_MS`] for one answer, close.
    /// `None` when nothing came back.
    pub fn query(&self, path: &CStr, payload: &[u8]) -> Result<Option<HidReport>, DeviceError> {
        if payload.len() > REPORT_LEN {
            return Err(DeviceError(format!(
                "HID query payload too long: {} > {REPORT_LEN}",
                payload.len()
            )));
        }
        let mut report = [0u8; REPORT_LEN];
        report[..payload.len()].copy_from_slice(payload);
        let h = self.open(path)?;
        h.0.set_blocking_mode(true)?;
        h.write_report(&report)?;
        let mut resp = [0u8; REPORT_LEN];
        let n = h.0.read_timeout(&mut resp, HID_READ_TIMEOUT_MS)?;
        Ok((n > 0).then_some(resp))
    }

    /// Every status query; one that fails counts as no answer.
    pub fn read_status(&self, path: &CStr) -> DeviceStatus {
        collect_status(|p| self.query(path, p).ok().flatten())
    }

    /// [`Hid::read_status`] that stops asking once `abort` says so: each remaining query counts as no answer and
    /// goes unsent, so a caller that is leaving is not held up by the rest of the read.
    pub fn read_status_unless(&self, path: &CStr, abort: impl Fn() -> bool) -> DeviceStatus {
        collect_status(|p| unless(&abort, || self.query(path, p).ok().flatten()))
    }
}

/// `ask()`'s answer, or `None` without asking when `abort()` is already true.
fn unless<T>(abort: &impl Fn() -> bool, ask: impl FnOnce() -> Option<T>) -> Option<T> {
    if abort() { None } else { ask() }
}

/// An open HID handle; closed when dropped.
pub struct Handle(HidDevice);

impl Handle {
    pub fn set_nonblocking(&self) -> Result<(), DeviceError> {
        Ok(self.0.set_blocking_mode(false)?)
    }

    /// Writes `00` followed by the 64-byte report.
    pub fn write_report(&self, report: &HidReport) -> Result<(), DeviceError> {
        let mut buf = [0u8; REPORT_LEN + 1];
        buf[1..].copy_from_slice(report);
        self.0.write(&buf)?;
        Ok(())
    }

    /// One `read(64)`: in non-blocking mode it returns at once, empty when nothing is waiting.
    pub fn read(&self) -> Result<Vec<u8>, DeviceError> {
        let mut buf = [0u8; REPORT_LEN];
        let n = self.0.read(&mut buf)?;
        Ok(buf[..n].to_vec())
    }

    /// Manufacturer, product and serial number.
    pub fn strings(&self) -> [Option<String>; 3] {
        [
            self.0.get_manufacturer_string().ok().flatten(),
            self.0.get_product_string().ok().flatten(),
            self.0.get_serial_number_string().ok().flatten(),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_aborted_read_asks_nothing() {
        let asked = std::cell::Cell::new(0);
        let ask = || {
            asked.set(asked.get() + 1);
            Some(1)
        };
        assert_eq!(unless(&|| false, ask), Some(1));
        assert_eq!(unless(&|| true, ask), None);
        assert_eq!(asked.get(), 1);
    }

    #[test]
    fn the_memory_is_written_only_when_committed() {
        let dir = std::env::temp_dir().join(format!("g6-device-memory-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(OUTPUT_MEMORY_FILE);
        let before = DeviceStatus {
            output: Some("Speakers".into()),
            eq_enabled: Some(true),
            ..DeviceStatus::default()
        };
        let (_, pending) = switch_output_memory(&path, &before, Output::Headphones);
        // the switch failed: nothing is written
        drop(pending);
        assert!(!path.exists());
        let (_, pending) = switch_output_memory(&path, &before, Output::Headphones);
        pending.commit().unwrap();
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .starts_with("last Headphones")
        );
        // a failed rename leaves no temporary file behind
        let blocked = dir.join("blocked");
        std::fs::create_dir_all(blocked.join("inside")).unwrap();
        assert!(write_atomic(&blocked, "x").is_err());
        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detect_errors_tell_the_two_cases_apart() {
        let missing = detect_error(false);
        assert!(missing.contains("041e:3256") && missing.contains("udev"));
        let no_interface = detect_error(true);
        assert!(no_interface.contains("041e:3256") && no_interface.contains("interface number 4"));
        assert_ne!(missing, no_interface);
    }
}
