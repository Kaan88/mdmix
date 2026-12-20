//! The Linux backend's logic: the G6's ALSA mixer controls, as the kernel's `snd-usb-audio` driver makes them from
//! the G6's USB Audio Control, read and written through `amixer`. Pure, on top of [`Alsa`]; `alsa_sys.rs` implements
//! it by running `amixer` and reading `/proc/asound`, the tests with a fake fed the controls of a real G6
//! (`fixtures/g6-amixer-contents.txt`).
//!
//! A G6 (firmware 2.1.250903.1324) shows these controls (`amixer -c <card> contents`):
//!
//! - `Speaker Playback Volume` (0..128, -64..0 dB) and `Speaker Playback Switch`: the playback master, which this
//!   crate calls 'Speakers' as Windows does.
//! - `<input> Capture Volume` (0..57, -48..+9 dB) and `<input> Capture Switch` for 'Line In', 'External Mic',
//!   'S/PDIF In' and 'What U Hear': the recording side, one entry per input as on Windows. `PCM Capture Source`
//!   picks which one is recorded.
//! - `<input> Playback Volume` (0..146, -64..+9 dB) and `<input> Playback Switch` for 'Line In', 'External Mic' and
//!   'S/PDIF In': the monitoring parts (the input played on the output).
//! - `Speaker Clock Source` ('DSP Clock', 'Stereo Direct'): follows Direct mode, see `clock.rs`.
//!
//! The switches are ALSA's "on = sound passes", so a mute is the switch off. Volumes in percent are ALSA's mapped
//! volume (what `alsamixer` and `amixer -M` show): linear in raw steps over a range of 24 dB or less, otherwise
//! `10^(dB/60)` scaled so that 0 % is the lowest step and 100 % the highest. Every write is judged by reading the
//! controls back, never by `amixer`'s exit status alone.

// Built elsewhere for its tests only.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use crate::{EndpointEntry, Flow, LevelRange, Mixer, MonitoringEntry, round2};

/// The G6's USB id as `/proc/asound/cardN/usbid` gives it.
pub(crate) const G6_USB_ID: &str = "041e:3256";

/// What the backend needs from the system: the sound cards' USB ids, a card's controls, and a control write.
pub(crate) trait Alsa {
    /// (card number, USB id 'vvvv:pppp') of every USB sound card.
    fn usb_cards(&mut self) -> Vec<(u32, String)>;
    /// What `amixer -c <card> contents` prints (in the C locale).
    fn contents(&mut self, card: u32) -> Result<String, String>;
    /// `amixer -c <card> cset <id> <value>`: `id` as amixer takes it ('numid=14',
    /// 'iface=MIXER,name=Speaker Clock Source'), `value` as amixer takes it ('60,60', 'on', 'Stereo Direct').
    fn cset(&mut self, card: u32, id: &str, value: &str) -> Result<(), String>;
    /// `amixer -c <card> cget <id>`: one control, in the form `contents` lists it.
    fn cget(&mut self, card: u32, id: &str) -> Result<String, String>;
}

/// The kind of a control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Integer,
    Boolean,
    Enumerated,
    Other,
}

/// The dB scale an integer control reports (its TLV).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum DbScale {
    /// `dBminmax`: the lowest step is `min_db`, the highest `max_db`, linear in dB between.
    MinMax { min_db: f64, max_db: f64 },
    /// `dBscale`: the lowest step is `min_db`, each step `step_db` more.
    Step { min_db: f64, step_db: f64 },
}

/// One ALSA control as `amixer contents` lists it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Control {
    pub numid: u32,
    pub name: String,
    pub kind: Kind,
    pub min: i64,
    pub max: i64,
    /// The current values, one per channel; a boolean is 1 for on, an enumeration the item's index.
    pub values: Vec<i64>,
    /// An enumeration's item names, in order.
    pub items: Vec<String>,
    pub db: Option<DbScale>,
}

fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split(',')
        .find_map(|part| part.trim().strip_prefix(key)?.strip_prefix('='))
}

