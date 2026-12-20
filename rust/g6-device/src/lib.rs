//! The G6 over HID, through `hidapi`: finding it, writing reports, asking a status query.
//!
//! The G6 is vendor 0x041e, product 0x3256; its vendor reports go to USB interface 4 (interface 3 ignores them), so
//! the lookup takes the first entry on interface 4. A report goes out as the report id `0x00` and the 64 bytes.
//! Nothing here builds command bytes: callers pass what `g6-proto` built.
//!
//! A status query reads until the answer to it arrives ([`g6_proto::status::answers`]), skipping reports the G6 sends
//! on its own. Volumes, mutes and the speaker setup are not written to the G6 here: the window and the CLI set them
//! through Windows (`g6-osaudio`). USB Audio Control requests (the CLI's volume and mute options) are not built.

#![forbid(unsafe_code)]

pub mod lighting_store;

use std::ffi::{CStr, CString};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use g6_proto::memory::{Memory, OutputSettings};
use g6_proto::model::Output;
use g6_proto::status::{DeviceStatus, answers, collect_status};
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
/// sent, so a switch that failed leaves the file (and its last target) as it was. It holds the memory's lock
/// ([`lock_memory`]) from the read in [`switch_output_memory`] until it is committed or dropped, so a switch made by
/// the other program at the same time waits for it instead of overwriting it.
#[derive(Debug)]
pub struct PendingMemory {
    path: PathBuf,
    text: String,
    /// The lock file, locked; `None` when no lock could be taken (the switch then goes on without one).
    _lock: Option<std::fs::File>,
}

impl PendingMemory {
    pub fn commit(self) -> Result<(), String> {
        write_atomic(&self.path, &self.text)
    }

    /// For a switch that went out but that the G6 hasn't been seen to make: the settings kept for the output left
    /// are written, with no last target, so the next switch takes nothing kept as stale on its account.
    pub fn commit_unsure(self) -> Result<(), String> {
        let mut m = Memory::from_text(&self.text);
        m.last_target = None;
        write_atomic(&self.path, &m.to_text())
    }
}

/// How long a switch waits for another program's switch to be done with the memory before it goes on without the
/// lock. A switch holds it for well under a second; this only keeps a holder that hangs from stopping every switch.
const MEMORY_LOCK_WAIT: Duration = Duration::from_secs(10);

/// The lock of the memory at `path`: `<file>.lock` next to it, locked exclusively (`File::lock`: `flock` on Linux and
/// macOS, `LockFileEx` on Windows), waiting while the other program holds it. The `g6` CLI and the window each read
/// the memory, change it and write it back around a switch; without the lock two switches at once could lose one's
/// change. Like the window's single-instance lock it fails open: a folder that can't be made, a file that can't be
/// opened or locked, or a holder that keeps it longer than [`MEMORY_LOCK_WAIT`] gives `None`, and the switch goes on
/// unlocked, as before the lock existed. One process must not ask twice while it holds it (the second waits).
fn memory_lock_path(path: &Path) -> Option<std::path::PathBuf> {
    let mut name = path.file_name()?.to_os_string();
    name.push(".lock");
    Some(path.with_file_name(name))
}

fn lock_memory(path: &Path) -> Option<std::fs::File> {
    let lock = memory_lock_path(path)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).ok()?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock)
        .ok()?;
    let until = Instant::now() + MEMORY_LOCK_WAIT;
    loop {
        match file.try_lock() {
            Ok(()) => return Some(file),
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    }
}

/// Before a switch to `target`: takes the memory's lock ([`lock_memory`]), reads the memory at `path`, keeps the
/// settings `before` shows for the output in use, and returns what is kept for `target` with the memory to write
/// once the switch went out (which holds the lock until then). A file that can't be read is an empty memory.
pub fn switch_output_memory(
    path: &Path,
    before: &DeviceStatus,
    target: Output,
) -> (Option<OutputSettings>, PendingMemory) {
    let lock = lock_memory(path);
    let mut memory = std::fs::read_to_string(path)
        .map(|t| Memory::from_text(&t))
        .unwrap_or_default();
    let restore = memory.switching(before, target);
    let pending = PendingMemory {
        path: path.to_path_buf(),
        text: memory.to_text(),
        _lock: lock,
    };
    (restore, pending)
}

