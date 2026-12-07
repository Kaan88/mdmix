//! The real G6 over HID (`g6-device`), reporting each step on the way.
//!
//! USB Audio Control isn't built yet (phase 4 of `doc/rust-port.md`): a command line with a volume or mute option is
//! refused before its first write ([`Transport::sends_usb`]), and the claim fails with [`USB_NOT_BUILT`]. Nothing here builds command bytes: it sends the reports `g6-proto` built.

use std::ffi::CString;
use std::io::Write;
use std::time::Instant;

use crate::CliError;
use crate::transport::{AVAILABILITY_CHECK_INTERVAL, Transport, plural};
use g6_device::{DeviceError, Handle, Hid, Lookup, detect_error};
use g6_proto::status::DeviceStatus;
use g6_proto::wire::{HidReport, UsbRequest, hex};

/// What a USB Audio Control write says until phase 4.
pub const USB_NOT_BUILT: &str = "USB Audio Control (volumes, mutes) isn't built yet in the Rust \
                                 port; only HID settings can be written";

/// The udev rule that lets a normal user open the G6.
pub const UDEV_RULE: &str =
    r#"SUBSYSTEM=="usb", ATTRS{idVendor}=="041e", ATTRS{idProduct}=="3256", TAG+="uaccess""#;

pub struct HidTransport {
    hid: Hid,
    path: CString,
    debug: bool,
    hid_checked_at: Option<Instant>,
    hid_available: bool,
    held: Option<Handle>,
}

fn device_error(e: DeviceError) -> CliError {
    CliError::Msg(e.0)
}

/// Finds the HID interface (number 4) of the G6.
fn detect_hid(hid: &mut Hid) -> Result<CString, CliError> {
    match hid.lookup().map_err(device_error)? {
        Lookup::Found(path) => Ok(path),
        Lookup::NoInterface => Err(CliError::msg(detect_error(true))),
        Lookup::NoDevice => Err(CliError::msg(detect_error(false))),
    }
}

impl HidTransport {
    /// Finds the G6.
    pub fn detect(debug: bool, out: &mut dyn Write) -> Result<Self, CliError> {
        let mut hid = Hid::new().map_err(device_error)?;
        let path = detect_hid(&mut hid)?;
        writeln!(out, "G6 found, HID path {}", path.to_string_lossy())?;
        Ok(HidTransport {
            hid,
            path,
            debug,
            hid_checked_at: None,
            hid_available: false,
            held: None,
        })
    }

    /// The device path as shown to the user.
    pub fn path_repr(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }

    /// Every status query, as `g6 --status` asks them.
    pub fn read_status(&self) -> DeviceStatus {
        self.hid.read_status(&self.path)
    }

    /// Writes each report and reads the answer to it. Only a debug run reads more than one answer per report and
    /// prints them.
    fn write_reports(
        h: &Handle,
        reports: &[HidReport],
        debug: bool,
        out: &mut dyn Write,
    ) -> Result<(), CliError> {
        for r in reports {
            if debug {
                writeln!(out, "  > 00{}", hex(r))?;
            }
            h.write_report(r).map_err(device_error)?;
            loop {
                let response = h.read().map_err(device_error)?;
                if response.is_empty() || !debug {
                    break;
                }
                let list: Vec<String> = response.iter().map(u8::to_string).collect();
                writeln!(out, "  < [{}]", list.join(", "))?;
            }
        }
        writeln!(
            out,
            "sent {} HID {}",
            reports.len(),
            plural(reports.len(), "report", "reports")
        )?;
        Ok(())
    }

    /// The udev hint after a failed open on Linux (the error itself ends the run).
    fn print_open_failure(out: &mut dyn Write) -> Result<(), CliError> {
        writeln!(
            out,
            "On Linux this usually means the current user may not access the device. A file in /etc/udev/rules.d/ \
             with this line grants access:"
        )?;
        writeln!(out, "  {UDEV_RULE}")?;
        writeln!(
            out,
            "Reload the rules afterwards with `sudo udevadm control --reload-rules` and `sudo udevadm trigger`, \
             then replug the G6 if it still fails."
        )?;
        Ok(())
    }
}

