//! The G6's volumes, mutes, speaker setup and output peak level, read and written through the operating system's
//! audio stack.
//!
//! On Windows the reads go through Core Audio (`IMMDeviceEnumerator`, `IAudioEndpointVolume`, the endpoints'
//! `IDeviceTopology`, `PKEY_AudioEndpoint_PhysicalSpeakers`, `IAudioMeterInformation`); the writes set an endpoint's
//! Windows volume and mute (`IAudioEndpointVolume::SetMasterVolumeLevelScalar` / `SetMute`) or a topology part's
//! (`IAudioMute::SetMute`, `IAudioVolumeLevel::SetLevelUniform`), with a null event context so nothing is told a
//! person moved it. On macOS they go through Core Audio's `AudioObject` properties (`mac.rs`). On Linux they go
//! through the G6's ALSA mixer controls with `amixer` (`alsa.rs`, `alsa_sys.rs`); the sound server is asked only
//! which device is its default. Every other platform gets `None` / an error ("not available").
//!
//! The mapping and formatting code is pure and tested. The `win*.rs` modules talk to COM. Each public audio
//! read initialises COM (MTA) on the calling thread and uses its interface
//! pointers on that thread only. [`OutputMeter`] holds COM pointers, so it is neither `Send` nor `Sync`: open it on
//! the thread that polls it.

#![deny(unsafe_code)]

use std::time::{Duration, Instant};

#[cfg(any(target_os = "linux", test))]
mod alsa;
#[cfg(target_os = "linux")]
mod alsa_sys;
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod mac;
#[cfg(any(target_os = "macos", test))]
mod mac_logic;
#[cfg(windows)]
#[allow(unsafe_code)]
mod win;
#[cfg(windows)]
#[allow(unsafe_code)]
mod win_desktop;
#[cfg(windows)]
#[allow(unsafe_code)]
mod win_settings;
#[cfg(windows)]
#[allow(unsafe_code)]
mod win_stream;

/// The system the OS audio settings belong to, as messages name it: "Windows", "macOS" or "Linux"; "this system"
/// elsewhere.
pub const OS_NAME: &str = if cfg!(windows) {
    "Windows"
} else if cfg!(target_os = "macos") {
    "macOS"
} else if cfg!(target_os = "linux") {
    "Linux"
} else {
    "this system"
};

pub mod clock;
pub mod desktop;

pub mod settings;
pub mod signal;

/// Read an installer path as native UTF-16, without going through console output.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn install_location(install_key: &str, per_user: bool) -> Option<std::path::PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegGetValueW,
    };
    use windows::core::{HSTRING, w};

    let root = if per_user {
        HKEY_CURRENT_USER
    } else {
        HKEY_LOCAL_MACHINE
    };
    let key = HSTRING::from(install_key);
    let mut value = vec![0_u16; 32768];
    let mut bytes = u32::try_from(value.len() * 2).ok()?;
    // SAFETY: key and value name are NUL-terminated. The buffer is writable for the
    // advertised byte count, and the API writes the actual size back through bytes.
    let result = unsafe {
        RegGetValueW(
            root,
            &key,
            w!("InstallLocation"),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            None,
            Some(value.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if result.0 != 0 || !bytes.is_multiple_of(2) {
        return None;
    }
    let end = value
        .get(..usize::try_from(bytes / 2).ok()?)?
        .iter()
        .position(|&c| c == 0)?;
    (end != 0).then(|| OsString::from_wide(&value[..end]).into())
}

/// Substrings of the endpoint names Windows gives the G6.
pub const G6_NAME_MARKERS: [&str; 2] = ["BlasterX G6", "Blaster X G6"];

/// Whether an endpoint is the G6's: a case-insensitive match on [`G6_NAME_MARKERS`].
pub fn is_g6_endpoint(name: &str) -> bool {
    let name = name.to_lowercase();
    G6_NAME_MARKERS
        .iter()
        .any(|m| name.contains(&m.to_lowercase()))
}

/// `short_name`: 'External Mic (Sound BlasterX G6)' -> 'External Mic'.
pub fn short_name(endpoint_name: &str) -> &str {
    endpoint_name
        .split_once(" (")
        .map_or(endpoint_name, |(head, _)| head)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Playback,
    Recording,
}

/// One G6 endpoint (`EndpointVolume`).
#[derive(Clone, Debug, PartialEq)]
pub struct EndpointVolume {
    /// Windows endpoint name, e.g. 'Speakers (Sound BlasterX G6)'.
    pub name: String,
    pub flow: Flow,
    pub level_db: f64,
    /// Windows' scalar volume, as the Windows mixer and SBC show it.
    pub level_percent: i64,
    pub muted: bool,
    pub is_default: bool,
}

/// The range a topology part's level can be set to, in dB (`IAudioVolumeLevel::GetLevelRange`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LevelRange {
    pub min_db: f64,
    pub max_db: f64,
    pub step_db: f64,
}

impl LevelRange {
    /// The range if it can be clamped into (finite ends, min not above max, finite step), else `None`.
    pub fn checked(self) -> Option<Self> {
        let ok = self.min_db.is_finite()
            && self.max_db.is_finite()
            && self.step_db.is_finite()
            && self.min_db <= self.max_db;
        ok.then_some(self)
    }
}

/// A volume and/or mute control inside the device topology (`TopologyControl`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TopologyControl {
    pub name: String,
    /// Per channel.
    pub level_db: Vec<f64>,
    pub muted: Option<bool>,
    /// `None` when the part doesn't report a range (the level then can't be set).
    pub level_range: Option<LevelRange>,
}

/// A playback or recording entry of the mixer (`level_percent`, `level_db`, `muted`, `default`).
#[derive(Clone, Debug, PartialEq)]
pub struct EndpointEntry {
    pub level_percent: i64,
    pub level_db: f64,
    pub muted: bool,
    pub default: bool,
    /// How far, in percent, a written volume may read back from the asked one because the scale moves in steps:
    /// half the largest step, rounded up. `None`: one percent (Windows' and macOS's scalar).
    pub percent_slack: Option<i64>,
}

/// A monitoring entry (`level_db`, `muted`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MonitoringEntry {
    pub level_db: Option<f64>,
    pub muted: Option<bool>,
    /// `None` when the part doesn't report a range: its level stays read only.
    pub level_range: Option<LevelRange>,
}

/// The `mixer` part of the status. Each list keeps the order its entries were first seen in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mixer {
    pub playback: Vec<(String, EndpointEntry)>,
    pub recording: Vec<(String, EndpointEntry)>,
    pub monitoring: Vec<(String, MonitoringEntry)>,
    pub speaker_layout: Option<String>,
}

/// Driver part names on the playback path -> SBC Mixer "Monitoring" labels.
pub const MONITORING_LABELS: [(&str, &str); 3] = [
    ("Microphone", "External Mic"),
    ("Auxiliary", "Line In"),
    ("SPDIF-In", "SPDIF In"),
];
/// The output itself; already reported as the playback endpoint.
pub const OUTPUT_PART: &str = "Speaker";

/// Adds `key` to an ordered list of pairs unless it is there: the first endpoint of a name is kept (the backends
/// already keep one G6's endpoints only; see [`one_g6`]).
fn set<V>(items: &mut Vec<(String, V)>, key: &str, value: V) {
    if !items.iter().any(|(k, _)| k == key) {
        items.push((key.to_string(), value));
    }
}

/// Whether Windows numbered the endpoint as a further copy of a device: 'Speakers (2- Sound BlasterX G6)'.
fn numbered_copy(name: &str) -> bool {
    name.split_once(" (").is_some_and(|(_, tail)| {
        let digits = tail.chars().take_while(char::is_ascii_digit).count();
        digits > 0 && tail[digits..].starts_with("- ")
    })
}