/// The G6 was seen on `now` without a switch made here: the memory at `path` takes note ([`Memory::found_on`]), under
/// its lock. A switch the other program makes through the same memory has written `now` as its target by then (or
/// holds the lock until it has), so this returns false. With no readable memory, the switch is treated as external
/// and nothing is written.
pub fn note_output(path: &Path, now: Output) -> Result<bool, String> {
    note_output_under_lock(path, now, lock_memory)
}

fn note_output_under_lock(
    path: &Path,
    now: Output,
    lock: impl FnOnce(&Path) -> Option<std::fs::File>,
) -> Result<bool, String> {
    if !path.exists() && !memory_lock_path(path).is_some_and(|lock| lock.exists()) {
        return Ok(true);
    }
    let _lock = lock(path);
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(true);
    };
    let mut memory = Memory::from_text(&text);
    let outside = memory.last_target != Some(now);
    if memory.found_on(now) {
        write_atomic(path, &memory.to_text())?;
    }
    Ok(outside)
}

/// Writes `text` to a file next to `path`, flushes it to disk and renames it over `path`, creating the folder. The
/// temporary name is unique to this process and call, and is removed when anything fails. A failed write leaves
/// the old file as it was.
pub fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    let shown = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(shown)?;
    }
    replace_file(path, text).map_err(shown)
}

/// [`write_atomic`] into a folder that must already exist, with the error as the OS gave it.
pub fn replace_file(path: &Path, text: &str) -> std::io::Result<()> {
    replace_file_bytes(path, text.as_bytes())
}

/// Atomically replaces a file with bytes, in an existing directory.
pub fn replace_file_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.{n}.tmp", std::process::id()));
    let tmp = path.with_file_name(name);
    let written = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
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

    /// How many G6s are connected: their interface 4 entries, listed afresh (by enumeration alone; nothing is
    /// opened).
    pub fn count(&mut self) -> Result<usize, DeviceError> {
        self.api.reset_devices()?;
        self.api.add_devices(VENDOR_ID, PRODUCT_ID)?;
        Ok(self
            .api
            .device_list()
            .filter(|i| {
                i.vendor_id() == VENDOR_ID
                    && i.product_id() == PRODUCT_ID
                    && i.interface_number() == HID_INTERFACE
            })
            .count())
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

    /// One query: open, write it (blocking mode), read until a report `accept` takes or [`HID_READ_TIMEOUT_MS`]
    /// has passed, close. Reports `accept` turns down (unsolicited ones, answers to something else) are skipped.
    /// `None` when no accepted report came back in time.
    pub fn query(
        &self,
        path: &CStr,
        payload: &[u8],
        accept: impl Fn(&HidReport) -> bool,
    ) -> Result<Option<HidReport>, DeviceError> {
        if payload.len() > REPORT_LEN {
            return Err(DeviceError(format!(
                "HID query payload too long: {} > {REPORT_LEN}",
                payload.len()
            )));
        }
        let h = self.open(path)?;
        h.0.set_blocking_mode(true)?;
        Self::query_on(&h, payload, accept)
    }

    /// [`Hid::query`] on a handle already open (in blocking mode). Opening the G6's hidraw node costs about 50 ms
    /// and a query on an open handle well under a millisecond, so a status read of some 50 queries opens it once.
    fn query_on(
        h: &Handle,
        payload: &[u8],
        accept: impl Fn(&HidReport) -> bool,
    ) -> Result<Option<HidReport>, DeviceError> {
        if payload.len() > REPORT_LEN {
            return Err(DeviceError(format!(
                "HID query payload too long: {} > {REPORT_LEN}",
                payload.len()
            )));
        }
        let mut report = [0u8; REPORT_LEN];
        report[..payload.len()].copy_from_slice(payload);
        h.write_report(&report)?;
        let deadline = Instant::now() + Duration::from_millis(HID_READ_TIMEOUT_MS as u64);
        first_accepted(deadline, &accept, |wait_ms| {
            let mut resp = [0u8; REPORT_LEN];
            let n = h.0.read_timeout(&mut resp, wait_ms)?;
            Ok((n > 0).then_some(resp))
        })
    }

    /// A status query whose answer must be one to `payload` ([`answers`]).
    pub fn ask(&self, path: &CStr, payload: &[u8]) -> Option<HidReport> {
        self.query(path, payload, |r| answers(payload, r))
            .ok()
            .flatten()
    }

    /// Every status query; one that fails counts as no answer.
    pub fn read_status(&self, path: &CStr) -> DeviceStatus {
        self.read_status_checked(path).0
    }

    /// [`Hid::read_status`] that also gives the first error a query met (an open or read that failed), so a caller
    /// can tell a status with gaps from one the G6 answered whole.
    pub fn read_status_checked(&self, path: &CStr) -> (DeviceStatus, Option<DeviceError>) {
        // one open for the whole read (see `query_on`)
        let h = match self
            .open(path)
            .and_then(|h| h.0.set_blocking_mode(true).map(|()| h).map_err(Into::into))
        {
            Ok(h) => h,
            Err(e) => return (DeviceStatus::default(), Some(e)),
        };
        let mut first: Option<DeviceError> = None;
        let status = collect_status(|p| match Self::query_on(&h, p, |r| answers(p, r)) {
            Ok(r) => r,
            Err(e) => {
                first.get_or_insert(e);
                None
            }
        });
        (status, first)
    }

    /// [`Hid::read_status`] that stops asking once `abort` says so: each remaining query counts as no answer and
    /// goes unsent, so a caller that is leaving is not held up by the rest of the read.
    pub fn read_status_unless(&self, path: &CStr, abort: impl Fn() -> bool) -> DeviceStatus {
        // one open for the whole read (see `query_on`); a G6 that won't open answers nothing
        let Ok(h) = self
            .open(path)
            .and_then(|h| h.0.set_blocking_mode(true).map(|()| h).map_err(Into::into))
        else {
            return DeviceStatus::default();
        };
        collect_status(|p| {
            unless(&abort, || {
                Self::query_on(&h, p, |r| answers(p, r)).ok().flatten()
            })
        })
    }
}