fn db_value(s: &str) -> Option<f64> {
    s.trim().strip_suffix("dB")?.parse().ok()
}

/// The controls `amixer contents` printed, in its order. Lines it doesn't know are skipped.
pub(crate) fn parse_contents(text: &str) -> Vec<Control> {
    let mut out: Vec<Control> = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("numid=") {
            let numid = rest
                .split(',')
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            let name = line
                .find("name='")
                .and_then(|i| {
                    let tail = &line[i + 6..];
                    tail.rfind('\'').map(|j| tail[..j].to_string())
                })
                .unwrap_or_default();
            out.push(Control {
                numid,
                name,
                kind: Kind::Other,
                min: 0,
                max: 0,
                values: Vec::new(),
                items: Vec::new(),
                db: None,
            });
            continue;
        }
        let Some(c) = out.last_mut() else { continue };
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("; type=") {
            c.kind = match rest.split(',').next() {
                Some("INTEGER") => Kind::Integer,
                Some("BOOLEAN") => Kind::Boolean,
                Some("ENUMERATED") => Kind::Enumerated,
                _ => Kind::Other,
            };
            c.min = field(rest, "min").and_then(|v| v.parse().ok()).unwrap_or(0);
            c.max = field(rest, "max").and_then(|v| v.parse().ok()).unwrap_or(0);
        } else if let Some(rest) = t.strip_prefix("; Item #") {
            if let Some((_, name)) = rest.split_once(' ') {
                c.items.push(name.trim().trim_matches('\'').to_string());
            }
        } else if let Some(rest) = t.strip_prefix(": values=") {
            c.values = rest
                .split(',')
                .filter_map(|v| match v.trim() {
                    "on" => Some(1),
                    "off" => Some(0),
                    n => n.parse().ok(),
                })
                .collect();
        } else if let Some(rest) = t.strip_prefix("| dBminmax") {
            // 'dBminmax-min=..' or 'dBminmaxmute-min=..'
            let rest = rest.trim_start_matches("mute").trim_start_matches('-');
            if let (Some(min_db), Some(max_db)) = (
                field(rest, "min").and_then(db_value),
                field(rest, "max").and_then(db_value),
            ) {
                c.db = Some(DbScale::MinMax { min_db, max_db });
            }
        } else if let Some(rest) = t.strip_prefix("| dBscale-")
            && let (Some(min_db), Some(step_db)) = (
                field(rest, "min").and_then(db_value),
                field(rest, "step").and_then(db_value),
            )
        {
            c.db = Some(DbScale::Step { min_db, step_db });
        }
    }
    out
}

impl Control {
    /// The level of raw value `v` in dB, `None` without a dB scale.
    pub fn db_of(&self, v: i64) -> Option<f64> {
        let steps = (v - self.min) as f64;
        match self.db? {
            DbScale::MinMax { min_db, max_db } => {
                let span = (self.max - self.min) as f64;
                Some(if span > 0.0 {
                    min_db + steps / span * (max_db - min_db)
                } else {
                    min_db
                })
            }
            DbScale::Step { min_db, step_db } => Some(min_db + steps * step_db),
        }
    }

    /// The dB range, `None` without a dB scale.
    pub fn range(&self) -> Option<LevelRange> {
        let (lo, hi) = (self.db_of(self.min)?, self.db_of(self.max)?);
        let steps = (self.max - self.min).max(1) as f64;
        LevelRange {
            min_db: lo,
            max_db: hi,
            step_db: (hi - lo) / steps,
        }
        .checked()
    }

    /// The raw value nearest to `db`, within the control's range.
    pub fn raw_of_db(&self, db: f64) -> Option<i64> {
        let r = self.range()?;
        if r.step_db <= 0.0 {
            return Some(self.min);
        }
        let v = self.min as f64 + ((db - r.min_db) / r.step_db).round();
        Some((v as i64).clamp(self.min, self.max))
    }

    /// Whether the range is wide enough for ALSA's mapped (logarithmic) volume, as alsamixer decides.
    fn mapped(&self) -> Option<LevelRange> {
        self.range().filter(|r| r.max_db - r.min_db > 24.0)
    }

