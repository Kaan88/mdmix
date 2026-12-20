//! The macOS backend's logic: what the G6 looks like in Core Audio and how each read and write maps onto it. Pure,
//! on top of [`Hal`]; `mac.rs` implements [`Hal`] with Core Audio's `AudioObject` properties, the tests with a fake.
//!
//! macOS shows the G6 as one device with two channels each way (no speaker setup). Its inputs are not devices of
//! their own as on Windows but the input's data sources ('Line In', 'External Mic', 'S/PDIF In', 'What U Hear'), one
//! selected at a time, and macOS sets the volume of the selected one only. So the playback side is one endpoint,
//! 'Speakers', and the recording side is the selected source under the name Windows gives it. macOS has no default
//! communication device and exposes no monitoring controls of the G6.
//!
//! Every write is judged by reading it back, never by the call's status alone.

// Built elsewhere for its tests only.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use crate::settings::{EndpointDefaults, OsSettings, balance_of, balance_write};
use crate::{
    DeviceFormat, EndpointEntry, Flow, FormatChoices, FormatEndpoint, Mixer, Probe,
    apply_device_format, choices, is_g6_endpoint, percent_of_scalar, rate_text, scalar_of_percent,
    supported_list,
};

/// A Core Audio object id (`AudioObjectID`).
pub(crate) type DeviceId = u32;

/// The fields of a stream format (`AudioStreamBasicDescription`) that matter here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Asbd {
    pub rate: f64,
    /// Linear PCM (`kAudioFormatLinearPCM`).
    pub pcm: bool,
    pub flags: u32,
    pub bytes_per_frame: u32,
    pub channels: u32,
    pub bits: u32,
}

/// `kAudioFormatFlagIsFloat`.
pub(crate) const FLAG_FLOAT: u32 = 1;
/// `kAudioFormatFlagIsNonMixable`: a format for hog mode only, not a choice of the shared device.
pub(crate) const FLAG_NON_MIXABLE: u32 = 1 << 6;

/// The Core Audio reads and writes the backend makes. Elements are Core Audio's: 0 the main one, 1.. the channels.
/// The setters of the default device, the data source and the format return once the read gives the new value or a
/// short wait is over (Core Audio applies them asynchronously); the logic reads back either way.
pub(crate) trait Hal {
    fn devices(&mut self) -> Result<Vec<DeviceId>, String>;
    fn name(&mut self, dev: DeviceId) -> Option<String>;
    fn default_device(&mut self, flow: Flow) -> Option<DeviceId>;
    fn set_default_device(&mut self, flow: Flow, dev: DeviceId) -> Result<(), String>;
    /// The channels of the device's first stream in that direction, 0 when it has none.
    fn channels(&mut self, dev: DeviceId, flow: Flow) -> u32;
    /// Whether the element has a volume control at all (`AudioObjectHasProperty`), apart from whether it reads.
    fn has_volume(&mut self, dev: DeviceId, flow: Flow, element: u32) -> bool;
    /// `kAudioDevicePropertyVolumeScalar`, 0..1.
    fn volume(&mut self, dev: DeviceId, flow: Flow, element: u32) -> Option<f32>;
    /// `kAudioDevicePropertyVolumeDecibels`.
    fn volume_db(&mut self, dev: DeviceId, flow: Flow, element: u32) -> Option<f32>;
    fn set_volume(&mut self, dev: DeviceId, flow: Flow, element: u32, v: f32)
    -> Result<(), String>;
    fn mute(&mut self, dev: DeviceId, flow: Flow, element: u32) -> Option<bool>;
    fn set_mute(&mut self, dev: DeviceId, flow: Flow, element: u32, m: bool) -> Result<(), String>;
    /// The data sources (id, name), in Core Audio's order; empty when the device has none.
    fn data_sources(&mut self, dev: DeviceId, flow: Flow) -> Vec<(u32, String)>;
    fn data_source(&mut self, dev: DeviceId, flow: Flow) -> Option<u32>;
    fn set_data_source(&mut self, dev: DeviceId, flow: Flow, id: u32) -> Result<(), String>;
    /// The physical formats of the device's first stream in that direction.
    fn formats(&mut self, dev: DeviceId, flow: Flow) -> Vec<Asbd>;
    fn format(&mut self, dev: DeviceId, flow: Flow) -> Option<Asbd>;
    fn set_format(&mut self, dev: DeviceId, flow: Flow, f: &Asbd) -> Result<(), String>;
}