impl HidTransport {
    fn check_hid_available(
        &mut self,
        out: &mut dyn Write,
        err: &mut dyn Write,
    ) -> Result<bool, CliError> {
        let due = self
            .hid_checked_at
            .is_none_or(|t| t.elapsed() > AVAILABILITY_CHECK_INTERVAL);
        if due {
            self.hid_checked_at = Some(Instant::now());
            match detect_hid(&mut self.hid) {
                Ok(found) => {
                    self.hid_available = found == self.path;
                    let state = if self.hid_available {
                        "available"
                    } else {
                        "unavailable"
                    };
                    writeln!(out, "HID interface is {state}")?;
                }
                Err(_) => {
                    writeln!(err, "could not check the HID interface")?;
                    self.hid_available = false;
                }
            }
        }
        Ok(self.hid_available)
    }
}

impl Transport for HidTransport {
    fn is_hid_available_to(
        &mut self,
        out: &mut dyn Write,
        err: &mut dyn Write,
    ) -> Result<bool, CliError> {
        self.check_hid_available(out, err)
    }

    fn is_audio_available(&mut self) -> bool {
        false
    }

    fn claim_audio(&mut self, _out: &mut dyn Write) -> Result<(), CliError> {
        Err(CliError::msg(USB_NOT_BUILT))
    }

    fn release_audio(&mut self, _out: &mut dyn Write) -> Result<(), CliError> {
        Ok(())
    }

    fn send_hid(&mut self, reports: &[HidReport], out: &mut dyn Write) -> Result<(), CliError> {
        // the held handle (a lighting effect) and a fresh one fail alike: the error ends the run with exit code 1
        if let Some(h) = &self.held {
            return Self::write_reports(h, reports, self.debug, out);
        }
        let h = match self.hid.open(&self.path) {
            Ok(h) => h,
            Err(e) => {
                let e = device_error(e);
                if cfg!(target_os = "linux") {
                    Self::print_open_failure(out)?;
                }
                return Err(CliError::Msg(format!(
                    "could not open the G6 at {}: {e}",
                    self.path_repr()
                )));
            }
        };
        let [manufacturer, product, serial] =
            h.strings().map(|s| s.unwrap_or_else(|| "unknown".into()));
        writeln!(
            out,
            "opened the G6: manufacturer {manufacturer}, product {product}, serial {serial}"
        )?;
        h.set_nonblocking().map_err(device_error)?;
        Self::write_reports(&h, reports, self.debug, out)
    }

    fn send_usb(&mut self, _requests: &[UsbRequest], _out: &mut dyn Write) -> Result<(), CliError> {
        Err(CliError::msg(USB_NOT_BUILT))
    }

    fn sends_usb(&self) -> bool {
        false
    }

    fn hold_hid_open(&mut self) -> Result<(), CliError> {
        if self.held.is_none() {
            let h = self.hid.open(&self.path).map_err(device_error)?;
            h.set_nonblocking().map_err(device_error)?;
            self.held = Some(h);
        }
        Ok(())
    }

    fn end_hid_hold(&mut self) {
        self.held = None;
    }

    fn query(&mut self, payload: &[u8]) -> Option<HidReport> {
        self.hid.ask(&self.path, payload)
    }
}

#[cfg(test)]
mod tests {
    use super::UDEV_RULE;
    use g6_device::{PRODUCT_ID, VENDOR_ID};

    #[test]
    fn udev_rule_names_the_g6_and_grants_the_user() {
        assert!(UDEV_RULE.contains(&format!("idVendor}}==\"{VENDOR_ID:04x}\"")));
        assert!(UDEV_RULE.contains(&format!("idProduct}}==\"{PRODUCT_ID:04x}\"")));
        assert!(UDEV_RULE.contains("uaccess"));
    }
}
