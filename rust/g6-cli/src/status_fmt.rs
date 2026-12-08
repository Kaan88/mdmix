//! `--status` output, as text or JSON.
//!
//! The mixer part (volumes from the OS audio stack, `g6-osaudio`) is passed in separately; without it it is `null` /
//! left out.

use crate::pyval::{PyVal, dumps_indent2};
use g6_osaudio::clock::{self, ClockSource};
use g6_osaudio::settings::{OsSettings, format_settings_rows};
use g6_osaudio::{EndpointEntry, Mixer, format_mixer_rows};
use g6_proto::model::{DacFilter, SbxControl};
use g6_proto::numtext::short_g;
use g6_proto::params::EQ_BAND_LABELS;
use g6_proto::status::DeviceStatus;

fn opt<T>(v: Option<T>, f: impl FnOnce(T) -> PyVal) -> PyVal {
    v.map_or(PyVal::None, f)
}

fn s(v: &Option<String>) -> PyVal {
    opt(v.as_ref(), PyVal::str)
}

fn b(v: Option<bool>) -> PyVal {
    opt(v, PyVal::Bool)
}

fn dict(items: Vec<(&str, PyVal)>) -> PyVal {
    PyVal::Dict(items.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// The status as a JSON value, with no mixer.
pub fn status_to_pyval(st: &DeviceStatus) -> PyVal {
    status_to_pyval_with_mixer(st, None)
}

fn endpoint_dict(items: &[(String, EndpointEntry)]) -> PyVal {
    PyVal::Dict(
        items
            .iter()
            .map(|(name, e)| {
                let v = dict(vec![
                    ("level_percent", PyVal::int(e.level_percent)),
                    ("level_db", PyVal::Float(e.level_db)),
                    ("muted", PyVal::Bool(e.muted)),
                    ("default", PyVal::Bool(e.default)),
                ]);
                (name.clone(), v)
            })
            .collect(),
    )
}

/// The `mixer` object of the JSON status.
pub fn mixer_to_pyval(m: &Mixer) -> PyVal {
    let monitoring = PyVal::Dict(
        m.monitoring
            .iter()
            .map(|(name, e)| {
                let v = dict(vec![
                    ("level_db", opt(e.level_db, PyVal::Float)),
                    ("muted", b(e.muted)),
                ]);
                (name.clone(), v)
            })
            .collect(),
    );
    dict(vec![
        ("playback", endpoint_dict(&m.playback)),
        ("recording", endpoint_dict(&m.recording)),
        ("monitoring", monitoring),
        ("speaker_layout", s(&m.speaker_layout)),
    ])
}

/// The `windows` object of the JSON status: the Windows sound settings besides the volumes.
pub fn os_settings_to_pyval(s: &OsSettings) -> PyVal {
    let defaults = opt(s.defaults.as_ref(), |list| {
        PyVal::Dict(
            list.iter()
                .map(|d| {
                    let flow = match d.flow {
                        g6_osaudio::Flow::Playback => "playback",
                        g6_osaudio::Flow::Recording => "recording",
                    };
                    let v = dict(vec![
                        ("flow", PyVal::str(flow)),
                        ("default_device", PyVal::Bool(d.default_device)),
                        (
                            "default_communication",
                            PyVal::Bool(d.default_communication),
                        ),
                    ]);
                    (d.name.clone(), v)
                })
                .collect(),
        )
    });
    let balance = opt(s.balance.as_ref(), |list| {
        let side = |flow| {
            PyVal::Dict(
                list.iter()
                    .filter(|(f, _, _)| *f == flow)
                    .map(|(_, name, b)| (name.clone(), PyVal::int(*b)))
                    .collect(),
            )
        };
        dict(vec![
            ("playback", side(g6_osaudio::Flow::Playback)),
            ("recording", side(g6_osaudio::Flow::Recording)),
        ])
    });
    dict(vec![("defaults", defaults), ("balance", balance)])
}

/// The status as a JSON value, with the mixer read separately.
pub fn status_to_pyval_with_mixer(st: &DeviceStatus, mixer: Option<&Mixer>) -> PyVal {
    let sbx = opt(st.sbx.as_ref(), |effects| {
        PyVal::Dict(
            SbxControl::ALL
                .iter()
                .zip(effects)
                .map(|(e, state)| {
                    let v = dict(vec![
                        ("enabled", b(state.enabled)),
                        ("level", opt(state.level, PyVal::int)),
                    ]);
                    (e.key().to_string(), v)
                })
                .collect(),
        )
    });
    let bands = opt(st.eq_bands_db.as_ref(), |bands| {
        PyVal::Dict(
            EQ_BAND_LABELS
                .iter()
                .zip(bands)
                .map(|(f, db)| (f.to_string(), opt(*db, PyVal::Float)))
                .collect(),
        )
    });
    let recording = opt(st.recording.as_ref(), |r| {
        dict(vec![
            ("noise_reduction", b(r.noise_reduction)),
            (
                "noise_reduction_level",
                opt(r.noise_reduction_level, PyVal::int),
            ),
            (
                "acoustic_echo_cancellation",
                b(r.acoustic_echo_cancellation),
            ),
            ("smart_volume", b(r.smart_volume)),
            ("mic_eq", b(r.mic_eq)),
            ("voice_morph", b(r.voice_morph)),
        ])
    });
    dict(vec![
        ("firmware", s(&st.firmware)),
        ("output", s(&st.output)),
        ("decoder_mode", s(&st.decoder_mode)),
        ("dac_filter", s(&st.dac_filter)),
        ("direct_mode", b(st.direct_mode)),
        ("spdif_direct", b(st.spdif_direct)),
        (
            "line_out_headphone_virtualization",
            b(st.line_out_headphone_virtualization),
        ),
        ("rgb_enabled", b(st.rgb_enabled)),
        ("ring_enabled", b(st.ring_enabled)),
        (
            "mode_flags",
            opt(st.mode_flags, |(x, y)| {
                PyVal::List(vec![
                    PyVal::str(format!("0x{x:02x}")),
                    PyVal::str(format!("0x{y:02x}")),
                ])
            }),
        ),
        ("sbx", sbx),
        ("smart_volume_mode", s(&st.smart_volume_mode)),
        ("eq_enabled", b(st.eq_enabled)),
        ("eq_preamp_db", opt(st.eq_preamp_db, PyVal::Float)),
        ("eq_bands_db", bands),
        (
            "mic_boost_db",
            opt(st.mic_boost_db, |v| PyVal::int(v.into())),
        ),
        ("sbx_enabled", b(st.sbx_enabled)),
        ("scout_mode", b(st.scout_mode)),
        ("voice_clarity", b(st.voice_clarity)),
        ("recording", recording),
        ("mic_eq_preset", s(&st.mic_eq_preset)),
        ("voice_morph_voice", s(&st.voice_morph_voice)),
        ("mixer", mixer.map_or(PyVal::None, mixer_to_pyval)),
    ])
}

/// A row value: unknown, a switch, or text.
enum Cell {
    /// No row at all.
    Skip,
    Unknown,
    Switch(bool),
    Text(String),
}

impl Cell {
    fn render(&self) -> String {
        match self {
            Cell::Skip | Cell::Unknown => "unknown".into(),
            Cell::Switch(true) => "on".into(),
            Cell::Switch(false) => "off".into(),
            Cell::Text(t) => t.clone(),
        }
    }
}

fn text(v: &Option<String>) -> Cell {
    v.as_ref().map_or(Cell::Unknown, |t| Cell::Text(t.clone()))
}

fn switch(v: Option<bool>) -> Cell {
    v.map_or(Cell::Unknown, Cell::Switch)
}

/// A switch inside a longer value.
fn on_off(v: Option<bool>) -> String {
    switch(v).render()
}

fn level(v: Option<i64>) -> String {
    v.map_or("unknown".into(), |l| l.to_string())
}

/// The status as text.
pub fn format_status(st: &DeviceStatus, as_json: bool) -> String {
    format_status_with_mixer(st, None, as_json)
}

/// The status as text, or as JSON, with the mixer read separately.
pub fn format_status_with_mixer(st: &DeviceStatus, mixer: Option<&Mixer>, as_json: bool) -> String {
    format_status_full(st, mixer, None, as_json)
}

/// As [`format_status_with_mixer`], plus the Windows sound settings: rows at the end of the Mixer section, and a
/// `windows` key at the end of the JSON (left out without them).
pub fn format_status_full(
    st: &DeviceStatus,
    mixer: Option<&Mixer>,
    os: Option<&OsSettings>,
    as_json: bool,
) -> String {
    format_status_clock(st, mixer, os, None, as_json)
}

/// The clock source row's text: the item, and a note when it does not go with Direct mode.
pub fn clock_text(clock: &Result<ClockSource, String>, direct: Option<bool>) -> String {
    match clock {
        Ok(c) => match c.matches(direct) {
            Some(false) => format!(
                "{} (does not match direct mode {}: ALSA should say '{}'; `g6 --playback-direct-mode {}` sets it)",
                c.item,
                on_off(direct),
                clock::item_for(direct == Some(true)),
                if direct == Some(true) {
                    "Enabled"
                } else {
                    "Disabled"
                }
            ),
            _ => c.item.clone(),
        },
        Err(e) => format!("unknown ({e})"),
    }
}

/// As [`format_status_full`], plus Linux's ALSA clock source (`g6_osaudio::clock`): a row after Direct mode, and
/// a `clock_source` key at the end of the JSON (`null` when it can't be read); left out where there is none.
pub fn format_status_clock(
    st: &DeviceStatus,
    mixer: Option<&Mixer>,
    os: Option<&OsSettings>,
    clock: Option<&Result<ClockSource, String>>,
    as_json: bool,
) -> String {
    if as_json {
        let mut v = status_to_pyval_with_mixer(st, mixer);
        if let (Some(os), PyVal::Dict(items)) = (os, &mut v) {
            items.push(("windows".to_string(), os_settings_to_pyval(os)));
        }
        if let (Some(c), PyVal::Dict(items)) = (clock, &mut v) {
            let item = c
                .as_ref()
                .map_or(PyVal::None, |c| PyVal::Str(c.item.clone()));
            items.push(("clock_source".to_string(), item));
        }
        return dumps_indent2(&v);
    }
    let dac = st
        .dac_filter
        .as_ref()
        .map(|code| DacFilter::from_name(code).map_or(code.clone(), |f| f.label().to_string()));
    let mut sections: Vec<(&str, Vec<(String, String)>)> = Vec::new();
    let mut section = |title: &'static str, rows: Vec<(&str, Cell)>| {
        let rows = rows
            .into_iter()
            .filter(|(_, cell)| !matches!(cell, Cell::Skip))
            .map(|(label, cell)| (label.to_string(), cell.render()))
            .collect();
        sections.push((title, rows));
    };

    section(
        "Device",
        vec![
            ("firmware", text(&st.firmware)),
            ("output", text(&st.output)),
        ],
    );
    section(
        "Playback",
        vec![
            ("decoder mode", text(&st.decoder_mode)),
            ("DAC filter", text(&dac)),
            ("direct mode", switch(st.direct_mode)),
            (
                "clock source (ALSA)",
                clock.map_or(Cell::Skip, |c| Cell::Text(clock_text(c, st.direct_mode))),
            ),
            ("S/PDIF direct mode", switch(st.spdif_direct)),
            (
                "line-out virtualization",
                switch(st.line_out_headphone_virtualization),
            ),
        ],
    );
    section(
        "Lighting",
        vec![
            ("RGB light", switch(st.rgb_enabled)),
            ("volume ring", switch(st.ring_enabled)),
        ],
    );
    let mut sbx = vec![
        ("SBX", switch(st.sbx_enabled)),
        ("scout mode", switch(st.scout_mode)),
    ];
    if let Some(effects) = &st.sbx {
        for (effect, state) in SbxControl::ALL.iter().zip(effects) {
            let mut value = format!("{}, level {}", on_off(state.enabled), level(state.level));
            if *effect == SbxControl::SmartVolume
                && let Some(mode) = st.smart_volume_mode.as_ref().filter(|m| !m.is_empty())
            {
                value += &format!(", preset {mode}");
            }
            let label = match effect {
                SbxControl::Surround => "surround",
                SbxControl::Crystalizer => "crystalizer",
                SbxControl::Bass => "bass",
                SbxControl::SmartVolume => "smart volume",
                SbxControl::DialogPlus => "Dialog+",
            };
            sbx.push((label, Cell::Text(value)));
        }
    }
    section("SBX", sbx);
    let mut eq = vec![("equalizer", switch(st.eq_enabled))];
    if let Some(bands) = &st.eq_bands_db {
        let db = |v: Option<f64>| v.map_or("unknown".into(), short_g);
        eq.push(("preamp (dB)", Cell::Text(db(st.eq_preamp_db))));
        let bands: Vec<String> = EQ_BAND_LABELS
            .iter()
            .zip(bands)
            .map(|(f, v)| format!("{f}:{}", db(*v)))
            .collect();
        eq.push(("bands (dB)", Cell::Text(bands.join(" "))));
    }
    section("Equalizer", eq);
    let mut rec = vec![
        (
            "mic boost",
            st.mic_boost_db
                .map_or(Cell::Unknown, |v| Cell::Text(format!("{v} dB"))),
        ),
        ("voice clarity", switch(st.voice_clarity)),
    ];
    if let Some(r) = &st.recording {
        rec.push((
            "noise reduction",
            Cell::Text(format!(
                "{}, level {}",
                on_off(r.noise_reduction),
                level(r.noise_reduction_level)
            )),
        ));
        rec.push(("echo cancellation", switch(r.acoustic_echo_cancellation)));
        rec.push(("mic smart volume", switch(r.smart_volume)));
        let mut mic_eq = on_off(r.mic_eq);
        if let Some(p) = st.mic_eq_preset.as_ref().filter(|p| !p.is_empty()) {
            mic_eq += &format!(", preset {p}");
        }
        rec.push(("mic equalizer", Cell::Text(mic_eq)));
        let mut morph = on_off(r.voice_morph);
        if let Some(v) = st.voice_morph_voice.as_ref().filter(|v| !v.is_empty()) {
            morph += &format!(", voice {v}");
        }
        rec.push(("voice morph", Cell::Text(morph)));
    }
    section("Recording", rec);

    let mut lines: Vec<String> = Vec::new();
    for (title, rows) in &sections {
        lines.push(title.to_string());
        lines.extend(
            rows.iter()
                .map(|(label, value)| format!("  {label:<24}{value}")),
        );
    }
    let os_rows = os.map(format_settings_rows).unwrap_or_default();
    if mixer.is_some() || !os_rows.is_empty() {
        lines.push("Mixer".to_string());
        let rows = mixer.map(format_mixer_rows).unwrap_or_default();
        lines.extend(
            rows.iter()
                .chain(&os_rows)
                .map(|(label, text)| format!("  {label:<24}{text}")),
        );
    }
    lines.join("\n")
}

#[cfg(test)]
mod mixer_tests {
    use super::*;

    // the full text and JSON are snapshot-tested in tests/cli.rs
    #[test]
    fn no_mixer_means_null_and_no_rows() {
        let st = DeviceStatus::default();
        assert!(format_status(&st, true).contains("\"mixer\": null"));
        assert!(!format_status(&st, false).contains("playback volume"));
    }
}