/// The endpoints of one physical G6, from `items` (name, container id, item) of every direction. Endpoints are
/// grouped by container (the physical device; `None`, unreadable, is a group of its own); the group picked is the
/// first with a name Windows did not number ('2- ...'), else the first. Within it the first of each short name of
/// each direction (`flow_of`) is kept. The flag says whether anything was dropped, i.e. more than one G6 seems to
/// be connected.
pub fn one_g6<T, K: PartialEq>(
    items: Vec<(String, Option<String>, T)>,
    flow_of: impl Fn(&T) -> K,
) -> (Vec<(String, T)>, bool) {
    // Endpoints whose container could not be read are taken to be of the one known container only when nothing
    // hints at a second unit: exactly one distinct container was read AND no two endpoints share a direction and
    // short name. One G6 has each (direction, name) once, so a repeat means a second unit whose endpoints could be
    // among the unreadable ones; folding them in could then merge two units. (Numbered names alone are no such
    // hint: a single reinstalled G6 may carry '2- ...' on every endpoint.) Otherwise one G6 with a failed read is
    // not two G6s.
    let mut known: Vec<&String> = Vec::new();
    for c in items.iter().filter_map(|(_, c, _)| c.as_ref()) {
        if !known.contains(&c) {
            known.push(c);
        }
    }
    let repeated = items.iter().enumerate().any(|(i, (n, _, t))| {
        items[..i]
            .iter()
            .any(|(m, _, u)| flow_of(u) == flow_of(t) && short_name(m) == short_name(n))
    });
    let items = match known.as_slice() {
        [only] if !repeated => {
            let only = (*only).clone();
            items
                .into_iter()
                .map(|(n, c, t)| (n, Some(c.unwrap_or_else(|| only.clone())), t))
                .collect()
        }
        _ => items,
    };
    let mut containers: Vec<Option<String>> = Vec::new();
    for (_, c, _) in &items {
        if !containers.contains(c) {
            containers.push(c.clone());
        }
    }
    let unnumbered =
        |c: &Option<String>| items.iter().any(|(n, ic, _)| ic == c && !numbered_copy(n));
    let chosen = containers
        .iter()
        .find(|c| unnumbered(c))
        .or(containers.first())
        .cloned();
    let mut dropped = containers.len() > 1;
    let mine: Vec<(String, T)> = items
        .into_iter()
        .filter(|(_, c, _)| Some(c) == chosen.as_ref())
        .map(|(n, _, t)| (n, t))
        .collect();
    let (kept, dup) = first_of_each_name(mine, flow_of);
    dropped |= dup;
    (kept, dropped)
}

/// The first item of each (direction, short name), in order, and whether any were dropped. Keyed per direction so
/// an endpoint of one direction never hides one of the other that happens to share its name.
fn first_of_each_name<T, K: PartialEq>(
    items: Vec<(String, T)>,
    flow_of: impl Fn(&T) -> K,
) -> (Vec<(String, T)>, bool) {
    let mut out: Vec<(String, T)> = Vec::new();
    let mut dropped = false;
    for (name, item) in items {
        let flow = flow_of(&item);
        if out
            .iter()
            .any(|(n, i)| flow_of(i) == flow && short_name(n) == short_name(&name))
        {
            dropped = true;
        } else {
            out.push((name, item));
        }
    }
    (out, dropped)
}

/// Where warnings go besides stderr: a windowed app has no console, so it hands its log here.
static WARN_SINK: std::sync::OnceLock<fn(&str)> = std::sync::OnceLock::new();

/// Sends this crate's warnings to `sink` as well as stderr (the first call wins).
pub fn set_warn_sink(sink: fn(&str)) {
    let _ = WARN_SINK.set(sink);
}

/// Says once per process, on stderr and to the warning sink, that more than one G6 is connected and one is used.
pub fn warn_many_g6() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let msg = "more than one Sound BlasterX G6 is connected; mdmix uses one of them.";
        eprintln!("warning: {msg}");
        if let Some(sink) = WARN_SINK.get() {
            sink(msg);
        }
    });
}

/// The label SBC's Mixer uses for a driver part: 'Microphone Volume' -> 'External Mic'. Unknown names keep the
/// driver's base name.
pub fn monitoring_label(part_name: &str) -> &str {
    let mut base = part_name;
    // ' Volume', then ' Mute', each taken off at most once
    for suffix in [" Volume", " Mute"] {
        if let Some(b) = base.strip_suffix(suffix) {
            base = b;
        }
    }
    MONITORING_LABELS
        .iter()
        .find(|(k, _)| *k == base)
        .map_or(base, |(_, v)| v)
}

/// Merges the '<X> Volume' and '<X> Mute' parts into one entry per label. Unknown names keep the driver's name.
pub fn group_monitoring(controls: &[TopologyControl]) -> Vec<(String, MonitoringEntry)> {
    let mut out: Vec<(String, MonitoringEntry)> = Vec::new();
    for ctl in controls {
        let base = monitoring_label(&ctl.name);
        if base == OUTPUT_PART {
            continue;
        }
        let idx = match out.iter().position(|(k, _)| k == base) {
            Some(i) => i,
            None => {
                out.push((base.to_string(), MonitoringEntry::default()));
                out.len() - 1
            }
        };
        let entry = &mut out[idx].1;
        // a part with any level counts, a lone 0.0 included
        // The first part of a label wins, as it does for the write (`monitoring_part`), so both act on one part.
        if let (Some(first), None) = (ctl.level_db.first(), entry.level_db) {
            entry.level_db = Some(*first);
        }
        if ctl.muted.is_some() && ctl.name.ends_with(" Mute") && entry.muted.is_none() {
            entry.muted = ctl.muted;
        }
        // The level part is the one that reports a range; a mute part doesn't clear it.
        if let (Some(range), None) = (ctl.level_range, entry.level_range) {
            entry.level_range = Some(range);
        }
    }
    out
}

type Entries = Vec<(String, EndpointEntry)>;

/// `endpoints_by_flow`: (playback, recording) keyed by short name; a repeated name (a second G6) keeps the first entry.
pub fn endpoints_by_flow(endpoints: &[EndpointVolume]) -> (Entries, Entries) {
    let (mut playback, mut recording) = (Vec::new(), Vec::new());
    for ep in endpoints {
        let entry = EndpointEntry {
            level_percent: ep.level_percent,
            level_db: ep.level_db,
            muted: ep.muted,
            default: ep.is_default,
            percent_slack: None,
        };
        let list = match ep.flow {
            Flow::Playback => &mut playback,
            Flow::Recording => &mut recording,
        };
        set(list, short_name(&ep.name), entry);
    }
    (playback, recording)
}

/// `SPEAKER_LAYOUTS`: KSAUDIO_SPEAKER_* channel masks -> the names Windows' "Configure speakers" dialog uses.
/// Unknown masks come back as hex so they stay visible.
pub fn speaker_layout(mask: Option<u32>) -> Option<String> {
    let mask = mask?;
    Some(match mask {
        0x4 => "Mono".to_string(),
        0x3 => "Stereo".to_string(),
        0x33 => "Quadraphonic".to_string(),
        0x107 => "Surround".to_string(),
        0x3F | 0x60F => "5.1".to_string(),
        0xFF | 0x63F => "7.1".to_string(),
        _ => format!("0x{mask:x}"),
    })
}

/// What `read_mixer` does with the Core Audio reads.
pub fn build_mixer(
    endpoints: &[EndpointVolume],
    monitoring: &[TopologyControl],
    speaker_mask: Option<u32>,
) -> Mixer {
    let (playback, recording) = endpoints_by_flow(endpoints);
    Mixer {
        playback,
        recording,
        monitoring: group_monitoring(monitoring),
        speaker_layout: speaker_layout(speaker_mask),
    }
}

/// `x` to two decimals: the exact decimal value rounded half to even, which is what `{:.2}` does.
pub fn round2(x: f64) -> f64 {
    format!("{x:.2}").parse().unwrap_or(x)
}

/// A scalar volume as a percentage, half to even. `None` for NaN and infinity.
pub fn round_percent(scalar: f64) -> Option<i64> {
    let v = scalar * 100.0;
    v.is_finite().then(|| v.round_ties_even() as i64)
}

/// A percent (0..100) as Core Audio's scalar volume: 0.0..=1.0, with anything outside 0..100 clamped.
pub fn scalar_of_percent(percent: i64) -> f32 {
    percent.clamp(0, 100) as f32 / 100.0
}

/// The percent Core Audio's scalar volume stands for, rounded like [`round_percent`].
pub fn percent_of_scalar(scalar: f64) -> Option<i64> {
    round_percent(scalar)
}

/// `db` brought into `range` (both ends included).
pub fn clamp_db(db: f64, range: LevelRange) -> f64 {
    if range.checked().is_none() {
        return db;
    }
    db.clamp(range.min_db, range.max_db)
}

/// Where `db` sits in `range` from 0 (its lowest) to 1 (its highest), clamped.
pub fn db_fraction(db: f64, range: LevelRange) -> f32 {
    let span = range.max_db - range.min_db;
    if span <= 0.0 {
        return 0.0;
    }
    ((clamp_db(db, range) - range.min_db) / span) as f32
}