    /// Raw value `v` as ALSA's mapped volume in percent (0..100), rounded.
    pub fn percent_of(&self, v: i64) -> Option<i64> {
        let frac = match self.mapped() {
            Some(r) => {
                let norm = |db: f64| 10f64.powf((db - r.max_db) / 60.0);
                let min_norm = norm(r.min_db);
                (norm(self.db_of(v)?) - min_norm) / (1.0 - min_norm)
            }
            None if self.max > self.min => (v - self.min) as f64 / (self.max - self.min) as f64,
            None => return None,
        };
        crate::round_percent(frac.clamp(0.0, 1.0))
    }

    /// The raw value for `percent` (clamped to 0..100) of ALSA's mapped volume.
    pub fn raw_of_percent(&self, percent: i64) -> Option<i64> {
        let frac = percent.clamp(0, 100) as f64 / 100.0;
        match self.mapped() {
            Some(r) => {
                let min_norm = 10f64.powf((r.min_db - r.max_db) / 60.0);
                let norm = frac * (1.0 - min_norm) + min_norm;
                self.raw_of_db(60.0 * norm.log10() + r.max_db)
            }
            None if self.max > self.min => {
                Some(self.min + (frac * (self.max - self.min) as f64).round() as i64)
            }
            None => None,
        }
    }

    /// Half the largest step between neighbouring raw values, in percent of the mapped volume, rounded up: how far
    /// a written percent can read back from the asked one. (A capture volume of the G6, 1 dB steps near +9 dB, moves
    /// about 4 % a step at the top.)
    pub fn percent_slack(&self) -> Option<i64> {
        let frac = |v: i64| -> Option<f64> {
            Some(match self.mapped() {
                Some(r) => {
                    let norm = |db: f64| 10f64.powf((db - r.max_db) / 60.0);
                    let min_norm = norm(r.min_db);
                    (norm(self.db_of(v)?) - min_norm) / (1.0 - min_norm)
                }
                None if self.max > self.min => (v - self.min) as f64 / (self.max - self.min) as f64,
                None => return None,
            })
        };
        let mut largest: f64 = 0.0;
        for v in self.min..self.max {
            largest = largest.max(frac(v + 1)? - frac(v)?);
        }
        Some(((largest * 100.0 / 2.0).ceil() as i64).max(1))
    }

    /// The loudest channel's raw value.
    fn loudest(&self) -> Option<i64> {
        self.values.iter().copied().max()
    }

    /// The enumeration's current item name.
    pub fn item(&self) -> Option<&str> {
        let i = usize::try_from(*self.values.first()?).ok()?;
        self.items.get(i).map(String::as_str)
    }

    /// The `id` argument of a write to this control.
    fn id(&self) -> String {
        format!("numid={}", self.numid)
    }
}

/// The name of the playback master, as Windows names the G6's playback endpoint.
pub(crate) const PLAYBACK_NAME: &str = "Speakers";
/// The ALSA base name of the playback master.
const SPEAKER: &str = "Speaker";

/// The name Windows (and so the CLI and the window) gives an input ALSA calls `alsa`: 'S/PDIF In' is 'SPDIF In'.
pub(crate) fn source_key(alsa: &str) -> &str {
    if alsa == "S/PDIF In" {
        "SPDIF In"
    } else {
        alsa
    }
}

fn find<'a>(controls: &'a [Control], name: &str) -> Option<&'a Control> {
    controls.iter().find(|c| c.name == name)
}

/// The ALSA base name ('S/PDIF In') of the entry Windows calls `key` ('SPDIF In') among the controls ending in
/// `suffix`, ignoring case as Windows does.
fn base_of<'a>(controls: &'a [Control], key: &str, suffix: &str) -> Option<&'a str> {
    controls.iter().find_map(|c| {
        let base = c.name.strip_suffix(suffix)?;
        (base != SPEAKER && source_key(base).eq_ignore_ascii_case(key)).then_some(base)
    })
}