/// Reads with `read(wait_ms)` until a report `accept` takes or `deadline` passes. `read` gives `None` when its wait
/// ran out with nothing.
fn first_accepted(
    deadline: Instant,
    accept: &impl Fn(&HidReport) -> bool,
    mut read: impl FnMut(i32) -> Result<Option<HidReport>, DeviceError>,
) -> Result<Option<HidReport>, DeviceError> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        // at least 1 ms: 0 would mean "don't wait" to hidapi
        let wait = i32::try_from(left.as_millis()).unwrap_or(i32::MAX).max(1);
        match read(wait)? {
            Some(r) if accept(&r) => return Ok(Some(r)),
            _ => {}
        }
    }
}

/// Takes the reports already waiting on a handle, until `read` gives none. Bounded: a G6 that keeps talking can't hold
/// it up.
fn drain(mut read: impl FnMut() -> Result<bool, DeviceError>) -> Result<(), DeviceError> {
    for _ in 0..256 {
        if !read()? {
            break;
        }
    }
    Ok(())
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

    /// A status query on this handle, for a caller that holds it open (a lighting effect's) and can't wait: at most
    /// `wait` for the answer. The reports already waiting are dropped first: what the G6 said unasked a while ago is
    /// no answer to this query. `None` when the answer didn't come in time or the handle failed.
    pub fn ask_within(&self, payload: &[u8], wait: Duration) -> Option<HidReport> {
        let mut report = [0u8; REPORT_LEN];
        report.get_mut(..payload.len())?.copy_from_slice(payload);
        let mut buf = [0u8; REPORT_LEN];
        drain(|| Ok(self.0.read_timeout(&mut buf, 0)? > 0)).ok()?;
        self.write_report(&report).ok()?;
        first_accepted(Instant::now() + wait, &|r| answers(payload, r), |ms| {
            let mut resp = [0u8; REPORT_LEN];
            let n = self.0.read_timeout(&mut resp, ms)?;
            Ok((n > 0).then_some(resp))
        })
        .ok()
        .flatten()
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

    fn report(b: &[u8]) -> HidReport {
        let mut r = [0u8; REPORT_LEN];
        r[..b.len()].copy_from_slice(b);
        r
    }

    #[test]
    fn a_query_skips_reports_that_are_not_its_answer() {
        let q = g6_proto::status::Q_OUTPUT;
        let mut arriving = vec![
            Some(report(&[0x5a, 0x6c, 0x03, 0x01, 0x02])),
            Some(report(&[0x5a, 0x6e, 0x02, 0x01])),
            Some(report(&[0x5a, 0x11, 0x32, 0x01])),
            None,
            Some(report(&[0x5a, 0x2c, 0x05, 0x01, 0x04])),
        ]
        .into_iter();
        let deadline = Instant::now() + Duration::from_secs(60);
        let got = first_accepted(deadline, &|r| answers(q, r), |_| {
            Ok(arriving.next().flatten())
        })
        .unwrap();
        assert_eq!(got.map(|r| r[4]), Some(0x04));
    }

    #[test]
    fn a_query_gives_up_at_its_deadline() {
        let deadline = Instant::now() + Duration::from_millis(30);
        let mut reads = 0;
        let got = first_accepted(deadline, &|_| false, |wait| {
            reads += 1;
            assert!(wait >= 1);
            std::thread::sleep(Duration::from_millis(5));
            Ok(Some(report(&[0x5a, 0x6e, 0x02, 0x01])))
        })
        .unwrap();
        assert_eq!(got, None);
        assert!(reads >= 1);
        // an error ends the query
        let e = first_accepted(Instant::now() + Duration::from_secs(1), &|_| true, |_| {
            Err(DeviceError("gone".into()))
        });
        assert!(e.is_err());
    }

    #[test]
    fn draining_stops_when_nothing_waits_or_on_an_error() {
        let mut waiting = 3;
        drain(|| {
            waiting -= 1;
            Ok(waiting >= 0)
        })
        .unwrap();
        assert_eq!(waiting, -1);
        let mut reads = 0;
        drain(|| {
            reads += 1;
            Ok(true)
        })
        .unwrap();
        assert_eq!(reads, 256);
        assert!(drain(|| Err(DeviceError("gone".into()))).is_err());
    }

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
    fn a_switch_seen_late_keeps_what_the_output_left_had() {
        let dir = std::env::temp_dir().join(format!("g6-device-unsure-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(OUTPUT_MEMORY_FILE);
        let on = |o: &str, eq: bool| DeviceStatus {
            output: Some(o.into()),
            eq_enabled: Some(eq),
            ..DeviceStatus::default()
        };
        // Speakers -> Headphones went out, but the read-back still showed Speakers
        let (_, pending) = switch_output_memory(&path, &on("Speakers", true), Output::Headphones);
        pending.commit_unsure().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("last"), "{text}");
        // the G6 did reach Headphones; the next switch back finds Speakers' settings, not dropped as stale
        let (restore, _) = switch_output_memory(&path, &on("Headphones", false), Output::Speakers);
        assert_eq!(restore.and_then(|r| r.eq), Some(true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A switch outside the memory drops what was kept for the output it left; one the other program made through the
    /// memory doesn't.
    #[test]
    fn an_output_seen_is_noted_in_the_memory() {
        let dir = std::env::temp_dir().join(format!("g6-device-noted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(OUTPUT_MEMORY_FILE);
        // no memory yet: nothing is made
        assert!(note_output(&path, Output::Speakers).unwrap());
        assert!(!dir.exists());
        let speakers = DeviceStatus {
            output: Some("Speakers".into()),
            eq_enabled: Some(true),
            ..DeviceStatus::default()
        };
        let (_, pending) = switch_output_memory(&path, &speakers, Output::Headphones);
        pending.commit().unwrap();
        let text = || std::fs::read_to_string(&path).unwrap();
        let before = text();
        assert!(!note_output(&path, Output::Headphones).unwrap());
        assert_eq!(text(), before);
        assert!(note_output(&path, Output::Speakers).unwrap());
        assert!(text().starts_with("last Speakers"), "{}", text());
        assert!(text().contains("Speakers sbx="), "{}", text());
        note_output(&path, Output::Headphones).unwrap();
        assert_eq!(text(), "last Headphones\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_or_unsure_memory_allows_an_external_switch() {
        let dir =
            std::env::temp_dir().join(format!("g6-device-unsure-notice-{}", std::process::id()));
        let path = dir.join(OUTPUT_MEMORY_FILE);
        for text in ["", "Speakers eq=1\n"] {
            write_atomic(&path, text).unwrap();
            assert!(note_output(&path, Output::Headphones).unwrap());
            if text.is_empty() {
                assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
            } else {
                let memory = Memory::from_text(&std::fs::read_to_string(&path).unwrap());
                assert_eq!(memory.get(Output::Speakers).and_then(|s| s.eq), Some(true));
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_first_cli_switch_holds_the_lock_even_before_the_memory_exists() {
        let dir =
            std::env::temp_dir().join(format!("g6-device-first-notice-{}", std::process::id()));
        let path = dir.join(OUTPUT_MEMORY_FILE);
        let (_, pending) =
            switch_output_memory(&path, &DeviceStatus::default(), Output::Headphones);
        assert!(!path.exists());
        let outside = note_output_under_lock(&path, Output::Headphones, |path| {
            // Simulate the CLI finishing while the observer waits for its lock.
            pending.commit().unwrap();
            Some(lock_memory(path).expect("the CLI released the lock"))
        })
        .unwrap();
        assert!(!outside);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_second_switch_waits_for_the_first_to_commit_and_keeps_its_change() {
        let dir = std::env::temp_dir().join(format!("g6-device-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(OUTPUT_MEMORY_FILE);
        let on = |o: &str, eq: bool| DeviceStatus {
            output: Some(o.into()),
            eq_enabled: Some(eq),
            ..DeviceStatus::default()
        };
        // The first switch (Speakers -> Headphones) has read the memory and not yet written it.
        let (_, first) = switch_output_memory(&path, &on("Speakers", true), Output::Headphones);
        assert!(dir.join("output-memory.txt.lock").exists());
        let (tx, rx) = std::sync::mpsc::channel();
        let second = {
            let path = path.clone();
            std::thread::spawn(move || {
                // Headphones -> Speakers, from the other program at the same time
                let (restore, pending) =
                    switch_output_memory(&path, &on("Headphones", false), Output::Speakers);
                tx.send(()).unwrap();
                pending.commit().unwrap();
                restore
            })
        };
        // It waits while the first holds the lock.
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
        first.commit().unwrap();
        rx.recv_timeout(Duration::from_secs(5))
            .expect("goes once the first committed");
        // It read the first's memory: Speakers' EQ on is what it puts back, and both outputs are kept.
        let restore = second.join().unwrap();
        assert_eq!(restore.and_then(|r| r.eq), Some(true));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("last Speakers"), "{text}");
        // A dropped one (a switch that failed) lets the next go too.
        let (_, failed) = switch_output_memory(&path, &on("Speakers", true), Output::Headphones);
        drop(failed);
        let (_, next) = switch_output_memory(&path, &on("Speakers", true), Output::Headphones);
        next.commit_unsure().unwrap();
        let (_, after) = switch_output_memory(&path, &on("Speakers", true), Output::Headphones);
        drop(after);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_memory_whose_lock_cannot_be_taken_still_switches() {
        let dir = std::env::temp_dir().join(format!("g6-device-nolock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // A folder where the lock file should be: it can't be opened, so the switch goes on unlocked.
        std::fs::create_dir_all(dir.join("output-memory.txt.lock")).unwrap();
        let path = dir.join(OUTPUT_MEMORY_FILE);
        let before = DeviceStatus {
            output: Some("Speakers".into()),
            eq_enabled: Some(true),
            ..DeviceStatus::default()
        };
        let (_, pending) = switch_output_memory(&path, &before, Output::Headphones);
        assert!(pending._lock.is_none());
        pending.commit().unwrap();
        assert!(path.exists());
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