fn db_text(v: f64) -> String {
    format!("{v:+.1} dB")
}

fn endpoint_text(e: &EndpointEntry) -> String {
    let mut s = format!("{}% {}", e.level_percent, db_text(e.level_db));
    if e.muted {
        s += " (muted)";
    }
    s
}

fn monitoring_text(e: &MonitoringEntry) -> String {
    match (e.level_db, e.muted) {
        (Some(v), muted) => db_text(v) + if muted == Some(true) { " (muted)" } else { "" },
        (None, Some(true)) => "muted".into(),
        (None, Some(false)) => "not muted".into(),
        (None, None) => "?".into(),
    }
}

/// `format_mixer_rows`: (label, text) rows for the status text.
pub fn format_mixer_rows(mixer: &Mixer) -> Vec<(String, String)> {
    let sections: [(&str, Vec<(&str, String)>); 3] = [
        (
            "playback volume",
            mixer
                .playback
                .iter()
                .map(|(n, e)| (n.as_str(), endpoint_text(e)))
                .collect(),
        ),
        (
            "recording",
            mixer
                .recording
                .iter()
                .map(|(n, e)| (n.as_str(), endpoint_text(e)))
                .collect(),
        ),
        (
            "monitoring",
            mixer
                .monitoring
                .iter()
                .map(|(n, e)| (n.as_str(), monitoring_text(e)))
                .collect(),
        ),
    ];
    let mut rows = Vec::new();
    for (label, items) in sections {
        for (i, (name, text)) in items.into_iter().enumerate() {
            let label = if i == 0 { label } else { "" };
            rows.push((label.to_string(), format!("{name}: {text}")));
        }
    }
    if let Some(layout) = mixer.speaker_layout.as_deref().filter(|l| !l.is_empty()) {
        rows.push(("speaker layout".into(), format!("{layout} (Windows)")));
    }
    rows
}

/// Playback, recording and monitoring levels of the G6, or why there are none (no G6 among the system's devices,
/// `amixer` missing, ...). Linux says why; Windows and macOS say only that there was none.
pub fn read_mixer_checked() -> Result<Mixer, String> {
    #[cfg(target_os = "linux")]
    {
        alsa::read_mixer(&mut alsa_sys::System, alsa_sys::defaults_on)
    }
    #[cfg(not(target_os = "linux"))]
    {
        read_mixer().ok_or_else(|| format!("{OS_NAME} gave no G6 mixer"))
    }
}

/// Playback, recording and monitoring levels of the G6, or `None` when this platform has no reader or Core Audio
/// failed anywhere: the mixer is optional extra information. [`read_mixer_checked`] also says why.
pub fn read_mixer() -> Option<Mixer> {
    #[cfg(windows)]
    {
        win::read_mixer()
    }
    #[cfg(target_os = "macos")]
    {
        mac_logic::read_mixer(&mut mac::CoreAudio)
    }
    #[cfg(target_os = "linux")]
    {
        read_mixer_checked().ok()
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

/// What a write says when this platform has no backend.
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
const NOT_AVAILABLE: &str = "This system's sound settings can't be changed by mdmix.";

/// What a format write says on Linux.
#[cfg(target_os = "linux")]
const NO_FORMAT: &str = "On Linux the format belongs to the sound server (PipeWire or PulseAudio); mdmix does not set it yet.";

/// What a monitoring write says on macOS.
#[cfg(target_os = "macos")]
const NO_MONITORING: &str = "macOS shows no monitoring controls of the G6.";

/// Sets the Windows volume of a G6 endpoint: 0..100 %, clamped, as the Windows mixer's slider does.
/// `endpoint` is the short name the read keys by ('Speakers', 'External Mic'); `None` is the default (or first) G6
/// endpoint of that direction, which is the one the read calls the playback master. `flow` is [`Flow::Playback`] or
/// [`Flow::Recording`].
pub fn set_endpoint_volume(flow: Flow, endpoint: Option<&str>, percent: i64) -> Result<(), String> {
    #[cfg(windows)]
    {
        win::set_endpoint_volume(flow, endpoint, percent)
    }
    #[cfg(target_os = "macos")]
    {
        mac_logic::set_endpoint_volume(&mut mac::CoreAudio, flow, endpoint, percent)
    }
    #[cfg(target_os = "linux")]
    {
        alsa::set_endpoint_volume(&mut alsa_sys::System, flow, endpoint, percent)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = (flow, endpoint, percent);
        Err(NOT_AVAILABLE.into())
    }
}

/// Sets one channel's Windows volume of a G6 endpoint (`IAudioEndpointVolume::SetChannelVolumeLevelScalar`):
/// `channel` 0 is left, 1 right; 0..100 %, clamped. `endpoint` as for [`set_endpoint_volume`].
pub fn set_endpoint_channel_volume(
    flow: Flow,
    endpoint: Option<&str>,
    channel: u32,
    percent: i64,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        win::set_endpoint_channel_volume(flow, endpoint, channel, percent)
    }
    #[cfg(target_os = "macos")]
    {
        mac_logic::set_endpoint_channel_volume(
            &mut mac::CoreAudio,
            flow,
            endpoint,
            channel,
            percent,
        )
    }
    #[cfg(target_os = "linux")]
    {
        alsa::set_endpoint_channel_volume(&mut alsa_sys::System, flow, endpoint, channel, percent)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = (flow, endpoint, channel, percent);
        Err(NOT_AVAILABLE.into())
    }
}

/// Sets the Windows mute of a G6 endpoint; `endpoint` as for [`set_endpoint_volume`].
pub fn set_endpoint_mute(flow: Flow, endpoint: Option<&str>, muted: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        win::set_endpoint_mute(flow, endpoint, muted)
    }
    #[cfg(target_os = "macos")]
    {
        mac_logic::set_endpoint_mute(&mut mac::CoreAudio, flow, endpoint, muted)
    }
    #[cfg(target_os = "linux")]
    {
        alsa::set_endpoint_mute(&mut alsa_sys::System, flow, endpoint, muted)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = (flow, endpoint, muted);
        Err(NOT_AVAILABLE.into())
    }
}

/// The playback endpoint a write to `endpoint` goes to (`None`: the default, or first, as for
/// [`set_endpoint_volume`]) and whether it is muted now: one short read, for a caller that mutes it and puts it back.
/// The name is what the write is given then, so both reach the same endpoint. Channels muted apart are an error: an
/// unmute would not put them back.
pub fn playback_mute(endpoint: Option<&str>) -> Result<(String, bool), String> {
    #[cfg(windows)]
    {
        win::playback_mute(endpoint)
    }
    #[cfg(target_os = "macos")]
    {
        mac_logic::playback_mute(&mut mac::CoreAudio, endpoint)
    }
    #[cfg(target_os = "linux")]
    {
        alsa::playback_mute(&mut alsa_sys::System, endpoint)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = endpoint;
        Err(NOT_AVAILABLE.into())
    }
}

/// Sets the mute of a monitoring topology part, found by the label [`group_monitoring`] gives it ('Line In',
/// 'External Mic', ...).
pub fn set_monitoring_mute(strip: &str, muted: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        win::set_monitoring_mute(strip, muted)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (strip, muted);
        Err(NO_MONITORING.into())
    }
    #[cfg(target_os = "linux")]
    {
        alsa::set_monitoring_mute(&mut alsa_sys::System, strip, muted)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = (strip, muted);
        Err(NOT_AVAILABLE.into())
    }
}

/// As [`set_monitoring_level`], for one channel (`IAudioVolumeLevel::SetLevel`): 0 is left, 1 right.
pub fn set_monitoring_channel_level(strip: &str, channel: u32, db: f64) -> Result<(), String> {
    #[cfg(windows)]
    {
        win::set_monitoring_channel_level(strip, channel, db)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (strip, channel, db);
        Err(NO_MONITORING.into())
    }
    #[cfg(target_os = "linux")]
    {
        alsa::set_monitoring_level(&mut alsa_sys::System, strip, Some(channel), db)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = (strip, channel, db);
        Err(NOT_AVAILABLE.into())
    }
}

/// Sets a monitoring topology part's level in dB, clamped to the range the part reports. A part without
/// `IAudioVolumeLevel::GetLevelRange` is refused: the control stays read only.
pub fn set_monitoring_level(strip: &str, db: f64) -> Result<(), String> {
    #[cfg(windows)]
    {
        win::set_monitoring_level(strip, db)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (strip, db);
        Err(NO_MONITORING.into())
    }
    #[cfg(target_os = "linux")]
    {
        alsa::set_monitoring_level(&mut alsa_sys::System, strip, None, db)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = (strip, db);
        Err(NOT_AVAILABLE.into())
    }
}

