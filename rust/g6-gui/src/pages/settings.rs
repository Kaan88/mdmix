//! The Settings page: what the G6 says about itself, and the app's own appearance settings.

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

pub(crate) fn settings(m: &Model, prefs: &Prefs) -> Vec<Card<'static>> {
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
        Card::new(
            "Profiles",
            vec![Item::Note(
                "A profile loads many settings onto the G6 at once, so profiles come with the write path. The command line has them today: g6 --profile-save and --profile-load.".into(),
            )],
        ),
        Card::new("Device status", status),
        Card::new("Appearance", appearance_rows(prefs)).span(),
    ]
}

pub fn appearance_rows(prefs: &Prefs) -> Vec<Item> {
    vec![
        row(
            "Theme",
            live_seg(&Theme::LABELS, Some(prefs.theme.index()), Hit::Theme),
        )
        .item(),
        row(
            "Window backdrop",
            live_seg(
                &Backdrop::LABELS,
                Some(prefs.backdrop.index()),
                Hit::Backdrop,
            ),
        )
        .help(Backdrop::HELP)
        .item(),
        row(
            "Window corners",
            live_seg(&Corners::LABELS, Some(prefs.corners.index()), Hit::Corners),
        )
        .help(corners_help())
        .item(),
    ]
}

pub(crate) fn corners_help() -> &'static str {
    mdshared_ui::corners::setting_help()
}