/// The name the playback side gets, as Windows names the G6's playback endpoint.
pub(crate) const PLAYBACK_NAME: &str = "Speakers";

/// The name Windows (and so the CLI and the window) gives an input macOS calls `mac`: 'S/PDIF In' is 'SPDIF In'.
pub(crate) fn source_key(mac: &str) -> &str {
    if mac == "S/PDIF In" { "SPDIF In" } else { mac }
}

fn flow_text(flow: Flow) -> &'static str {
    match flow {
        Flow::Playback => "output",
        Flow::Recording => "input",
    }
}

/// The G6s among Core Audio's devices, in Core Audio's order.
fn g6_all(hal: &mut dyn Hal) -> Result<Vec<DeviceId>, String> {
    let mut out = Vec::new();
    for dev in hal.devices()? {
        if hal.name(dev).is_some_and(|n| is_g6_endpoint(&n)) {
            out.push(dev);
        }
    }
    Ok(out)
}

/// The G6 among Core Audio's devices: the first; with more than one, a warning. (The HID side picks its own first G6;
/// nothing ties the two to the same unit.)
fn g6(hal: &mut dyn Hal) -> Result<DeviceId, String> {
    let all = g6_all(hal)?;
    if all.len() > 1 {
        crate::warn_many_g6();
    }
    all.first()
        .copied()
        .ok_or_else(|| "The G6 is not among macOS's audio devices.".into())
}

/// The selected input source of the G6: (id, Windows name).
fn selected_source(hal: &mut dyn Hal, dev: DeviceId) -> Option<(u32, String)> {
    let id = hal.data_source(dev, Flow::Recording)?;
    let sources = hal.data_sources(dev, Flow::Recording);
    let name = sources.into_iter().find(|(i, _)| *i == id)?.1;
    Some((id, source_key(&name).to_string()))
}

/// Whether `name` is the playback side's; names match ignoring case, as on Windows.
fn is_playback(name: &str) -> bool {
    name.eq_ignore_ascii_case(PLAYBACK_NAME)
}

/// The id of the input source Windows calls `name` (ignoring case, as on Windows).
fn source_id(hal: &mut dyn Hal, dev: DeviceId, name: &str) -> Result<u32, String> {
    hal.data_sources(dev, Flow::Recording)
        .into_iter()
        .find(|(_, n)| source_key(n).eq_ignore_ascii_case(name))
        .map(|(id, _)| id)
        .ok_or_else(|| format!("The G6 has no input called {name} on macOS."))
}

/// The G6 for a write to `endpoint` of `flow` (`None`: the playback side, or the selected input). A recording
/// endpoint other than the selected input is refused: macOS sets the selected input's volume only.
fn endpoint_device(
    hal: &mut dyn Hal,
    flow: Flow,
    endpoint: Option<&str>,
) -> Result<DeviceId, String> {
    let dev = g6(hal)?;
    match (flow, endpoint) {
        (_, None) => Ok(dev),
        (Flow::Playback, Some(name)) if is_playback(name) => Ok(dev),
        (Flow::Playback, Some(name)) => {
            Err(format!("The G6 has no output called {name} on macOS."))
        }
        (Flow::Recording, Some(name)) => {
            let id = source_id(hal, dev, name)?;
            match selected_source(hal, dev) {
                Some((now_id, _)) if now_id == id => Ok(dev),
                Some((_, now)) => Err(format!(
                    "macOS sets the volume of the G6's selected input only, which is {now}, not {name}."
                )),
                None => Err("macOS did not say which input of the G6 is selected.".into()),
            }
        }
    }
}

/// The volumes of the channels that have a volume control (elements 1..=n), or the main volume alone when no
/// channel has one; with the elements read. Empty (unreadable) when an element with a control does not read: a part
/// of the channels would let a write that moved one channel read back as done.
fn levels(hal: &mut dyn Hal, dev: DeviceId, flow: Flow) -> Vec<(u32, f32)> {
    let n = hal.channels(dev, flow);
    let mut els: Vec<u32> = (1..=n)
        .filter(|&el| hal.has_volume(dev, flow, el))
        .collect();
    if els.is_empty() && hal.has_volume(dev, flow, 0) {
        els.push(0);
    }
    let read: Option<Vec<(u32, f32)>> = els
        .iter()
        .map(|&el| hal.volume(dev, flow, el).map(|v| (el, v)))
        .collect();
    read.unwrap_or_default()
}