// ---- the default device format ("Audio Quality") ---------------------------------------------------------------

/// A PCM format of an endpoint: what Windows' "Default Format" and SBC's "Audio Quality" list. `bits` is the
/// valid bits ("24 bit"), `container` the bits each sample takes (24 or 32 for 24-bit audio).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DeviceFormat {
    pub channels: u16,
    pub bits: u16,
    pub container: u16,
    pub rate: u32,
    /// The speaker positions (`dwChannelMask`); 0 when the format named none.
    pub mask: u32,
}

/// The formats of one G6 endpoint: the one Windows uses now (`PKEY_AudioEngine_DeviceFormat`) and the ones the
/// endpoint takes (exclusive-mode `IAudioClient::IsFormatSupported`, as Windows' own list is made).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FormatChoices {
    pub current: Option<DeviceFormat>,
    pub supported: Vec<DeviceFormat>,
    /// Whether `supported` is a probe's answer.
    pub probe: Probe,
    /// The format in use, described, when it is no PCM choice (`current` is then `None`): "2 channel, 32 bit float,
    /// 48 kHz".
    pub current_text: Option<String>,
}

/// Where the list of an endpoint's formats stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Probe {
    /// Not probed yet: the list has the current format alone.
    #[default]
    NotYet,
    Done,
    /// Windows wouldn't say which formats the endpoint takes.
    Refused(ProbeError),
}

/// Why an endpoint's formats couldn't be asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeError {
    /// The endpoint's "Allow applications to take exclusive control" is off.
    ExclusiveNotAllowed,
    /// Another application holds the endpoint in exclusive mode.
    DeviceInUse,
}

/// The sample rates tried for the list.
pub const FORMAT_RATES: [u32; 7] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 384_000];
/// (valid bits, container bits) tried for the list, in order; the first container a depth is taken in is kept.
pub const FORMAT_DEPTHS: [(u16, u16); 4] = [(16, 16), (24, 24), (24, 32), (32, 32)];

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
/// `KSDATAFORMAT_SUBTYPE_PCM` / `_IEEE_FLOAT` without their first four bytes (the format tag).
const SUBTYPE_TAIL: [u8; 12] = [
    0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71,
];
/// The size of a `WAVEFORMATEXTENSIBLE`.
pub const WAVE_FORMAT_LEN: usize = 40;

/// The speaker mask Windows gives a channel count when the format names none.
pub fn default_mask(channels: u16) -> u32 {
    match channels {
        1 => 0x4,
        2 => 0x3,
        4 => 0x33,
        6 => 0x3F,
        8 => 0x63F,
        _ => 0,
    }
}

/// A rate as SBC shows it: "48 kHz", "44.1 kHz".
pub fn rate_text(rate: u32) -> String {
    if rate.is_multiple_of(1000) {
        format!("{} kHz", rate / 1000)
    } else {
        format!("{} kHz", f64::from(rate) / 1000.0)
    }
}

impl DeviceFormat {
    /// A PCM format with the mask Windows gives its channel count.
    pub fn pcm(channels: u16, bits: u16, container: u16, rate: u32) -> DeviceFormat {
        DeviceFormat {
            channels,
            bits,
            container,
            rate,
            mask: default_mask(channels),
        }
    }

    /// SBC's playback label: "24 bit, 48 kHz".
    pub fn label(&self) -> String {
        format!("{} bit, {}", self.bits, rate_text(self.rate))
    }

    /// SBC's recording label: "2 channel, 24 bit, 48 kHz".
    pub fn label_with_channels(&self) -> String {
        format!("{} channel, {}", self.channels, self.label())
    }

    /// Whether two formats are the same choice: channels, depth and rate (the container and mask aside).
    pub fn same_choice(&self, other: &DeviceFormat) -> bool {
        (self.channels, self.bits, self.rate) == (other.channels, other.bits, other.rate)
    }

    /// The `WAVEFORMATEXTENSIBLE` bytes of this format: PCM, or with `float` the 32-bit float mix format of the same
    /// rate and channels that the audio engine runs in shared mode.
    pub fn wave_format(&self, float: bool) -> [u8; WAVE_FORMAT_LEN] {
        let (bits, valid, sub) = if float {
            (32, 32, WAVE_FORMAT_IEEE_FLOAT)
        } else {
            (self.container, self.bits, WAVE_FORMAT_PCM)
        };
        let block = self.channels * (bits / 8);
        let mut b = [0u8; WAVE_FORMAT_LEN];
        b[0..2].copy_from_slice(&WAVE_FORMAT_EXTENSIBLE.to_le_bytes());
        b[2..4].copy_from_slice(&self.channels.to_le_bytes());
        b[4..8].copy_from_slice(&self.rate.to_le_bytes());
        b[8..12].copy_from_slice(&(self.rate * u32::from(block)).to_le_bytes());
        b[12..14].copy_from_slice(&block.to_le_bytes());
        b[14..16].copy_from_slice(&bits.to_le_bytes());
        b[16..18].copy_from_slice(&22u16.to_le_bytes());
        b[18..20].copy_from_slice(&valid.to_le_bytes());
        let mask = if self.mask == 0 {
            default_mask(self.channels)
        } else {
            self.mask
        };
        b[20..24].copy_from_slice(&mask.to_le_bytes());
        b[24..26].copy_from_slice(&sub.to_le_bytes());
        b[28..40].copy_from_slice(&SUBTYPE_TAIL);
        b
    }

    /// A PCM format from `WAVEFORMATEX` / `WAVEFORMATEXTENSIBLE` bytes (the `PKEY_AudioEngine_DeviceFormat` blob).
    /// `None` for anything else (float, compressed, too short).
    pub fn parse(b: &[u8]) -> Option<DeviceFormat> {
        let u16_at = |i: usize| Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?));
        let u32_at = |i: usize| Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
        let tag = u16_at(0)?;
        let channels = u16_at(2)?;
        let rate = u32_at(4)?;
        let container = u16_at(14)?;
        let (bits, mask) = match tag {
            WAVE_FORMAT_PCM => (container, default_mask(channels)),
            WAVE_FORMAT_EXTENSIBLE => {
                if u16_at(16)? < 22 || b.get(28..40)? != SUBTYPE_TAIL || u32_at(24)? != 1 {
                    return None;
                }
                let valid = u16_at(18)?;
                (if valid == 0 { container } else { valid }, u32_at(20)?)
            }
            _ => return None,
        };
        (channels > 0 && rate > 0 && bits > 0).then_some(DeviceFormat {
            channels,
            bits,
            container,
            rate,
            mask,
        })
    }
}

/// The formats tried for the list: every depth at every rate for each channel count. The mask is `mask` where it
/// is given (the current format's, for a speaker layout), else the channel count's own.
pub fn format_candidates(channels: &[u16], mask: Option<u32>) -> Vec<DeviceFormat> {
    let mut out = Vec::new();
    for &ch in channels {
        for (bits, container) in FORMAT_DEPTHS {
            for rate in FORMAT_RATES {
                let mut f = DeviceFormat::pcm(ch, bits, container, rate);
                if let Some(m) = mask.filter(|m| *m != 0) {
                    f.mask = m;
                }
                out.push(f);
            }
        }
    }
    out
}

/// The supported list from the candidates the endpoint took: one entry per choice (the first container that
/// was taken), ordered by channels, then depth, then rate.
pub fn supported_list(taken: impl IntoIterator<Item = DeviceFormat>) -> Vec<DeviceFormat> {
    let mut out: Vec<DeviceFormat> = Vec::new();
    for f in taken {
        if !out.iter().any(|o| o.same_choice(&f)) {
            out.push(f);
        }
    }
    out.sort_by_key(|f| (f.channels, f.bits, f.rate));
    out
}

/// The channel counts tried: a playback endpoint keeps the count it has (its speaker setup chooses it), a
/// recording endpoint is tried in mono and stereo, as SBC lists "1 channel" and "2 channel".
pub fn format_channels(flow: Flow, current: Option<&DeviceFormat>) -> Vec<u16> {
    match flow {
        Flow::Playback => vec![current.map_or(2, |c| c.channels)],
        Flow::Recording => vec![1, 2],
    }
}

