//! The Profiles page: saving and loading every sound setting to a file, and what the G6 says about itself.

use super::prelude::*;

pub(crate) fn dl(label: &str, text: impl Into<String>) -> Item {
    row(label, value(text)).item()
}

pub fn device_rows(s: &DeviceStatus) -> Vec<(&'static str, String)> {
    let gone = if s.direct_mode == Some(true) {
        facts::NOT_REPORTED
    } else {
        DASH
    };
    vec![
        (
            "Firmware",
            s.firmware.clone().unwrap_or_else(|| DASH.into()),
        ),
        ("Output", s.output.clone().unwrap_or_else(|| DASH.into())),
        ("Direct mode", facts::on_off(s.direct_mode)),
        ("SPDIF-Out Direct", facts::on_off(s.spdif_direct)),
        (
            "Decoder mode",
            s.decoder_mode.clone().unwrap_or_else(|| gone.into()),
        ),
        (
            "DAC filter",
            facts::filter_label(s).unwrap_or_else(|| gone.into()),
        ),
        ("SBX", facts::on_off(s.sbx_enabled)),
        ("Scout Mode", facts::on_off(s.scout_mode)),
        ("Equalizer", facts::on_off(s.eq_enabled)),
        (
            "Mic boost",
            s.mic_boost_db.map_or(DASH.into(), |d| format!("{d} dB")),
        ),
    ]
}

/// The Profiles page: saving and loading every sound setting, and what the G6 says about itself. The app's own
/// settings (theme, corners) are the settings dialog's.
pub(crate) fn profiles(m: &Model) -> Vec<Card<'static>> {
    let s = &m.status;
    let mut status: Vec<Item> = device_rows(s)
        .into_iter()
        .map(|(l, v)| {
            if l == "Firmware" {
                row(
                    l,
                    Ctl::Value {
                        text: v,
                        mono: true,
                    },
                )
                .item()
            } else {
                dl(l, v)
            }
        })
        .collect();
    if m.os.speaker_setup {
        status.push(dl("Speaker setup", DASH));
    }
    status.push(dl("Transport", "HID, interface 4"));
    status.push(
        row(
            "Read the status again",
            Ctl::Button {
                label: "Read again".into(),
                hit: Hit::Refresh,
            },
        )
        .item(),
    );
    vec![
        Card::new("Profiles", profile_rows()),
        Card::new("Device status", status),
    ]
}

/// The label and help of each profile button, on this page and on the settings dialog's Profiles page.
pub fn profile_words(f: intent::ProfileFile) -> (&'static str, &'static str) {
    match f {
        intent::ProfileFile::Save => (
            "Save to a file",
            "Every setting the G6 reports, as g6 --profile-save writes it.",
        ),
        intent::ProfileFile::Load => (
            "Load from a file",
            "Every value is checked before the first is written: a file that is refused changes nothing. The same \
             files as g6 --profile-load.",
        ),
    }
}

/// The Profiles card: a button for each of [`intent::ProfileFile`].
fn profile_rows() -> Vec<Item> {
    intent::ProfileFile::ALL
        .into_iter()
        .map(|f| {
            let (label, help) = profile_words(f);
            row(
                label,
                Ctl::Button {
                    label: f.label().into(),
                    hit: Hit::Run(Job::Profile(f)),
                },
            )
            .help(help)
            .item()
        })
        .collect()
}