/// The G6's cards, by USB id, in card order.
pub(crate) fn g6_cards(alsa: &mut dyn Alsa) -> Vec<u32> {
    let mut cards: Vec<u32> = alsa
        .usb_cards()
        .into_iter()
        .filter(|(_, id)| id.trim().eq_ignore_ascii_case(G6_USB_ID))
        .map(|(n, _)| n)
        .collect();
    cards.sort_unstable();
    cards
}

/// The G6's ALSA card: the first; with more than one, a warning (the HID side picks its own first G6, and nothing
/// ties the two to the same unit).
pub(crate) fn g6_card(alsa: &mut dyn Alsa) -> Result<u32, String> {
    let cards = g6_cards(alsa);
    if cards.len() > 1 {
        crate::warn_many_g6();
    }
    cards
        .first()
        .copied()
        .ok_or_else(|| "The G6 is not among ALSA's sound cards (/proc/asound).".into())
}

/// The G6's card and its controls.
pub(crate) fn g6_controls(alsa: &mut dyn Alsa) -> Result<(u32, Vec<Control>), String> {
    let card = g6_card(alsa)?;
    let controls = parse_contents(&alsa.contents(card)?);
    Ok((card, controls))
}

/// An entry of a volume and its switch. A switch that reads no value makes the mute unknown, and an entry has no
/// unknown mute, so the entry is left out (unread) rather than shown unmuted; a volume without any switch is
/// never muted.
fn entry(vol: &Control, switch: Option<&Control>) -> Option<EndpointEntry> {
    let raw = vol.loudest()?;
    let muted = match switch {
        None => false,
        Some(s) => *s.values.first()? == 0,
    };
    Some(EndpointEntry {
        level_percent: vol.percent_of(raw)?,
        level_db: round2(vol.db_of(raw)?),
        muted,
        default: false,
        percent_slack: vol.percent_slack(),
    })
}

/// The mixer from the G6's controls: the playback master as 'Speakers', each input's capture volume as a recording
/// entry, each input's playback volume as a monitoring entry. `defaults` says which of them the sound server uses
/// as its default (see [`crate::alsa_sys`]); the selected capture source is the default input.
pub(crate) fn mixer_of(controls: &[Control], defaults: (bool, bool)) -> Mixer {
    let mut m = Mixer::default();
    let selected = find(controls, "PCM Capture Source").and_then(Control::item);
    for c in controls {
        if let Some(base) = c.name.strip_suffix(" Playback Volume") {
            let switch = find(controls, &format!("{base} Playback Switch"));
            if base == SPEAKER {
                if let Some(mut e) = entry(c, switch) {
                    e.default = defaults.0;
                    m.playback.push((PLAYBACK_NAME.into(), e));
                }
            } else {
                let raw = c.loudest();
                m.monitoring.push((
                    source_key(base).into(),
                    MonitoringEntry {
                        level_db: raw.and_then(|v| c.db_of(v)).map(round2),
                        muted: switch.and_then(|s| s.values.first()).map(|v| *v == 0),
                        level_range: c.range(),
                    },
                ));
            }
        } else if let Some(base) = c.name.strip_suffix(" Capture Volume") {
            let switch = find(controls, &format!("{base} Capture Switch"));
            if let Some(mut e) = entry(c, switch) {
                e.default = defaults.1 && selected == Some(base);
                m.recording.push((source_key(base).into(), e));
            }
        }
    }
    m
}

/// The mixer of the G6, or why there is none (no G6 card, `amixer` missing or failing). `defaults` tells, for a
/// card, whether the sound server's default output and input are on it.
pub(crate) fn read_mixer(
    alsa: &mut dyn Alsa,
    defaults: impl FnOnce(u32) -> (bool, bool),
) -> Result<Mixer, String> {
    let (card, controls) = g6_controls(alsa)?;
    Ok(mixer_of(&controls, defaults(card)))
}