/// How long a probed list is trusted before it is probed again.
pub const PROBE_MAX_AGE: Duration = Duration::from_secs(10 * 60);

/// What one probe of an endpoint's list found, kept by endpoint id ([`FormatCache`]).
#[derive(Clone, Debug, PartialEq)]
struct Probed {
    id: String,
    /// The playback channels and mask it was made for; `None` for a recording endpoint, whose list doesn't depend on
    /// its format.
    shape: Option<(u16, u32)>,
    at: Instant,
    supported: Vec<DeviceFormat>,
    probe: Probe,
}

/// The probed lists, one per endpoint id. A probe counts as done even when it found nothing or was refused: it is
/// made again only when its endpoint's shape changed, it is older than [`PROBE_MAX_AGE`], or the cache was cleared
/// (the G6 went away and came back).
#[derive(Clone, Debug, Default)]
pub struct FormatCache(Vec<Probed>);

/// The shape a list is made for: a playback endpoint's channels and mask, nothing for a recording one.
fn probe_shape(flow: Flow, current: Option<&DeviceFormat>) -> Option<(u16, u32)> {
    match flow {
        Flow::Playback => current.map(|f| (f.channels, f.mask)),
        Flow::Recording => None,
    }
}

impl FormatCache {
    /// The list kept for endpoint `id`, if it still holds for `current` at `now`.
    pub fn fresh(
        &self,
        id: &str,
        flow: Flow,
        current: Option<&DeviceFormat>,
        now: Instant,
    ) -> Option<(&[DeviceFormat], Probe)> {
        self.0
            .iter()
            .find(|p| p.id == id)
            .filter(|p| p.shape == probe_shape(flow, current))
            .filter(|p| now.saturating_duration_since(p.at) < PROBE_MAX_AGE)
            .map(|p| (p.supported.as_slice(), p.probe))
    }

    /// Keeps what a probe of `id` found.
    pub fn remember(
        &mut self,
        id: &str,
        flow: Flow,
        current: Option<&DeviceFormat>,
        now: Instant,
        supported: Vec<DeviceFormat>,
        probe: Probe,
    ) {
        self.0.retain(|p| p.id != id);
        self.0.push(Probed {
            id: id.to_string(),
            shape: probe_shape(flow, current),
            at: now,
            supported,
            probe,
        });
    }

    /// Forgets every list: the next read probes again.
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// The choices shown: the probed list, with the current format added when the list lacks it (Windows uses it, so it
/// is a choice whatever the probe said).
pub fn choices(
    current: Option<DeviceFormat>,
    supported: &[DeviceFormat],
    probe: Probe,
) -> FormatChoices {
    let mut list = supported.to_vec();
    if let Some(c) = current
        && !list.iter().any(|f| f.same_choice(&c))
    {
        list = supported_list(list.into_iter().chain(Some(c)));
    }
    FormatChoices {
        current,
        supported: list,
        probe,
        current_text: None,
    }
}

/// A format that is no PCM choice, described from its `WAVEFORMATEX` bytes so it can still be shown; `None` when the
/// bytes are too short to say anything.
pub fn describe_format(b: &[u8]) -> Option<String> {
    let u16_at = |i: usize| Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?));
    let tag = u16_at(0)?;
    let channels = u16_at(2)?;
    let rate = u32::from_le_bytes(b.get(4..8)?.try_into().ok()?);
    let bits = u16_at(14)?;
    let float = tag == WAVE_FORMAT_IEEE_FLOAT
        || (tag == WAVE_FORMAT_EXTENSIBLE && b.get(24..26) == Some(&[3, 0][..]));
    let kind = if float {
        format!("{bits} bit float")
    } else {
        format!("{bits} bit, format 0x{tag:04x}")
    };
    Some(format!("{channels} channel, {kind}, {}", rate_text(rate)))
}

/// `AUDCLNT_E_UNSUPPORTED_FORMAT`, `AUDCLNT_E_DEVICE_IN_USE`, `AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED`.
pub const AUDCLNT_E_UNSUPPORTED_FORMAT: i32 = 0x8889_0008_u32 as i32;
pub const AUDCLNT_E_DEVICE_IN_USE: i32 = 0x8889_000A_u32 as i32;
pub const AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED: i32 = 0x8889_000E_u32 as i32;

/// What one exclusive-mode `IsFormatSupported` answer says: taken, not taken, or that the endpoint can't be asked.
pub fn probe_answer(hr: i32) -> Result<bool, ProbeError> {
    match hr {
        0 => Ok(true),
        AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED => Err(ProbeError::ExclusiveNotAllowed),
        AUDCLNT_E_DEVICE_IN_USE => Err(ProbeError::DeviceInUse),
        // S_FALSE, AUDCLNT_E_UNSUPPORTED_FORMAT and anything else: this format is not one it takes.
        _ => Ok(false),
    }
}

/// Whether an `IsFormatSupported` answer is one of the expected ones (taken, not taken, can't be asked). A probe
/// that met any other HRESULT (the device going away mid-probe, say) is not cached, so the next read asks again.
pub fn probe_answer_expected(hr: i32) -> bool {
    const S_FALSE: i32 = 1;
    matches!(
        hr,
        0 | S_FALSE
            | AUDCLNT_E_UNSUPPORTED_FORMAT
            | AUDCLNT_E_DEVICE_IN_USE
            | AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED
    )
}

/// The default format of a G6 endpoint and the formats it takes; `endpoint` as for [`set_endpoint_volume`].
/// A list `cache` holds for the endpoint is used as it is, so a read costs one property read; otherwise it is
/// probed when `probe` is true, and with `probe` false only the current format is listed ([`Probe::NotYet`]).
/// `None` off Windows or when Core Audio fails.
pub fn read_formats(
    flow: Flow,
    endpoint: Option<&str>,
    cache: &mut FormatCache,
    probe: bool,
) -> Option<FormatChoices> {
    #[cfg(windows)]
    {
        win::read_formats(flow, endpoint, cache, probe)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (cache, probe);
        mac_logic::read_formats(&mut mac::CoreAudio, flow, endpoint)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (flow, endpoint, cache, probe);
        None
    }
}

/// The two calls a format change makes on one endpoint: `IPolicyConfig::SetDeviceFormat` and a read of the device
/// format back from the property store; fakes in the tests.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub(crate) trait FormatEndpoint {
    fn set_format(&mut self, f: &DeviceFormat) -> Result<(), String>;
    /// The device format Windows holds now, and when it is no PCM choice its description.
    fn current(&mut self) -> (Option<DeviceFormat>, Option<String>);
}

/// The format write, judged by what Windows holds afterwards rather than by the call's HRESULT (which can be an
/// error with the format stored, or success with it left alone): `Ok` when the device format read back is the
/// requested choice, otherwise an error that names what Windows actually uses.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub(crate) fn apply_device_format<E: FormatEndpoint>(
    ep: &mut E,
    want: DeviceFormat,
) -> Result<(), String> {
    let wrote = ep.set_format(&want);
    let (now, text) = ep.current();
    if now.is_some_and(|n| n.same_choice(&want)) {
        return Ok(());
    }
    let why = wrote
        .err()
        .unwrap_or_else(|| "the format did not change".into());
    let have = now
        .map(|n| n.label_with_channels())
        .or(text)
        .unwrap_or_else(|| "a format that could not be read".into());
    Err(format!(
        "{OS_NAME} did not take {} ({why}); it uses {have}.",
        want.label_with_channels()
    ))
}

/// Sets the default (shared mode) format of a G6 endpoint, as Windows' "Default Format" box and SBC's "Audio
/// Quality" do: the undocumented `IPolicyConfig::SetDeviceFormat`, with the 32-bit float mix format of the same
/// rate and channels. `endpoint` as for [`set_endpoint_volume`]. Success is judged by reading the device format
/// back (see [`apply_device_format`]); an error names the format Windows uses.
pub fn set_device_format(
    flow: Flow,
    endpoint: Option<&str>,
    format: DeviceFormat,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        win::set_device_format(flow, endpoint, format)
    }
    #[cfg(target_os = "macos")]
    {
        mac_logic::set_device_format(&mut mac::CoreAudio, flow, endpoint, format)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = (flow, endpoint, format);
        Err(NO_FORMAT.into())
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = (flow, endpoint, format);
        Err(NOT_AVAILABLE.into())
    }
}

