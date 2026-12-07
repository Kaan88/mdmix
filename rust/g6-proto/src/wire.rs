//! What goes over the cable: 64-byte HID reports and USB Audio Class SET_CUR requests, plus the hex helpers the
//! vectors and transcripts use.

use std::fmt;

/// Every HID report is this long. hidapi wants a report id `0x00` in front; it is not part of these bytes.
pub const REPORT_LEN: usize = 64;

/// One HID report without the report id.
pub type HidReport = [u8; REPORT_LEN];

/// The first byte of every report the G6 takes or gives.
pub const LEAD: u8 = 0x5a;

/// A report holding `bytes` and zeros after them.
///
/// # Panics
/// If `bytes` is longer than a report; every caller passes a fixed, short slice.
pub fn hid(bytes: &[u8]) -> HidReport {
    let mut r = [0u8; REPORT_LEN];
    r[..bytes.len()].copy_from_slice(bytes);
    r
}

/// A USB Audio Class control request from the host to the AudioControl interface.
///
/// The three 16-bit fields are kept as their two wire bytes (little-endian), the form `tests/vectors/writes.json`
/// stores; the `*_le` getters give the numbers.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct UsbRequest {
    pub bm_request_type: u8,
    pub b_request: u8,
    pub w_value: [u8; 2],
    pub w_index: [u8; 2],
    pub w_length: [u8; 2],
    pub data: Vec<u8>,
}

/// Host to device, class request, interface recipient.
pub const CLASS_OUT: u8 = 0x21;
/// The SET_CUR request code.
pub const SET_CUR: u8 = 0x01;

impl UsbRequest {
    /// SET_CUR of control selector `selector`, channel `channel`, on entity `unit` of interface 0.
    pub fn set_cur(selector: u8, channel: u8, unit: u8, data: &[u8]) -> Self {
        let len = u16::try_from(data.len()).expect("a control request carries at most 64 KiB");
        UsbRequest {
            bm_request_type: CLASS_OUT,
            b_request: SET_CUR,
            w_value: [channel, selector],
            w_index: [0x00, unit],
            w_length: len.to_le_bytes(),
            data: data.to_vec(),
        }
    }

    pub fn w_value_le(&self) -> u16 {
        u16::from_le_bytes(self.w_value)
    }

    pub fn w_index_le(&self) -> u16 {
        u16::from_le_bytes(self.w_index)
    }

    pub fn w_length_le(&self) -> u16 {
        u16::from_le_bytes(self.w_length)
    }
}

/// A group of writes that go out together: HID reports or audio-class requests, never both.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Batch {
    Hid(Vec<HidReport>),
    Usb(Vec<UsbRequest>),
}

/// A value a builder will not turn into bytes, with the reason.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ProtoError(pub String);

impl fmt::Display for ProtoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ProtoError {}

pub(crate) fn refuse<T>(msg: impl Into<String>) -> Result<T, ProtoError> {
    Err(ProtoError(msg.into()))
}

/// Lower-case hex without separators.
pub fn hex(bytes: &[u8]) -> String {
    use fmt::Write;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// Reads an even-length hex string; `None` for anything else.
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// A report stored without its trailing zeros, made whole again. `None` when it is too long to be one.
pub fn pad_report(bytes: &[u8]) -> Option<HidReport> {
    (bytes.len() <= REPORT_LEN).then(|| hid(bytes))
}

/// A report as the vectors keep it: hex, trailing zeros dropped.
pub fn trimmed_hex(r: &HidReport) -> String {
    let end = r.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1);
    hex(&r[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_cur_lays_out_the_fields() {
        let r = UsbRequest::set_cur(0x02, 0x01, 0x04, &[0x00, 0x09]);
        assert_eq!(r.w_value_le(), 0x0201);
        assert_eq!(r.w_index_le(), 0x0400);
        assert_eq!(r.w_length_le(), 2);
    }

    #[test]
    fn hex_round_trip() {
        assert_eq!(unhex("5a2c01"), Some(vec![0x5a, 0x2c, 0x01]));
        assert_eq!(unhex("5a2"), None);
        assert_eq!(
            trimmed_hex(&hid(&[0x5a, 0x2c, 0x01, 0x01, 0x00])),
            "5a2c0101"
        );
    }
}