/// The ALSA card of the sound server's node called `name`, from what `pactl list sinks` (or `sources`) prints: the
/// `alsa.card` property of the block whose `Name:` it is.
pub(crate) fn card_of_node(list: &str, name: &str) -> Option<u32> {
    let mut in_block = false;
    for line in list.lines() {
        let t = line.trim();
        if !line.starts_with(char::is_whitespace) {
            in_block = false;
        } else if let Some(n) = t.strip_prefix("Name:") {
            in_block = !name.is_empty() && n.trim() == name;
        } else if in_block && let Some(v) = t.strip_prefix("alsa.card = ") {
            return v.trim().trim_matches('"').parse().ok();
        }
    }
    None
}

/// The volume and switch controls of a G6 endpoint: `None` is the playback master, a recording endpoint its input.
fn endpoint_names(
    controls: &[Control],
    flow: Flow,
    endpoint: Option<&str>,
) -> Result<(String, String, String), String> {
    let (base, dir) = match (flow, endpoint) {
        (Flow::Playback, None) => (SPEAKER, "Playback"),
        (Flow::Playback, Some(n)) if n.eq_ignore_ascii_case(PLAYBACK_NAME) => (SPEAKER, "Playback"),
        (Flow::Playback, Some(n)) => {
            return Err(format!(
                "The G6 has no playback endpoint called {n} on Linux."
            ));
        }
        (Flow::Recording, None) => {
            let sel = find(controls, "PCM Capture Source")
                .and_then(Control::item)
                .ok_or("ALSA shows no selected input of the G6 (PCM Capture Source).")?;
            (sel, "Capture")
        }
        (Flow::Recording, Some(n)) => (
            base_of(controls, n, " Capture Volume")
                .ok_or_else(|| format!("The G6 has no input called {n} on Linux."))?,
            "Capture",
        ),
    };
    let shown = if base == SPEAKER {
        PLAYBACK_NAME.to_string()
    } else {
        source_key(base).to_string()
    };
    Ok((
        format!("{base} {dir} Volume"),
        format!("{base} {dir} Switch"),
        shown,
    ))
}

fn values_text(v: &[i64]) -> String {
    v.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
}

/// Why a write that did not read back as asked failed: amixer's error, or that nothing changed.
fn why(wrote: Result<(), String>) -> String {
    wrote
        .err()
        .unwrap_or_else(|| "the value did not change".into())
}

/// Writes raw `want` to the control called `name` and reads the card back: `Ok` with the control as it is now.
fn write_values(
    alsa: &mut dyn Alsa,
    card: u32,
    ctl: &Control,
    want: &[i64],
) -> (Result<(), String>, Result<Control, String>) {
    let wrote = alsa.cset(card, &ctl.id(), &values_text(want));
    (wrote, read_back(alsa, card, ctl))
}

/// The control as the card has it now (that control only, `cget`), or why it can't be read.
fn read_back(alsa: &mut dyn Alsa, card: u32, ctl: &Control) -> Result<Control, String> {
    parse_contents(&alsa.cget(card, &ctl.id())?)
        .into_iter()
        .find(|c| c.name == ctl.name)
        .ok_or_else(|| format!("'{}' is no longer listed", ctl.name))
}

/// A write `amixer` took whose read-back failed: not an unmade change, an unconfirmed one.
fn unverified(
    wrote: &Result<(), String>,
    after: &Result<Control, String>,
    what: &str,
) -> Option<String> {
    match (wrote, after) {
        (Ok(()), Err(why)) => Some(format!(
            "{what} was sent, but could not be verified: {why}."
        )),
        _ => None,
    }
}