/// The volume macOS shows, as Windows' master volume: the loudest channel.
fn loudest(levels: &[(u32, f32)]) -> Option<(u32, f32)> {
    levels
        .iter()
        .copied()
        .reduce(|a, b| if b.1 > a.1 { b } else { a })
}

/// The mute: the main element's, else the first channel's.
fn muted(hal: &mut dyn Hal, dev: DeviceId, flow: Flow) -> Option<bool> {
    hal.mute(dev, flow, 0).or_else(|| hal.mute(dev, flow, 1))
}

fn entry(hal: &mut dyn Hal, dev: DeviceId, flow: Flow) -> Option<EndpointEntry> {
    let (el, v) = loudest(&levels(hal, dev, flow))?;
    Some(EndpointEntry {
        level_percent: percent_of_scalar(f64::from(v))?,
        level_db: f64::from(hal.volume_db(dev, flow, el)?),
        muted: muted(hal, dev, flow).unwrap_or(false),
        default: hal.default_device(flow) == Some(dev),
        percent_slack: None,
    })
}

/// The mixer: the playback side as 'Speakers' and the selected input under its Windows name. `None` without a G6.
pub(crate) fn read_mixer(hal: &mut dyn Hal) -> Option<Mixer> {
    let dev = g6(hal).ok()?;
    let playback = entry(hal, dev, Flow::Playback)
        .map(|e| (PLAYBACK_NAME.to_string(), e))
        .into_iter()
        .collect();
    let recording = match (selected_source(hal, dev), entry(hal, dev, Flow::Recording)) {
        (Some((_, name)), Some(e)) => vec![(name, e)],
        _ => Vec::new(),
    };
    Some(Mixer {
        playback,
        recording,
        monitoring: Vec::new(),
        speaker_layout: None,
    })
}

/// Writes `want` to each element, then reads the channels back.
fn write_levels(
    hal: &mut dyn Hal,
    dev: DeviceId,
    flow: Flow,
    want: &[(u32, f32)],
) -> (Result<(), String>, Vec<(u32, f32)>) {
    let mut wrote = Ok(());
    for &(el, v) in want {
        if let Err(e) = hal.set_volume(dev, flow, el, v) {
            wrote = wrote.and(Err(e));
        }
    }
    (wrote, levels(hal, dev, flow))
}

fn percent_text(levels: &[(u32, f32)]) -> String {
    loudest(levels)
        .and_then(|(_, v)| percent_of_scalar(f64::from(v)))
        .map_or_else(|| "unreadable".into(), |p| format!("{p}%"))
}

/// Why a write that did not read back as asked failed: the call's error, or that nothing changed.
fn why(wrote: Result<(), String>) -> String {
    wrote
        .err()
        .unwrap_or_else(|| "the value did not change".into())
}

/// A percent read back is the one asked for when it is within one: the G6's volume moves in steps.
fn near(got: Option<i64>, want: i64) -> bool {
    got.is_some_and(|g| (g - want).abs() <= 1)
}

/// Sets the volume (0..100 %, clamped); the channels keep their ratio, so the balance stays.
pub(crate) fn set_endpoint_volume(
    hal: &mut dyn Hal,
    flow: Flow,
    endpoint: Option<&str>,
    percent: i64,
) -> Result<(), String> {
    let dev = endpoint_device(hal, flow, endpoint)?;
    let now = levels(hal, dev, flow);
    let (_, loud) = loudest(&now)
        .ok_or_else(|| format!("macOS shows no volume for the G6's {}.", flow_text(flow)))?;
    let target = scalar_of_percent(percent);
    let want: Vec<(u32, f32)> = now
        .iter()
        .map(|&(el, v)| {
            (
                el,
                if loud > 0.0 {
                    v / loud * target
                } else {
                    target
                },
            )
        })
        .collect();
    let (wrote, after) = write_levels(hal, dev, flow, &want);
    let percent = percent.clamp(0, 100);
    // Every channel must read back as written, so a channel left behind (and the balance it changes) is an error;
    // so is a read-back that does not cover every channel written.
    let each = after.len() == want.len()
        && want.iter().all(|&(el, v)| {
            let got = after.iter().find(|(e, _)| *e == el).map(|(_, g)| *g);
            let pct = |x: f32| percent_of_scalar(f64::from(x));
            got.is_some_and(|g| pct(v).is_some_and(|p| near(pct(g), p)))
        });
    if each {
        return Ok(());
    }
    Err(format!(
        "macOS did not take {percent}% for the G6's {} ({}); it is {}.",
        flow_text(flow),
        why(wrote),
        percent_text(&after)
    ))
}

