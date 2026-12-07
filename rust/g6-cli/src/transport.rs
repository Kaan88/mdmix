//! How writes reach the G6: the dry run (which says what it would send), a recorder for tests, and a fake that
//! answers status queries from a transcript. The real device is [`crate::hid_transport::HidTransport`].

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::CliError;
use g6_proto::wire::{HidReport, UsbRequest, hex};

/// The G6 as the CLI uses it. `out` takes the progress lines; a lighting effect passes a sink for its frames.
pub trait Transport {
    /// Whether the HID interface can be written to. Progress goes to `out`; a failed check is reported on `err`.
    fn is_hid_available_to(
        &mut self,
        out: &mut dyn Write,
        err: &mut dyn Write,
    ) -> Result<bool, CliError>;
    /// Whether the USB Audio Control interface is claimed and usable.
    fn is_audio_available(&mut self) -> bool;
    fn claim_audio(&mut self, out: &mut dyn Write) -> Result<(), CliError>;
    fn release_audio(&mut self, out: &mut dyn Write) -> Result<(), CliError>;
    /// Write the 64-byte reports, in order (the report id 0 goes in front on the wire).
    fn send_hid(&mut self, reports: &[HidReport], out: &mut dyn Write) -> Result<(), CliError>;
    /// Send the SET_CUR requests, in order.
    fn send_usb(&mut self, requests: &[UsbRequest], out: &mut dyn Write) -> Result<(), CliError>;
    /// Whether [`Transport::send_usb`] can work at all. A run whose request needs USB is refused before its first
    /// write when it can't, so no half of a command line goes out.
    fn sends_usb(&self) -> bool {
        true
    }
    /// Keep the HID handle open across sends (a lighting effect streams 30 frames a second).
    fn hold_hid_open(&mut self) -> Result<(), CliError> {
        Ok(())
    }
    fn end_hid_hold(&mut self) {}
    /// One status query and its answer, padded to 64 bytes; `None` if there is none.
    fn query(&mut self, _payload: &[u8]) -> Option<HidReport> {
        None
    }
}

/// Sends nothing and says what it would have sent. Every line starts with `dry run:` (or is indented under one).
pub struct DryRunTransport {
    debug: bool,
    hid_checked_at: Option<Instant>,
    audio_claimed: bool,
}

impl DryRunTransport {
    pub fn new(debug: bool) -> Self {
        DryRunTransport {
            debug,
            hid_checked_at: None,
            audio_claimed: false,
        }
    }
}

/// The availability of the HID interface is announced again only after this long.
pub(crate) const AVAILABILITY_CHECK_INTERVAL: Duration = Duration::from_millis(100);

impl Transport for DryRunTransport {
    fn is_hid_available_to(
        &mut self,
        out: &mut dyn Write,
        _err: &mut dyn Write,
    ) -> Result<bool, CliError> {
        let due = self
            .hid_checked_at
            .is_none_or(|t| t.elapsed() > AVAILABILITY_CHECK_INTERVAL);
        if due {
            self.hid_checked_at = Some(Instant::now());
            writeln!(out, "dry run: skipping the HID availability check")?;
        }
        Ok(true)
    }

    fn is_audio_available(&mut self) -> bool {
        self.audio_claimed
    }

    // Never run for real by the tests or the maintainers' dry runs: claiming cuts system audio on Linux.
    fn claim_audio(&mut self, out: &mut dyn Write) -> Result<(), CliError> {
        writeln!(
            out,
            "dry run: not claiming the USB audio interface from the kernel driver"
        )?;
        self.audio_claimed = true;
        Ok(())
    }

    fn release_audio(&mut self, out: &mut dyn Write) -> Result<(), CliError> {
        writeln!(
            out,
            "dry run: not releasing the USB audio interface (nothing was claimed)"
        )?;
        self.audio_claimed = false;
        Ok(())
    }

    fn send_hid(&mut self, reports: &[HidReport], out: &mut dyn Write) -> Result<(), CliError> {
        writeln!(
            out,
            "dry run: would send {} HID {}",
            reports.len(),
            plural(reports.len(), "report", "reports")
        )?;
        if self.debug {
            for (i, r) in reports.iter().enumerate() {
                // the leading 00 is the report id that goes in front on the wire
                writeln!(out, "  hid {}: 00{}", i + 1, hex(r))?;
            }
        }
        Ok(())
    }