/// Sets an endpoint's volume (0..100 %, clamped); with two channels they keep their ratio in dB, so the balance
/// stays (as on Windows, the loudest channel is the volume).
pub(crate) fn set_endpoint_volume(
    alsa: &mut dyn Alsa,
    flow: Flow,
    endpoint: Option<&str>,
    percent: i64,
) -> Result<(), String> {
    let (card, controls) = g6_controls(alsa)?;
    let (vol, _, shown) = endpoint_names(&controls, flow, endpoint)?;
    let ctl = find(&controls, &vol).ok_or_else(|| format!("ALSA shows no '{vol}' on the G6."))?;
    let target = ctl
        .raw_of_percent(percent)
        .ok_or_else(|| format!("ALSA gives '{vol}' no range."))?;
    let loud = ctl
        .loudest()
        .ok_or_else(|| format!("'{vol}' reads no value."))?;
    // keep each channel's distance below the loudest, in steps (the steps are even in dB)
    let want: Vec<i64> = ctl
        .values
        .iter()
        .map(|v| (target - (loud - v)).clamp(ctl.min, ctl.max))
        .collect();
    let (wrote, after) = write_values(alsa, card, ctl, &want);
    let percent = percent.clamp(0, 100);
    if let Some(e) = unverified(&wrote, &after, &format!("{percent}% for {shown}")) {
        return Err(e);
    }
    let after = after.ok();
    if after.as_ref().is_some_and(|a| a.values == want) {
        return Ok(());
    }
    Err(format!(
        "ALSA did not take {percent}% for {shown} ({}); it is {}.",
        why(wrote),
        after
            .and_then(|a| a.loudest().and_then(|v| a.percent_of(v)))
            .map_or_else(|| "unreadable".into(), |p| format!("{p}%"))
    ))
}

/// Sets one channel's volume (0 left, 1 right; 0..100 %, clamped).
pub(crate) fn set_endpoint_channel_volume(
    alsa: &mut dyn Alsa,
    flow: Flow,
    endpoint: Option<&str>,
    channel: u32,
    percent: i64,
) -> Result<(), String> {
    let (card, controls) = g6_controls(alsa)?;
    let (vol, _, shown) = endpoint_names(&controls, flow, endpoint)?;
    let ctl = find(&controls, &vol).ok_or_else(|| format!("ALSA shows no '{vol}' on the G6."))?;
    let ch = channel as usize;
    if ch >= ctl.values.len() {
        return Err(format!("ALSA shows no channel {channel} for {shown}."));
    }
    let mut want = ctl.values.clone();
    want[ch] = ctl
        .raw_of_percent(percent)
        .ok_or_else(|| format!("ALSA gives '{vol}' no range."))?;
    let (wrote, after) = write_values(alsa, card, ctl, &want);
    let percent = percent.clamp(0, 100);
    if let Some(e) = unverified(
        &wrote,
        &after,
        &format!("{percent}% for channel {channel} of {shown}"),
    ) {
        return Err(e);
    }
    let after = after.ok();
    if after.as_ref().is_some_and(|a| a.values == want) {
        return Ok(());
    }
    Err(format!(
        "ALSA did not take {percent}% for channel {channel} of {shown} ({}); it is {}.",
        why(wrote),
        after
            .and_then(|a| a.values.get(ch).and_then(|v| a.percent_of(*v)))
            .map_or_else(|| "unreadable".into(), |p| format!("{p}%"))
    ))
}

/// Writes a switch (on = sound passes) and reads it back.
fn set_switch(
    alsa: &mut dyn Alsa,
    card: u32,
    ctl: &Control,
    muted: bool,
    shown: &str,
) -> Result<(), String> {
    // a switch that read no value is written as one channel
    let want = vec![i64::from(!muted); ctl.values.len().max(1)];
    let one = if muted { "off" } else { "on" };
    let value = vec![one; want.len()].join(",");
    let wrote = alsa.cset(card, &ctl.id(), &value);
    let after = read_back(alsa, card, ctl);
    let what = if muted {
        "the mute of"
    } else {
        "the unmute of"
    };
    if let Some(e) = unverified(&wrote, &after, &format!("{what} {shown}")) {
        return Err(e);
    }
    if after.is_ok_and(|a| a.values == want) {
        return Ok(());
    }
    Err(format!(
        "ALSA did not {} {shown} ({}).",
        if muted { "mute" } else { "unmute" },
        why(wrote)
    ))
}