/// Sets one channel's volume: `channel` 0 is left, 1 right.
pub(crate) fn set_endpoint_channel_volume(
    hal: &mut dyn Hal,
    flow: Flow,
    endpoint: Option<&str>,
    channel: u32,
    percent: i64,
) -> Result<(), String> {
    let dev = endpoint_device(hal, flow, endpoint)?;
    let el = channel + 1;
    if hal.volume(dev, flow, el).is_none() {
        return Err(format!(
            "macOS shows no volume for channel {channel} of the G6's {}.",
            flow_text(flow)
        ));
    }
    let wrote = hal.set_volume(dev, flow, el, scalar_of_percent(percent));
    let got = hal
        .volume(dev, flow, el)
        .and_then(|v| percent_of_scalar(f64::from(v)));
    let percent = percent.clamp(0, 100);
    if near(got, percent) {
        return Ok(());
    }
    Err(format!(
        "macOS did not take {percent}% for channel {channel} of the G6's {} ({}); it is {}.",
        flow_text(flow),
        why(wrote),
        got.map_or_else(|| "unreadable".into(), |g| format!("{g}%"))
    ))
}

/// The elements of the mute: the main one where it has it, else the channels that do.
fn mute_elements(hal: &mut dyn Hal, dev: DeviceId, flow: Flow) -> Result<Vec<u32>, String> {
    let elements: Vec<u32> = if hal.mute(dev, flow, 0).is_some() {
        vec![0]
    } else {
        (1..=hal.channels(dev, flow))
            .filter(|&el| hal.mute(dev, flow, el).is_some())
            .collect()
    };
    if elements.is_empty() {
        return Err(format!(
            "macOS shows no mute for the G6's {}.",
            flow_text(flow)
        ));
    }
    Ok(elements)
}

/// The playback side's name and whether it is muted.
pub(crate) fn playback_mute(
    hal: &mut dyn Hal,
    endpoint: Option<&str>,
) -> Result<(String, bool), String> {
    let flow = Flow::Playback;
    let dev = endpoint_device(hal, flow, endpoint)?;
    let mutes: Vec<Option<bool>> = mute_elements(hal, dev, flow)?
        .into_iter()
        .map(|el| hal.mute(dev, flow, el))
        .collect();
    match mutes.first() {
        Some(Some(m)) if mutes.iter().all(|x| x == &Some(*m)) => {
            Ok((PLAYBACK_NAME.to_string(), *m))
        }
        _ => Err("macOS gives the G6's channels no one mute.".into()),
    }
}

/// Sets the mute: the main element's where there is one, else each channel's.
pub(crate) fn set_endpoint_mute(
    hal: &mut dyn Hal,
    flow: Flow,
    endpoint: Option<&str>,
    m: bool,
) -> Result<(), String> {
    let dev = endpoint_device(hal, flow, endpoint)?;
    let elements = mute_elements(hal, dev, flow)?;
    let mut wrote = Ok(());
    for &el in &elements {
        if let Err(e) = hal.set_mute(dev, flow, el, m) {
            wrote = wrote.and(Err(e));
        }
    }
    if elements
        .iter()
        .all(|&el| hal.mute(dev, flow, el) == Some(m))
    {
        return Ok(());
    }
    Err(format!(
        "macOS did not {} the G6's {} ({}).",
        if m { "mute" } else { "unmute" },
        flow_text(flow),
        why(wrote)
    ))
}