/// The current peak level (0..1, linear) of what the G6 is playing: Core Audio's `IAudioMeterInformation` on the
/// G6 playback endpoint. Not `Send`: keep it on the thread that opened it.
///
/// Opening one joins that thread to the COM multithreaded apartment for as long as the meter lives. A thread that
/// later needs a single-threaded apartment (a GUI thread initialising OLE or drag and drop, for instance) would then
/// fail with `RPC_E_CHANGED_MODE`. So open the meter on its own polling thread, or only after the UI has initialised
/// COM itself (then this crate just reuses that apartment).
#[cfg(windows)]
pub struct OutputMeter(win::Meter);

/// Not available on this platform; [`open_output_meter`] never returns one.
#[cfg(not(windows))]
pub struct OutputMeter(std::convert::Infallible);

impl OutputMeter {
    /// Peak over all channels, 0.0..=1.0. A failed read (device gone) gives 0.0.
    pub fn peak(&self) -> f64 {
        #[cfg(windows)]
        {
            self.0.peak()
        }
        #[cfg(not(windows))]
        {
            match self.0 {}
        }
    }

    /// The peak of each metering channel, 0.0..=1.0, left first: the endpoint's first two channels, or its one mono
    /// reading for both. A failed read (the device went away, say) is an error, so the caller can tell it from
    /// silence and open the meter again.
    pub fn peaks(&self) -> Result<[f64; 2], String> {
        #[cfg(windows)]
        {
            self.0.peaks()
        }
        #[cfg(not(windows))]
        {
            match self.0 {}
        }
    }
}

/// The left and right peaks from an endpoint's per-channel readings: a mono endpoint's one reading for both,
/// `None` without any channel.
pub fn two_channel_peaks(values: &[f32]) -> Option<[f64; 2]> {
    match values {
        [] => None,
        [mono] => Some([f64::from(*mono); 2]),
        [l, r, ..] => Some([f64::from(*l), f64::from(*r)]),
    }
}