/// A playback endpoint's name and whether it is muted (its switch off).
pub(crate) fn playback_mute(
    alsa: &mut dyn Alsa,
    endpoint: Option<&str>,
) -> Result<(String, bool), String> {
    let (_, controls) = g6_controls(alsa)?;
    let (_, sw, shown) = endpoint_names(&controls, Flow::Playback, endpoint)?;
    let ctl = find(&controls, &sw).ok_or_else(|| format!("ALSA shows no '{sw}' on the G6."))?;
    match ctl.values.first() {
        Some(v) if ctl.values.iter().all(|x| x == v) => Ok((shown, *v == 0)),
        _ => Err(format!("'{sw}' reads no one value.")),
    }
}

/// Sets an endpoint's mute (its switch off).
pub(crate) fn set_endpoint_mute(
    alsa: &mut dyn Alsa,
    flow: Flow,
    endpoint: Option<&str>,
    muted: bool,
) -> Result<(), String> {
    let (card, controls) = g6_controls(alsa)?;
    let (_, sw, shown) = endpoint_names(&controls, flow, endpoint)?;
    let ctl = find(&controls, &sw).ok_or_else(|| format!("ALSA shows no '{sw}' on the G6."))?;
    set_switch(alsa, card, ctl, muted, &shown)
}

/// The monitoring part's base name for the label `strip` ('SPDIF In' -> 'S/PDIF In').
fn monitoring_base<'a>(controls: &'a [Control], strip: &str) -> Result<&'a str, String> {
    base_of(controls, strip, " Playback Volume")
        .ok_or_else(|| format!("The G6 has no monitoring part called {strip} on Linux."))
}

/// Sets a monitoring part's mute.
pub(crate) fn set_monitoring_mute(
    alsa: &mut dyn Alsa,
    strip: &str,
    muted: bool,
) -> Result<(), String> {
    let (card, controls) = g6_controls(alsa)?;
    let base = monitoring_base(&controls, strip)?;
    let name = format!("{base} Playback Switch");
    let ctl = find(&controls, &name).ok_or_else(|| format!("ALSA shows no '{name}' on the G6."))?;
    set_switch(
        alsa,
        card,
        ctl,
        muted,
        &format!("the monitoring of {strip}"),
    )
}

/// Sets a monitoring part's level in dB (`channel` `None`: every channel), clamped to its range and rounded to
/// its nearest step.
pub(crate) fn set_monitoring_level(
    alsa: &mut dyn Alsa,
    strip: &str,
    channel: Option<u32>,
    db: f64,
) -> Result<(), String> {
    let (card, controls) = g6_controls(alsa)?;
    let base = monitoring_base(&controls, strip)?;
    let name = format!("{base} Playback Volume");
    let ctl = find(&controls, &name).ok_or_else(|| format!("ALSA shows no '{name}' on the G6."))?;
    let raw = ctl
        .raw_of_db(db)
        .ok_or_else(|| format!("ALSA gives '{name}' no dB range; its level stays read only."))?;
    let mut want = ctl.values.clone();
    match channel {
        None => want.iter_mut().for_each(|v| *v = raw),
        Some(ch) => {
            *want.get_mut(ch as usize).ok_or_else(|| {
                format!("ALSA shows no channel {ch} for the monitoring of {strip}.")
            })? = raw
        }
    }
    let (wrote, after) = write_values(alsa, card, ctl, &want);
    if let Some(e) = unverified(
        &wrote,
        &after,
        &format!("{db} dB for the monitoring of {strip}"),
    ) {
        return Err(e);
    }
    let after = after.ok();
    if after.as_ref().is_some_and(|a| a.values == want) {
        return Ok(());
    }
    Err(format!(
        "ALSA did not take {db} dB for the monitoring of {strip} ({}); it is {}.",
        why(wrote),
        after
            .and_then(|a| a.loudest().and_then(|v| a.db_of(v)))
            .map_or_else(|| "unreadable".into(), |d| format!("{d:+.1} dB"))
    ))
}

#[cfg(test)]
#[path = "alsa_tests.rs"]
pub(crate) mod tests;