/// Sets the left/right balance (-100..100): the louder side keeps the louder channel's volume.
pub(crate) fn set_balance(
    hal: &mut dyn Hal,
    flow: Flow,
    endpoint: Option<&str>,
    balance: i64,
) -> Result<(), String> {
    let dev = endpoint_device(hal, flow, endpoint)?;
    let now = levels(hal, dev, flow);
    let values: Vec<f32> = now.iter().map(|(_, v)| *v).collect();
    let [l, r] = balance_write(&values, balance)?;
    let (wrote, after) = write_levels(hal, dev, flow, &[(now[0].0, l), (now[1].0, r)]);
    let got = balance_of(&after.iter().map(|(_, v)| *v).collect::<Vec<_>>());
    let balance = balance.clamp(-100, 100);
    if near(got, balance) {
        return Ok(());
    }
    Err(format!(
        "macOS did not take the balance {balance:+} for the G6's {} ({}); it is {}.",
        flow_text(flow),
        why(wrote),
        got.map_or_else(|| "unreadable".into(), |g| format!("{g:+}"))
    ))
}

/// What macOS answers for a default communication device.
pub(crate) const NO_COMMUNICATION_ROLE: &str =
    "macOS has no default communication device; only Device can be set there.";

/// Makes the G6 the default device of `flow`; for an input, `endpoint` (`None`: the selected one) is selected first.
/// macOS has one default role, so `Both` (the CLI's default) is that role and `Communication` alone is refused.
pub(crate) fn set_default_endpoint_of(
    hal: &mut dyn Hal,
    flow: Flow,
    endpoint: Option<&str>,
    role: crate::settings::DefaultRole,
) -> Result<(), String> {
    if !role.device() {
        return Err(NO_COMMUNICATION_ROLE.into());
    }
    let dev = g6(hal)?;
    let want_source = match (flow, endpoint) {
        (Flow::Playback, None) => None,
        (Flow::Playback, Some(name)) if is_playback(name) => None,
        (Flow::Playback, Some(name)) => {
            return Err(format!("The G6 has no output called {name} on macOS."));
        }
        (Flow::Recording, Some(name)) => Some((source_id(hal, dev, name)?, name.to_string())),
        (Flow::Recording, None) => None,
    };
    let mut wrote = Ok(());
    // The source selected before, when this call changes it: put back if the default device does not take.
    // (`changed_source`: this call selected a new source; `old_source` may still be None when none could be read.)
    let mut old_source = None;
    let mut changed_source = false;
    if let Some((id, name)) = &want_source
        && hal.data_source(dev, flow) != Some(*id)
    {
        old_source = hal.data_source(dev, flow);
        changed_source = true;
        let set = hal.set_data_source(dev, flow, *id);
        // The input first: a source that did not take leaves the default device alone, so nothing is half done.
        if hal.data_source(dev, flow) != Some(*id) {
            return Err(format!(
                "macOS did not select the G6's {name} ({}); the default input was left alone.",
                why(set)
            ));
        }
    }
    let set_tried = hal.default_device(flow) != Some(dev);
    if set_tried && let Err(e) = hal.set_default_device(flow, dev) {
        wrote = Err(e);
    }
    let after = hal.default_device(flow);
    if after.is_none() && wrote.is_ok() {
        // The set was accepted but the default could not be read back: it may well have taken (or the
        // default may have changed since), so the selected input is kept rather than rolled back blind.
        let what = match &want_source {
            Some((id, name)) => match hal.data_source(dev, flow) {
                Some(now) if now == *id => format!(" The G6's selected input is {name}."),
                Some(now) => {
                    let other = hal
                        .data_sources(dev, flow)
                        .into_iter()
                        .find(|(i, _)| *i == now)
                        .map_or_else(
                            || "another input".to_string(),
                            |(_, n)| source_key(&n).to_string(),
                        );
                    format!(" The G6's selected input is now {other}, not {name}.")
                }
                None => " The G6's selected input could not be read.".to_string(),
            },
            None => String::new(),
        };
        let head = if set_tried {
            "macOS accepted the G6 as"
        } else {
            "The G6 was already"
        };
        return Err(format!(
            "{head} the default {}, but the default could not be read back.{what}",
            flow_text(flow)
        ));
    }
    let is_default = after == Some(dev);
    let source_ok = want_source
        .as_ref()
        .is_none_or(|(id, _)| hal.data_source(dev, flow) == Some(*id));
    if is_default && source_ok {
        return Ok(());
    }
    let source_name = |hal: &mut dyn Hal, id: Option<u32>| {
        id.and_then(|id| {
            hal.data_sources(dev, flow)
                .into_iter()
                .find(|(i, _)| *i == id)
                .map(|(_, n)| source_key(&n).to_string())
        })
    };
    if is_default {
        // The default took; the selected input moved since.
        let now = hal.data_source(dev, flow);
        let wanted = want_source.as_ref().map_or("", |(_, n)| n.as_str());
        return Err(match source_name(hal, now) {
            Some(n) => format!(
                "The G6 is now the default {}, but it records from {n}, not {wanted}.",
                flow_text(flow)
            ),
            None => format!(
                "The G6 is now the default {}, but its selected input could not be read back as {wanted}.",
                flow_text(flow)
            ),
        });
    }
    let what = match &want_source {
        Some((_, name)) => format!("the G6's {name}"),
        None => format!("the G6's {}", flow_text(flow)),
    };
    let mut msg = format!(
        "macOS did not make {what} the default {} ({}).",
        flow_text(flow),
        why(wrote)
    );
    if let (Some((id, name)), true) = (&want_source, changed_source) {
        match old_source {
            None => {
                msg += &format!(
                    " The G6's selected input was changed to {name}; the input selected before is unknown, so it was not put back."
                );
            }
            Some(old) => {
                let back = hal.set_data_source(dev, flow, old);
                let now = hal.data_source(dev, flow);
                let old_name = source_name(hal, Some(old))
                    .unwrap_or_else(|| "the input selected before".into());
                if now == Some(old) {
                    msg += &format!(" The G6's selected input was put back to {old_name}.");
                } else if now == Some(*id) {
                    msg += &format!(
                        " The G6's selected input is now {name}, not {old_name}: it could not be put back ({}).",
                        why(back)
                    );
                } else {
                    msg += &format!(
                        " The G6's selected input was changed from {old_name} and could not be put back ({}).",
                        why(back)
                    );
                }
            }
        }
    }
    Err(msg)
}