    fn send_usb(&mut self, requests: &[UsbRequest], out: &mut dyn Write) -> Result<(), CliError> {
        writeln!(
            out,
            "dry run: would send {} USB control {}",
            requests.len(),
            plural(requests.len(), "request", "requests")
        )?;
        writeln!(out, "dry run: a real run refuses this: {USB_REFUSED}")?;
        if self.debug {
            for (i, r) in requests.iter().enumerate() {
                writeln!(
                    out,
                    "  usb {}: type {:02x}, request {:02x}, value {}, index {}, length {}, data {}",
                    i + 1,
                    r.bm_request_type,
                    r.b_request,
                    hex(&r.w_value),
                    hex(&r.w_index),
                    hex(&r.w_length),
                    hex(&r.data)
                )?;
            }
        }
        Ok(())
    }
}

/// Why a real run refuses a volume or mute option.
pub const USB_REFUSED: &str = "USB Audio Control (volumes, mutes) isn't built in the Rust port, so nothing would be sent; set volumes and mutes in Windows' mixer or the window";

/// `one` for 1, `many` otherwise.
pub(crate) fn plural(n: usize, one: &'static str, many: &'static str) -> &'static str {
    if n == 1 { one } else { many }
}

/// What a [`RecordingTransport`] saw.
#[derive(Default, Debug)]
pub struct Recorded {
    pub hid: Vec<HidReport>,
    pub usb: Vec<UsbRequest>,
}

/// Records every write and prints nothing (the vectors in `tests/vectors/writes.json` are what it is compared with).
/// Both interfaces count as available.
#[derive(Clone, Default)]
pub struct RecordingTransport {
    pub log: Rc<RefCell<Recorded>>,
}

impl Transport for RecordingTransport {
    fn is_hid_available_to(
        &mut self,
        _out: &mut dyn Write,
        _err: &mut dyn Write,
    ) -> Result<bool, CliError> {
        Ok(true)
    }

    fn is_audio_available(&mut self) -> bool {
        true
    }

    fn claim_audio(&mut self, _out: &mut dyn Write) -> Result<(), CliError> {
        Ok(())
    }

    fn release_audio(&mut self, _out: &mut dyn Write) -> Result<(), CliError> {
        Ok(())
    }

    fn send_hid(&mut self, reports: &[HidReport], _out: &mut dyn Write) -> Result<(), CliError> {
        self.log.borrow_mut().hid.extend_from_slice(reports);
        Ok(())
    }

    fn send_usb(&mut self, requests: &[UsbRequest], _out: &mut dyn Write) -> Result<(), CliError> {
        self.log.borrow_mut().usb.extend_from_slice(requests);
        Ok(())
    }
}

/// Answers status queries from a transcript of (query, answer) pairs: each query takes the next answer recorded
/// for it, `None` meaning no answer. Writes are recorded.
pub struct FakeTransport {
    answers: HashMap<Vec<u8>, VecDeque<Option<HidReport>>>,
    pub writes: RecordingTransport,
}

impl FakeTransport {
    pub fn new(exchanges: impl IntoIterator<Item = (Vec<u8>, Option<HidReport>)>) -> Self {
        let mut answers: HashMap<Vec<u8>, VecDeque<Option<HidReport>>> = HashMap::new();
        for (q, a) in exchanges {
            answers.entry(q).or_default().push_back(a);
        }
        FakeTransport {
            answers,
            writes: RecordingTransport::default(),
        }
    }
}

impl Transport for FakeTransport {
    fn is_hid_available_to(
        &mut self,
        out: &mut dyn Write,
        err: &mut dyn Write,
    ) -> Result<bool, CliError> {
        self.writes.is_hid_available_to(out, err)
    }

    fn is_audio_available(&mut self) -> bool {
        self.writes.is_audio_available()
    }

    fn claim_audio(&mut self, out: &mut dyn Write) -> Result<(), CliError> {
        self.writes.claim_audio(out)
    }

    fn release_audio(&mut self, out: &mut dyn Write) -> Result<(), CliError> {
        self.writes.release_audio(out)
    }

    fn send_hid(&mut self, reports: &[HidReport], out: &mut dyn Write) -> Result<(), CliError> {
        self.writes.send_hid(reports, out)
    }

    fn send_usb(&mut self, requests: &[UsbRequest], out: &mut dyn Write) -> Result<(), CliError> {
        self.writes.send_usb(requests, out)
    }

    fn query(&mut self, payload: &[u8]) -> Option<HidReport> {
        self.answers.get_mut(payload)?.pop_front().flatten()
    }
}