/// `open_output_meter`: `None` when there is no G6 playback endpoint or this platform has no meter. Call it on the
/// thread that will poll the meter, not on a GUI thread that hasn't initialised COM yet (see [`OutputMeter`]).
pub fn open_output_meter() -> Option<OutputMeter> {
    #[cfg(windows)]
    {
        win::open_meter().map(OutputMeter)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctl(name: &str, db: &[f64], muted: Option<bool>) -> TopologyControl {
        TopologyControl {
            name: name.into(),
            level_db: db.to_vec(),
            muted,
            level_range: None,
        }
    }

    #[test]
    fn g6_names() {
        assert!(is_g6_endpoint("Speakers (Sound BlasterX G6)"));
        assert!(is_g6_endpoint("line in (SOUND BLASTER X G6)"));
        assert!(!is_g6_endpoint("Speakers (Realtek)"));
        assert_eq!(
            short_name("External Mic (Sound BlasterX G6)"),
            "External Mic"
        );
        assert_eq!(short_name("Speakers"), "Speakers");
    }

    #[test]
    fn monitoring_merges_volume_and_mute() {
        let parts = [
            ctl("Speaker Volume", &[-3.0], None),
            ctl("Microphone Volume", &[-12.5, -12.5], None),
            ctl("Microphone Mute", &[], Some(true)),
            ctl("Auxiliary Mute", &[], Some(false)),
            ctl("Auxiliary Volume", &[0.0], None),
            ctl("Weird", &[], None),
        ];
        let got = group_monitoring(&parts);
        let names: Vec<_> = got.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(names, ["External Mic", "Line In", "Weird"]);
        assert_eq!(got[0].1.level_db, Some(-12.5));
        assert_eq!(got[0].1.muted, Some(true));
        assert_eq!(got[1].1.level_db, Some(0.0));
        assert_eq!(got[1].1.muted, Some(false));
        assert_eq!(got[2].1, MonitoringEntry::default());
    }

    #[test]
    fn mute_flag_needs_the_mute_name() {
        let got = group_monitoring(&[ctl("Line", &[], Some(true))]);
        assert_eq!(got[0].1.muted, None);
    }

    #[test]
    fn endpoints_keyed_by_short_name() {
        let ep = |name: &str, flow, pct| EndpointVolume {
            name: name.into(),
            flow,
            level_db: -1.5,
            level_percent: pct,
            muted: false,
            is_default: true,
        };
        let (p, r) = endpoints_by_flow(&[
            ep("Speakers (Sound BlasterX G6)", Flow::Playback, 40),
            ep("External Mic (Sound BlasterX G6)", Flow::Recording, 70),
            ep("Speakers (2- Sound BlasterX G6)", Flow::Playback, 41),
        ]);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].1.level_percent, 40, "the first G6 is kept");
        assert_eq!(r[0].0, "External Mic");
    }

    #[test]
    fn a_second_g6_is_dropped_by_physical_device() {
        let a = Some("{a}".to_string());
        let b = Some("{b}".to_string());
        // B enumerates first, and Windows numbered A's Line In: the kept endpoints are still all of one device.
        let items = vec![
            (
                "Speakers (2- Sound BlasterX G6)".to_string(),
                b.clone(),
                "B",
            ),
            ("Speakers (Sound BlasterX G6)".to_string(), a.clone(), "A"),
            ("Line In (2- Sound BlasterX G6)".to_string(), a.clone(), "A"),
            ("Line In (Sound BlasterX G6)".to_string(), b.clone(), "B"),
            (
                "External Mic (2- Sound BlasterX G6)".to_string(),
                b.clone(),
                "B",
            ),
        ];
        let (kept, many) = one_g6(items, |_| ());
        assert!(many);
        assert!(kept.iter().all(|(_, d)| *d == kept[0].1), "{kept:?}");
        let names: Vec<&str> = kept.iter().map(|(n, _)| short_name(n)).collect();
        assert_eq!(names, vec!["Speakers", "Line In", "External Mic"]);
        // every container numbered: the first is taken
        let (kept, _) = one_g6(
            vec![
                ("Speakers (3- Sound BlasterX G6)".to_string(), a.clone(), 1),
                ("Speakers (2- Sound BlasterX G6)".to_string(), b.clone(), 2),
            ],
            |_| (),
        );
        assert_eq!(kept.iter().map(|(_, i)| *i).collect::<Vec<_>>(), vec![1]);
        // one G6: nothing dropped
        let (kept, many) = one_g6(
            vec![
                ("Speakers (Sound BlasterX G6)".to_string(), a.clone(), 1),
                ("Line In (Sound BlasterX G6)".to_string(), a, 2),
            ],
            |_| (),
        );
        assert!(!many);
        assert_eq!(kept.len(), 2);
        // one G6 with an unreadable container on some endpoints: one device, no warning
        let (kept, many) = one_g6(
            vec![
                ("Speakers (Sound BlasterX G6)".to_string(), None, 1),
                ("Line In (Sound BlasterX G6)".to_string(), b.clone(), 2),
                ("External Mic (Sound BlasterX G6)".to_string(), None, 3),
            ],
            |_| (),
        );
        assert!(!many);
        assert_eq!(
            kept.iter().map(|(_, i)| *i).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        // a repeated name hints at a second unit: unreadable containers are not folded into the one read
        let (kept, many) = one_g6(
            vec![
                ("Speakers (Sound BlasterX G6)".to_string(), None, 1),
                ("Speakers (2- Sound BlasterX G6)".to_string(), b.clone(), 2),
            ],
            |_| (),
        );
        assert!(many);
        assert_eq!(kept.iter().map(|(_, i)| *i).collect::<Vec<_>>(), vec![1]);
        // the same short name in both directions: both kept (deduplicated per direction only)
        let (kept, many) = one_g6(
            vec![
                (
                    "Line In (Sound BlasterX G6)".to_string(),
                    b.clone(),
                    ("out", 1),
                ),
                (
                    "Line In (Sound BlasterX G6)".to_string(),
                    b.clone(),
                    ("in", 2),
                ),
                (
                    "Line In (Sound BlasterX G6)".to_string(),
                    b.clone(),
                    ("in", 3),
                ),
            ],
            |(f, _)| *f,
        );
        assert!(many);
        assert_eq!(
            kept.iter().map(|(_, (_, i))| *i).collect::<Vec<_>>(),
            vec![1, 2]
        );
        // one reinstalled G6, every name numbered, some containers unreadable: one device, no warning
        let (kept, many) = one_g6(
            vec![
                ("Speakers (2- Sound BlasterX G6)".to_string(), None, 1),
                ("Line In (2- Sound BlasterX G6)".to_string(), b.clone(), 2),
                ("External Mic (2- Sound BlasterX G6)".to_string(), None, 3),
            ],
            |_| (),
        );
        assert!(!many);
        assert_eq!(
            kept.iter().map(|(_, i)| *i).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert!(numbered_copy("Speakers (12- Sound BlasterX G6)"));
        assert!(!numbered_copy("Speakers (Sound BlasterX G6)"));
    }

    #[test]
    fn layouts() {
        assert_eq!(speaker_layout(None), None);
        assert_eq!(speaker_layout(Some(3)).as_deref(), Some("Stereo"));
        assert_eq!(speaker_layout(Some(0x60F)).as_deref(), Some("5.1"));
        assert_eq!(speaker_layout(Some(0x63F)).as_deref(), Some("7.1"));
        assert_eq!(speaker_layout(Some(0x1234)).as_deref(), Some("0x1234"));
    }

    #[test]
    fn rounding_is_half_to_even() {
        assert_eq!(round2(-12.345_678), -12.35);
        assert_eq!(round2(0.125), 0.12); // exact tie: half to even
        // f32 values widened to f64, as Core Audio hands them over (0.425f32 is 42.5000011...), so 43
        assert_eq!(round_percent(f64::from(0.425f32)), Some(43));
        assert_eq!(round_percent(0.425), Some(42)); // an exact f64 tie goes to even
        assert_eq!(round_percent(1.0), Some(100));
        assert_eq!(round_percent(f64::NAN), None);
        assert_eq!(round_percent(f64::INFINITY), None);
    }

    #[test]
    fn a_percent_is_core_audio_s_scalar() {
        assert_eq!(scalar_of_percent(0), 0.0);
        assert_eq!(scalar_of_percent(100), 1.0);
        assert!((scalar_of_percent(37) - 0.37).abs() < 1e-6);
        // Out of range is clamped, not passed on.
        assert_eq!(scalar_of_percent(-5), 0.0);
        assert_eq!(scalar_of_percent(150), 1.0);
        assert_eq!(percent_of_scalar(0.0), Some(0));
        assert_eq!(percent_of_scalar(1.0), Some(100));
        assert_eq!(percent_of_scalar(0.37), Some(37));
    }

    #[test]
    fn a_bad_range_is_not_a_range_and_does_not_panic() {
        let r = |lo, hi| LevelRange {
            min_db: lo,
            max_db: hi,
            step_db: 0.5,
        };
        assert!(r(-60.0, 0.0).checked().is_some());
        assert!(r(0.0, -60.0).checked().is_none());
        assert!(r(f64::NAN, 0.0).checked().is_none());
        assert!(r(-60.0, f64::INFINITY).checked().is_none());
        assert_eq!(clamp_db(-9.0, r(0.0, -60.0)), -9.0);
        assert_eq!(clamp_db(-9.0, r(f64::NAN, 0.0)), -9.0);
        assert_eq!(db_fraction(-9.0, r(0.0, -60.0)), 0.0);
    }

    #[test]
    fn the_first_part_of_a_label_wins() {
        let part = |db: f64| TopologyControl {
            name: "Line Volume".into(),
            level_db: vec![db],
            ..Default::default()
        };
        let got = group_monitoring(&[part(-3.0), part(-9.0)]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1.level_db, Some(-3.0));
    }

    #[test]
    fn a_level_is_clamped_to_its_range() {
        let range = LevelRange {
            min_db: -60.0,
            max_db: 0.0,
            step_db: 0.5,
        };
        assert_eq!(clamp_db(-9.0, range), -9.0);
        assert_eq!(clamp_db(-90.0, range), -60.0);
        assert_eq!(clamp_db(6.0, range), 0.0);
        assert_eq!(db_fraction(-60.0, range), 0.0);
        assert_eq!(db_fraction(-30.0, range), 0.5);
        assert_eq!(db_fraction(0.0, range), 1.0);
        assert_eq!(db_fraction(6.0, range), 1.0);
        assert_eq!(db_fraction(-90.0, range), 0.0);
    }

    #[test]
    fn a_monitoring_part_s_label_is_the_mixer_s() {
        assert_eq!(monitoring_label("Microphone Volume"), "External Mic");
        assert_eq!(monitoring_label("Auxiliary Mute"), "Line In");
        assert_eq!(monitoring_label("SPDIF-In Volume"), "SPDIF In");
        assert_eq!(monitoring_label("Something Else"), "Something Else");
    }

    fn sample() -> Mixer {
        let ep = |pct, db, muted, default| EndpointEntry {
            level_percent: pct,
            level_db: db,
            muted,
            default,
            percent_slack: None,
        };
        Mixer {
            playback: vec![("Speakers".into(), ep(37, -26.5, false, true))],
            recording: vec![
                ("External Mic".into(), ep(100, 0.0, true, false)),
                ("Line In".into(), ep(50, -0.04, false, true)),
            ],
            monitoring: vec![
                (
                    "Line In".into(),
                    MonitoringEntry {
                        level_db: Some(-9.0),
                        muted: Some(true),
                        level_range: None,
                    },
                ),
                (
                    "SPDIF In".into(),
                    MonitoringEntry {
                        level_db: None,
                        muted: Some(false),
                        level_range: None,
                    },
                ),
                ("Odd".into(), MonitoringEntry::default()),
            ],
            speaker_layout: Some("Stereo".into()),
        }
    }

    #[test]
    fn rows_have_the_documented_layout() {
        let rows: Vec<_> = format_mixer_rows(&sample())
            .iter()
            .map(|(a, b)| format!("{a}|{b}"))
            .collect();
        assert_eq!(
            rows,
            [
                "playback volume|Speakers: 37% -26.5 dB",
                "recording|External Mic: 100% +0.0 dB (muted)",
                "|Line In: 50% -0.0 dB",
                "monitoring|Line In: -9.0 dB (muted)",
                "|SPDIF In: not muted",
                "|Odd: ?",
                "speaker layout|Stereo (Windows)",
            ]
        );
    }

    #[test]
    fn empty_mixer_has_no_rows() {
        assert!(format_mixer_rows(&Mixer::default()).is_empty());
    }

    #[test]
    fn a_format_round_trips_through_its_bytes() {
        let f = DeviceFormat::pcm(2, 24, 32, 48_000);
        let b = f.wave_format(false);
        assert_eq!(
            b[..24],
            [
                0xfe, 0xff, 2, 0, 0x80, 0xbb, 0, 0, 0x00, 0xdc, 0x05, 0, 8, 0, 32, 0, 22, 0, 24, 0,
                3, 0, 0, 0
            ]
        );
        assert_eq!(DeviceFormat::parse(&b), Some(f));
        // The mix format: float, so it is no PCM choice.
        let mix = f.wave_format(true);
        assert_eq!(&mix[14..20], &[32, 0, 22, 0, 32, 0]);
        assert_eq!(mix[24], 3);
        assert_eq!(DeviceFormat::parse(&mix), None);
    }

    #[test]
    fn a_plain_waveformatex_is_read_too() {
        // WAVE_FORMAT_PCM, 1 channel, 44100 Hz, 16 bit.
        let b = [
            1, 0, 1, 0, 0x44, 0xac, 0, 0, 0x88, 0x58, 1, 0, 2, 0, 16, 0, 0, 0,
        ];
        let f = DeviceFormat::parse(&b).unwrap();
        assert_eq!(
            (f.channels, f.bits, f.container, f.rate, f.mask),
            (1, 16, 16, 44_100, 4)
        );
        assert_eq!(DeviceFormat::parse(&b[..10]), None);
    }

    #[test]
    fn formats_have_sbc_s_labels() {
        let f = DeviceFormat::pcm(2, 24, 32, 48_000);
        assert_eq!(f.label(), "24 bit, 48 kHz");
        assert_eq!(f.label_with_channels(), "2 channel, 24 bit, 48 kHz");
        assert_eq!(
            DeviceFormat::pcm(2, 16, 16, 44_100).label(),
            "16 bit, 44.1 kHz"
        );
    }

    #[test]
    fn the_list_keeps_one_container_per_choice() {
        let got = supported_list([
            DeviceFormat::pcm(2, 24, 32, 96_000),
            DeviceFormat::pcm(2, 24, 24, 48_000),
            DeviceFormat::pcm(2, 24, 32, 48_000),
            DeviceFormat::pcm(2, 16, 16, 48_000),
        ]);
        let labels: Vec<_> = got.iter().map(|f| (f.label(), f.container)).collect();
        assert_eq!(
            labels,
            [
                ("16 bit, 48 kHz".to_string(), 16),
                ("24 bit, 48 kHz".to_string(), 24),
                ("24 bit, 96 kHz".to_string(), 32),
            ]
        );
        assert_eq!(format_channels(Flow::Recording, None), [1, 2]);
        let six = DeviceFormat::pcm(6, 24, 32, 48_000);
        assert_eq!(format_channels(Flow::Playback, Some(&six)), [6]);
        let c = format_candidates(&[6], Some(0x60F));
        assert_eq!(c.len(), FORMAT_DEPTHS.len() * FORMAT_RATES.len());
        assert!(c.iter().all(|f| f.mask == 0x60F));
    }

    #[test]
    fn a_probe_is_kept_by_endpoint_until_its_shape_or_age_changes() {
        let st = DeviceFormat::pcm(2, 24, 32, 48_000);
        let t = Instant::now();
        let mut c = FormatCache::default();
        assert!(c.fresh("a", Flow::Playback, Some(&st), t).is_none());
        // An empty or refused probe is a probe all the same.
        c.remember("a", Flow::Playback, Some(&st), t, vec![], Probe::Done);
        c.remember(
            "b",
            Flow::Recording,
            Some(&st),
            t,
            vec![],
            Probe::Refused(ProbeError::DeviceInUse),
        );
        assert_eq!(
            c.fresh("a", Flow::Playback, Some(&st), t),
            Some((&[][..], Probe::Done))
        );
        // Another rate or depth: the same list.
        let other = DeviceFormat::pcm(2, 16, 16, 96_000);
        assert!(c.fresh("a", Flow::Playback, Some(&other), t).is_some());
        // 5.1 now: probed again; a recording endpoint isn't probed again for its channels.
        let six = DeviceFormat::pcm(6, 24, 32, 48_000);
        assert!(c.fresh("a", Flow::Playback, Some(&six), t).is_none());
        let mono = DeviceFormat::pcm(1, 16, 16, 48_000);
        assert_eq!(
            c.fresh("b", Flow::Recording, Some(&mono), t).map(|x| x.1),
            Some(Probe::Refused(ProbeError::DeviceInUse))
        );
        // Another endpoint, an old probe, a cleared cache: probed again.
        assert!(c.fresh("c", Flow::Playback, Some(&st), t).is_none());
        assert!(
            c.fresh("a", Flow::Playback, Some(&st), t + PROBE_MAX_AGE)
                .is_none()
        );
        c.clear();
        assert!(c.fresh("a", Flow::Playback, Some(&st), t).is_none());
    }

    #[test]
    fn the_current_format_is_always_a_choice() {
        let cur = DeviceFormat::pcm(2, 24, 32, 48_000);
        let got = choices(
            Some(cur),
            &[],
            Probe::Refused(ProbeError::ExclusiveNotAllowed),
        );
        assert_eq!(got.supported, [cur]);
        let list = [
            DeviceFormat::pcm(2, 16, 16, 44_100),
            DeviceFormat::pcm(2, 24, 24, 48_000),
        ];
        // Listed already (in another container): not added twice.
        assert_eq!(choices(Some(cur), &list, Probe::Done).supported, list);
        assert_eq!(choices(None, &[], Probe::Done).supported, []);
    }

    #[test]
    fn a_format_that_is_no_choice_is_described() {
        let f = DeviceFormat::pcm(2, 24, 32, 48_000);
        assert_eq!(
            describe_format(&f.wave_format(true)).as_deref(),
            Some("2 channel, 32 bit float, 48 kHz")
        );
        let odd = [0x55, 0, 2, 0, 0x44, 0xac, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(
            describe_format(&odd).as_deref(),
            Some("2 channel, 0 bit, format 0x0055, 44.1 kHz")
        );
        assert_eq!(describe_format(&odd[..6]), None);
    }

    #[test]
    fn a_probe_answer_says_why_it_failed() {
        assert_eq!(probe_answer(0), Ok(true));
        assert_eq!(probe_answer(1), Ok(false));
        assert_eq!(probe_answer(AUDCLNT_E_UNSUPPORTED_FORMAT), Ok(false));
        assert_eq!(
            probe_answer(AUDCLNT_E_DEVICE_IN_USE),
            Err(ProbeError::DeviceInUse)
        );
        assert_eq!(
            probe_answer(AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED),
            Err(ProbeError::ExclusiveNotAllowed)
        );
        for hr in [
            0,
            1,
            AUDCLNT_E_UNSUPPORTED_FORMAT,
            AUDCLNT_E_DEVICE_IN_USE,
            AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED,
        ] {
            assert!(probe_answer_expected(hr), "{hr:x}");
        }
        // AUDCLNT_E_DEVICE_INVALIDATED, E_FAIL: not cached
        assert!(!probe_answer_expected(0x8889_0004_u32 as i32));
        assert!(!probe_answer_expected(0x8000_4005_u32 as i32));
    }

    /// A fake endpoint: `stores` says whether SetDeviceFormat keeps the format, `fails` whether it says so.
    struct FakeFormat {
        now: Option<DeviceFormat>,
        stores: bool,
        fails: bool,
    }

    impl FormatEndpoint for FakeFormat {
        fn set_format(&mut self, f: &DeviceFormat) -> Result<(), String> {
            if self.stores {
                self.now = Some(*f);
            }
            if self.fails {
                Err("Element not found. (0x80070490)".into())
            } else {
                Ok(())
            }
        }
        fn current(&mut self) -> (Option<DeviceFormat>, Option<String>) {
            (self.now, None)
        }
    }

    #[test]
    fn a_format_write_is_judged_by_its_read_back() {
        let old = DeviceFormat::pcm(2, 16, 16, 48_000);
        let want = DeviceFormat::pcm(2, 24, 24, 96_000);
        let fake = |stores, fails| FakeFormat {
            now: Some(old),
            stores,
            fails,
        };
        assert_eq!(apply_device_format(&mut fake(true, false), want), Ok(()));
        // an error HRESULT with the format stored is success
        assert_eq!(apply_device_format(&mut fake(true, true), want), Ok(()));
        // S_OK with nothing stored is not
        let e = apply_device_format(&mut fake(false, false), want).unwrap_err();
        assert!(
            e.contains("did not change") && e.contains("16 bit, 48 kHz"),
            "{e}"
        );
        let e = apply_device_format(&mut fake(false, true), want).unwrap_err();
        assert!(
            e.contains("0x80070490") && e.contains("16 bit, 48 kHz"),
            "{e}"
        );
        // nothing readable
        let mut gone = FakeFormat {
            now: None,
            stores: false,
            fails: false,
        };
        let e = apply_device_format(&mut gone, want).unwrap_err();
        assert!(e.contains("could not be read"), "{e}");
    }

    #[test]
    fn peaks_take_the_first_two_channels() {
        assert_eq!(two_channel_peaks(&[]), None);
        assert_eq!(two_channel_peaks(&[0.5]), Some([0.5, 0.5]));
        assert_eq!(two_channel_peaks(&[0.25, 0.5, 1.0]), Some([0.25, 0.5]));
    }

    // Only where there is no backend: on Windows, macOS and Linux these would reach the real system.
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    #[test]
    fn not_available_off_windows() {
        assert!(read_mixer().is_none());
        assert!(open_output_meter().is_none());
        assert!(set_endpoint_volume(Flow::Playback, None, 50).is_err());
        assert!(set_endpoint_mute(Flow::Recording, None, true).is_err());
        assert!(playback_mute(None).is_err());
        assert!(set_monitoring_mute("Line In", true).is_err());
        assert!(set_monitoring_level("Line In", -6.0).is_err());
        assert!(read_formats(Flow::Playback, None, &mut FormatCache::default(), true).is_none());
        assert!(
            set_device_format(Flow::Playback, None, DeviceFormat::pcm(2, 16, 16, 48_000)).is_err()
        );
    }

    // Linux: what needs no G6, no amixer and no sound server; the format is the sound server's.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_names_itself_and_leaves_the_format_alone() {
        assert_eq!(OS_NAME, "Linux");
        assert!(open_output_meter().is_none());
        assert!(read_formats(Flow::Playback, None, &mut FormatCache::default(), true).is_none());
        let e = set_device_format(Flow::Playback, None, DeviceFormat::pcm(2, 16, 16, 48_000))
            .unwrap_err();
        assert!(e.contains("sound server"), "{e}");
    }
}