/// As [`set_default_endpoint_of`], by name alone: 'Speakers' is the output, any other name an input.
pub(crate) fn set_default_endpoint(
    hal: &mut dyn Hal,
    endpoint: &str,
    role: crate::settings::DefaultRole,
) -> Result<(), String> {
    let flow = if is_playback(endpoint) {
        Flow::Playback
    } else {
        Flow::Recording
    };
    set_default_endpoint_of(hal, flow, Some(endpoint), role)
}

/// The defaults and balances `--status` shows: the output, and each input (default when the G6 is the default input
/// and that input is selected). macOS has no communication role, so it reads as not held.
pub(crate) fn read_settings(hal: &mut dyn Hal) -> OsSettings {
    let Ok(dev) = g6(hal) else {
        return OsSettings::default();
    };
    let out_default = hal.default_device(Flow::Playback) == Some(dev);
    let in_default = hal.default_device(Flow::Recording) == Some(dev);
    let selected = hal.data_source(dev, Flow::Recording);
    let mut defaults = vec![EndpointDefaults {
        name: PLAYBACK_NAME.into(),
        flow: Flow::Playback,
        default_device: out_default,
        default_communication: false,
    }];
    for (id, name) in hal.data_sources(dev, Flow::Recording) {
        defaults.push(EndpointDefaults {
            name: source_key(&name).into(),
            flow: Flow::Recording,
            default_device: in_default && selected == Some(id),
            default_communication: false,
        });
    }
    let mut balance = Vec::new();
    let mut add = |hal: &mut dyn Hal, flow: Flow, name: String| {
        let v: Vec<f32> = levels(hal, dev, flow).iter().map(|(_, v)| *v).collect();
        if let Some(b) = balance_of(&v) {
            balance.push((flow, name, b));
        }
    };
    add(hal, Flow::Playback, PLAYBACK_NAME.into());
    if let Some((_, name)) = selected_source(hal, dev) {
        add(hal, Flow::Recording, name);
    }
    OsSettings {
        defaults: Some(defaults),
        balance: Some(balance),
    }
}

/// A stream format as a PCM choice: `None` for float, non-PCM or an empty format. 24-bit audio in four bytes has a
/// 32-bit container, as on Windows.
pub(crate) fn device_format(a: &Asbd) -> Option<DeviceFormat> {
    if !a.pcm || a.flags & FLAG_FLOAT != 0 || a.channels == 0 || a.bits == 0 {
        return None;
    }
    let channels = u16::try_from(a.channels).ok()?;
    let container = u16::try_from(a.bytes_per_frame / a.channels * 8).ok()?;
    let rate = a.rate.round();
    (rate > 0.0 && rate < f64::from(u32::MAX)).then(|| {
        DeviceFormat::pcm(
            channels,
            u16::try_from(a.bits).unwrap_or(0),
            container,
            rate as u32,
        )
    })
}

/// A format that is no PCM choice, described.
fn describe(a: &Asbd) -> String {
    let kind = if a.flags & FLAG_FLOAT != 0 {
        format!("{} bit float", a.bits)
    } else if a.pcm {
        format!("{} bit", a.bits)
    } else {
        format!("{} bit, not PCM", a.bits)
    };
    format!(
        "{} channel, {kind}, {}",
        a.channels,
        rate_text(a.rate.round() as u32)
    )
}

/// The G6 for a format read or write: the formats are the device's, whichever input is named.
fn format_device(
    hal: &mut dyn Hal,
    flow: Flow,
    endpoint: Option<&str>,
) -> Result<DeviceId, String> {
    let dev = g6(hal)?;
    match (flow, endpoint) {
        (_, None) => Ok(dev),
        (Flow::Playback, Some(name)) if is_playback(name) => Ok(dev),
        (Flow::Playback, Some(name)) => {
            Err(format!("The G6 has no output called {name} on macOS."))
        }
        (Flow::Recording, Some(name)) => source_id(hal, dev, name).map(|_| dev),
    }
}

/// The format in use and the shared (mixable) PCM formats macOS offers. The list is a property read, so it is
/// always complete ([`Probe::Done`]).
pub(crate) fn read_formats(
    hal: &mut dyn Hal,
    flow: Flow,
    endpoint: Option<&str>,
) -> Option<FormatChoices> {
    let dev = format_device(hal, flow, endpoint).ok()?;
    let now = hal.format(dev, flow);
    let current = now.as_ref().and_then(device_format);
    let offered = hal
        .formats(dev, flow)
        .iter()
        .filter(|a| a.flags & FLAG_NON_MIXABLE == 0)
        .filter_map(device_format)
        .collect::<Vec<_>>();
    let mut out = choices(current, &supported_list(offered), Probe::Done);
    if current.is_none() {
        out.current_text = now.as_ref().map(describe);
    }
    Some(out)
}

/// The format write on one stream, for [`apply_device_format`].
struct MacFormat<'a> {
    hal: &'a mut dyn Hal,
    dev: DeviceId,
    flow: Flow,
    asbd: Asbd,
}

impl FormatEndpoint for MacFormat<'_> {
    fn set_format(&mut self, _: &DeviceFormat) -> Result<(), String> {
        self.hal.set_format(self.dev, self.flow, &self.asbd)
    }

    fn current(&mut self) -> (Option<DeviceFormat>, Option<String>) {
        let now = self.hal.format(self.dev, self.flow);
        let f = now.as_ref().and_then(device_format);
        (
            f,
            if f.is_none() {
                now.as_ref().map(describe)
            } else {
                None
            },
        )
    }
}

/// Sets the stream's physical format to the offered shared format that is `format`'s choice, judged by reading it
/// back. On the G6 the output and input share one clock, so a new rate moves both.
pub(crate) fn set_device_format(
    hal: &mut dyn Hal,
    flow: Flow,
    endpoint: Option<&str>,
    format: DeviceFormat,
) -> Result<(), String> {
    let dev = format_device(hal, flow, endpoint)?;
    let asbd = hal
        .formats(dev, flow)
        .into_iter()
        .filter(|a| a.flags & FLAG_NON_MIXABLE == 0)
        .find(|a| device_format(a).is_some_and(|f| f.same_choice(&format)))
        .ok_or_else(|| {
            format!(
                "The G6's {} doesn't offer {} on macOS.",
                flow_text(flow),
                format.label_with_channels()
            )
        })?;
    apply_device_format(
        &mut MacFormat {
            hal,
            dev,
            flow,
            asbd,
        },
        format,
    )
}

#[cfg(test)]
#[path = "mac_logic_tests.rs"]
mod tests;
