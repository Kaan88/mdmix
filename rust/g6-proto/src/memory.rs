//! The settings SBC keeps for each output and writes back after switching to it: the SBX switches, the SBX master,
//! the equalizer curve and the EQ switch (never the SBX levels). The captures show the re-send after every switch
//! (`g6-sbc-mit-a`, "Output Speakers -> Headphones with EQ on"; `g6-sbc-mit-b`, block 6).
//!
//! A program that switches outputs reads these from the G6 before it switches, keeps them for the output it leaves,
//! and after the switch writes back what it kept for the output it goes to ([`restore`]). The text form
//! ([`Memory::to_text`]) lets it keep them between runs.

use crate::commands;
use crate::model::{ModeSwitch, Output, SbxControl};
use crate::numtext::{float_text, parse_float};
use crate::params;
use crate::status::DeviceStatus;
use crate::wire::{HidReport, ProtoError};

/// One output's settings; `None` is a value that could not be read, and is not written back.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct OutputSettings {
    /// In [`SbxControl::ALL`] order.
    pub sbx: [Option<bool>; 5],
    pub sbx_master: Option<bool>,
    pub eq: Option<bool>,
    pub eq_preamp_db: Option<f64>,
    pub eq_bands_db: [Option<f64>; 10],
}

impl OutputSettings {
    /// The settings in a status read.
    pub fn from_status(s: &DeviceStatus) -> OutputSettings {
        OutputSettings {
            sbx: SbxControl::ALL.map(|f| s.sbx_control(f).and_then(|e| e.enabled)),
            sbx_master: s.sbx_enabled,
            eq: s.eq_enabled,
            eq_preamp_db: s.eq_preamp_db.filter(|db| in_range(*db)),
            eq_bands_db: s
                .eq_bands_db
                .unwrap_or_default()
                .map(|db| db.filter(|db| in_range(*db))),
        }
    }

    /// `self` with every value `newer` knows taken from it: a read that missed some answers keeps the rest.
    pub fn merged(self, newer: OutputSettings) -> OutputSettings {
        fn pick<T: Copy>(old: Option<T>, new: Option<T>) -> Option<T> {
            new.or(old)
        }
        OutputSettings {
            sbx: std::array::from_fn(|i| pick(self.sbx[i], newer.sbx[i])),
            sbx_master: pick(self.sbx_master, newer.sbx_master),
            eq: pick(self.eq, newer.eq),
            eq_preamp_db: pick(self.eq_preamp_db, newer.eq_preamp_db),
            eq_bands_db: std::array::from_fn(|i| pick(self.eq_bands_db[i], newer.eq_bands_db[i])),
        }
    }

    fn is_empty(&self) -> bool {
        *self == OutputSettings::default()
    }
}

/// Whether a gain is one the EQ writes take ([`commands::eq_preamp`], [`commands::eq_band`]).
fn in_range(db: f64) -> bool {
    (params::EQ_GAIN_MIN_DB..=params::EQ_GAIN_MAX_DB).contains(&db)
}

/// What SBC writes after an output switch, in its order: the SBX switches (Surround, Crystalizer, Bass, Smart
/// Volume, Dialog+), the SBX master with its register read, the preamp and the ten bands, then the EQ switch twice.
///
/// The gains go through the EQ writes' range check, so a value out of range is refused, never sent.
pub fn restore(s: &OutputSettings) -> Result<Vec<HidReport>, ProtoError> {
    let mut out = Vec::new();
    for f in SbxControl::ALL {
        if let Some(on) = s.sbx[f.index()] {
            out.extend(commands::sbx_switch(f, on));
        }
    }
    if let Some(on) = s.sbx_master {
        out.extend(commands::mode_switch(ModeSwitch::Sbx, on));
    }
    if let Some(db) = s.eq_preamp_db {
        out.extend(commands::eq_preamp(db)?);
    }
    for (label, db) in params::EQ_BAND_LABELS.into_iter().zip(s.eq_bands_db) {
        if let Some(db) = db {
            out.extend(commands::eq_band(label, db)?);
        }
    }
    if let Some(on) = s.eq {
        for _ in 0..2 {
            out.extend(params::write_switch(params::EQ, on));
        }
    }
    Ok(out)
}

/// The settings kept for both outputs, and the output the last switch went to.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Memory {
    pub speakers: Option<OutputSettings>,
    pub headphones: Option<OutputSettings>,
    /// The target of the last switch made through this memory.
    pub last_target: Option<Output>,
}

impl Memory {
    pub fn get(&self, o: Output) -> Option<OutputSettings> {
        match o {
            Output::Speakers => self.speakers,
            Output::Headphones => self.headphones,
        }
    }

    pub fn clear(&mut self, o: Output) {
        match o {
            Output::Speakers => self.speakers = None,
            Output::Headphones => self.headphones = None,
        }
    }

    pub fn set(&mut self, o: Output, s: OutputSettings) {
        let slot = match o {
            Output::Speakers => &mut self.speakers,
            Output::Headphones => &mut self.headphones,
        };
        *slot = (!s.is_empty()).then_some(s);
    }

    /// The G6 was seen on `now`, by a read and not through a switch of this memory. When the last switch went to the
    /// other output, something else (the G6 itself at its headphone jack, SBC) has switched it since: the output left
    /// then may have been changed after its settings were kept, so they are stale and dropped. The G6's own values
    /// then stand when it goes back there. Without a last target (none yet, or a switch that was never confirmed)
    /// nothing is known to be stale. Returns whether the memory changed.
    pub fn found_on(&mut self, now: Output) -> bool {
        if self.last_target == Some(now) || *self == Memory::default() {
            return false;
        }
        if let Some(last) = self.last_target {
            self.clear(last);
        }
        self.last_target = Some(now);
        true
    }

    /// Keeps the settings of the output the status says is in use, and returns what is kept for `target`. `None`
    /// when the status doesn't say which output is in use, or when it already is `target` (nothing to put back).
    ///
    /// When the G6 is not on the output the last switch went to, something else switched it, and the output that was
    /// left then was never read: what is kept for it is stale and is dropped ([`Memory::found_on`]).
    pub fn switching(&mut self, before: &DeviceStatus, target: Output) -> Option<OutputSettings> {
        let Some(current) = before.output.as_deref().and_then(Output::from_name) else {
            // Nothing can be kept, but the switch still goes: the next one must know where it went. The output the last
            // switch went to was in use since its settings were kept, and those it has now weren't read: stale.
            if let Some(last) = self.last_target {
                self.clear(last);
            }
            self.last_target = Some(target);
            return None;
        };
        self.found_on(current);
        self.last_target = Some(target);
        let kept = self.get(current).unwrap_or_default();
        self.set(current, kept.merged(OutputSettings::from_status(before)));
        if current == target {
            return None;
        }
        self.get(target)
    }

    /// `last <Output>`, then one line per output: `<Output> sbx=1,0,-,0,0 master=1 eq=0 preamp=0.0 bands=0.0,...`,
    /// `-` for unknown.
    pub fn to_text(&self) -> String {
        let flag = |v: Option<bool>| v.map_or("-", |b| if b { "1" } else { "0" }).to_string();
        let num = |v: Option<f64>| v.map_or_else(|| "-".to_string(), float_text);
        let mut text = String::new();
        if let Some(o) = self.last_target {
            text += &format!("last {}\n", o.name());
        }
        for o in Output::BOTH {
            let Some(s) = self.get(o) else { continue };
            text += &format!(
                "{} sbx={} master={} eq={} preamp={} bands={}\n",
                o.name(),
                s.sbx.map(flag).join(","),
                flag(s.sbx_master),
                flag(s.eq),
                num(s.eq_preamp_db),
                s.eq_bands_db.map(num).join(","),
            );
        }
        text
    }

    /// Reads [`Memory::to_text`]. A line that doesn't read is skipped, so a damaged file loses only that output.
    pub fn from_text(text: &str) -> Memory {
        let mut m = Memory::default();
        for line in text.lines() {
            if let Some(o) = line
                .strip_prefix("last ")
                .and_then(|o| Output::from_name(o.trim()))
            {
                m.last_target = Some(o);
            } else if let Some((o, s)) = parse_line(line) {
                m.set(o, s);
            }
        }
        m
    }
}

fn parse_line(line: &str) -> Option<(Output, OutputSettings)> {
    let mut words = line.split_whitespace();
    let output = Output::from_name(words.next()?)?;
    let flag = |w: &str| -> Option<Option<bool>> {
        match w {
            "1" => Some(Some(true)),
            "0" => Some(Some(false)),
            "-" => Some(None),
            _ => None,
        }
    };
    let num = |w: &str| -> Option<Option<f64>> {
        if w == "-" {
            Some(None)
        } else {
            parse_float(w).filter(|x| in_range(*x)).map(Some)
        }
    };
    let mut s = OutputSettings::default();
    for w in words {
        let (key, value) = w.split_once('=')?;
        match key {
            "sbx" => {
                let v: Vec<_> = value.split(',').map(flag).collect::<Option<_>>()?;
                s.sbx = v.try_into().ok()?;
            }
            "master" => s.sbx_master = flag(value)?,
            "eq" => s.eq = flag(value)?,
            "preamp" => s.eq_preamp_db = num(value)?,
            "bands" => {
                let v: Vec<_> = value.split(',').map(num).collect::<Option<_>>()?;
                s.eq_bands_db = v.try_into().ok()?;
            }
            _ => return None,
        }
    }
    Some((output, s))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::trimmed_hex;

    fn hexes(r: &[HidReport]) -> Vec<String> {
        r.iter().map(trimmed_hex).collect()
    }

    /// Hex with whole trailing zero bytes removed, as `trimmed_hex` gives it.
    fn trim(h: String) -> String {
        let mut h = h;
        while h.ends_with("00") {
            h.truncate(h.len() - 2);
        }
        h
    }

    /// The parameter writes of a capture listing, as (bank and id, value) pairs, each with its commit.
    fn params_of(list: &[(&str, &str)]) -> Vec<String> {
        list.iter()
            .flat_map(|(id, v)| {
                [
                    trim(format!("5a120701{id}{v}")),
                    trim(format!("5a110301{id}")),
                ]
            })
            .collect()
    }

    #[test]
    fn restore_matches_mit_b_headphones_to_speakers() {
        // g6-sbc-mit-b, block 6, 1796635369.863: after "5a 2c 05 00 02" and "5a 2c 01 01" SBC writes 96 00 = 1.0
        // (twice there; once here), 96 07 18 04 02 = 0.0, SBX master off, the Hip Hop curve, 96 09 = 0.0 twice.
        let s = OutputSettings {
            sbx: [
                Some(true),
                Some(false),
                Some(false),
                Some(false),
                Some(false),
            ],
            sbx_master: Some(false),
            eq: Some(false),
            eq_preamp_db: Some(0.0),
            eq_bands_db: [0.0, 0.0, 2.0, 2.5, 1.5, 2.5, 0.0, -2.5, -1.0, -1.5].map(Some),
        };
        let mut want = params_of(&[
            ("9600", "0000803f"),
            ("9607", "00000000"),
            ("9618", "00000000"),
            ("9604", "00000000"),
            ("9602", "00000000"),
        ]);
        want.extend(["5a26050701".to_string(), "5a260308ffff".to_string()]);
        want.extend(params_of(&[
            ("960a", "00000000"),
            ("960b", "00000000"),
            ("960c", "00000000"),
            ("960d", "00000040"),
            ("960e", "00002040"),
            ("960f", "0000c03f"),
            ("9610", "00002040"),
            ("9611", "00000000"),
            ("9612", "000020c0"),
            ("9613", "000080bf"),
            ("9614", "0000c0bf"),
            ("9609", "00000000"),
            ("9609", "00000000"),
        ]));
        assert_eq!(hexes(&restore(&s).unwrap()), want);
    }

    #[test]
    fn restore_matches_mit_a_speakers_to_headphones() {
        // g6-sbc-mit-a, 1796634798.359: SBC first writes 96 00 and 96 07 = 0.0, then the stored switches (00 07
        // on, 18 04 02 off), SBX master on, a flat curve and 96 09 = 1.0 twice. The two leading zero writes are
        // not restored state and are not sent here.
        let s = OutputSettings {
            sbx: [
                Some(true),
                Some(true),
                Some(false),
                Some(false),
                Some(false),
            ],
            sbx_master: Some(true),
            eq: Some(true),
            eq_preamp_db: Some(0.0),
            eq_bands_db: [Some(0.0); 10],
        };
        let mut want = params_of(&[
            ("9600", "0000803f"),
            ("9607", "0000803f"),
            ("9618", "00000000"),
            ("9604", "00000000"),
            ("9602", "00000000"),
        ]);
        want.extend(["5a260507010001".to_string(), "5a260308ffff".to_string()]);
        let flat: Vec<String> = (0x0a..=0x14).map(|id| format!("96{id:02x}")).collect();
        let flat: Vec<(&str, &str)> = flat.iter().map(|id| (id.as_str(), "00000000")).collect();
        want.extend(params_of(&flat));
        want.extend(params_of(&[("9609", "0000803f"), ("9609", "0000803f")]));
        assert_eq!(hexes(&restore(&s).unwrap()), want);
    }

    #[test]
    fn unknown_values_are_not_written() {
        assert!(restore(&OutputSettings::default()).unwrap().is_empty());
        let s = OutputSettings {
            eq: Some(true),
            ..OutputSettings::default()
        };
        assert_eq!(restore(&s).unwrap().len(), 4);
    }

    #[test]
    fn switching_keeps_the_output_left_and_gives_the_one_entered() {
        let mut m = Memory::default();
        let mut before = DeviceStatus {
            output: Some("Speakers".into()),
            eq_enabled: Some(true),
            ..DeviceStatus::default()
        };
        // nothing kept for Headphones yet
        assert_eq!(m.switching(&before, Output::Headphones), None);
        assert_eq!(m.speakers.unwrap().eq, Some(true));
        before.output = Some("Headphones".into());
        before.eq_enabled = Some(false);
        let back = m.switching(&before, Output::Speakers).unwrap();
        assert_eq!(back.eq, Some(true));
        assert_eq!(m.headphones.unwrap().eq, Some(false));
        // to the output in use: nothing to put back
        assert_eq!(m.switching(&before, Output::Headphones), None);
    }

    #[test]
    fn a_read_without_the_output_still_records_the_target() {
        let mut m = Memory::default();
        assert_eq!(
            m.switching(&DeviceStatus::default(), Output::Headphones),
            None
        );
        assert_eq!(m.last_target, Some(Output::Headphones));
    }

    #[test]
    fn a_partial_read_keeps_what_it_missed() {
        let mut m = Memory::default();
        let full = DeviceStatus {
            output: Some("Speakers".into()),
            eq_enabled: Some(true),
            sbx_enabled: Some(true),
            ..DeviceStatus::default()
        };
        m.switching(&full, Output::Speakers);
        // the next read lost the SBX master answer
        let partial = DeviceStatus {
            sbx_enabled: None,
            eq_enabled: Some(false),
            ..full
        };
        m.switching(&partial, Output::Speakers);
        let s = m.speakers.unwrap();
        assert_eq!((s.eq, s.sbx_master), (Some(false), Some(true)));
    }

    #[test]
    fn a_switch_made_elsewhere_drops_what_was_kept_for_the_output_left() {
        let mut m = Memory::default();
        let on = |o: &str, eq| DeviceStatus {
            output: Some(o.into()),
            eq_enabled: Some(eq),
            ..DeviceStatus::default()
        };
        m.switching(&on("Speakers", true), Output::Headphones);
        m.switching(&on("Headphones", false), Output::Speakers);
        assert_eq!(m.last_target, Some(Output::Speakers));
        // SBC switched back to Headphones without us: Speakers was left unread, its entry is stale
        assert_eq!(m.switching(&on("Headphones", true), Output::Speakers), None);
        assert_eq!(m.speakers, None);
        assert_eq!(m.headphones.unwrap().eq, Some(true));
        let round = Memory::from_text(&m.to_text());
        assert_eq!(round, m);
    }

    #[test]
    fn out_of_range_gains_are_refused() {
        let s = OutputSettings {
            eq_bands_db: [Some(30.0); 10],
            ..OutputSettings::default()
        };
        assert!(restore(&s).is_err());
        let read = DeviceStatus {
            eq_preamp_db: Some(-99.0),
            eq_bands_db: Some([Some(2.0); 10]),
            ..DeviceStatus::default()
        };
        let kept = OutputSettings::from_status(&read);
        assert_eq!(kept.eq_preamp_db, None);
        assert_eq!(kept.eq_bands_db, [Some(2.0); 10]);
        // a gain the EQ would refuse drops the whole line
        let ok = "Speakers sbx=-,-,-,-,- master=- eq=1 preamp=-1.5 bands=-,-,-,-,-,-,-,-,-,-";
        assert!(Memory::from_text(ok).speakers.is_some());
        let bad = ok.replace("preamp=-1.5", "preamp=-40.0");
        assert_eq!(Memory::from_text(&bad).speakers, None);
    }

    #[test]
    fn text_round_trip() {
        let mut m = Memory::default();
        m.set(
            Output::Headphones,
            OutputSettings {
                sbx: [Some(true), None, Some(false), Some(false), Some(true)],
                sbx_master: Some(true),
                eq: None,
                eq_preamp_db: Some(-1.5),
                eq_bands_db: [Some(2.5); 10],
            },
        );
        let text = m.to_text();
        assert!(text.starts_with("Headphones sbx=1,-,0,0,1 master=1 eq=- preamp=-1.5 bands=2.5,"));
        assert_eq!(Memory::from_text(&text), m);
        assert_eq!(
            Memory::from_text("Speakers sbx=1\nnonsense\n"),
            Memory::default()
        );
    }

    /// The read before a switch that leaves the output out keeps nothing, so what is kept for the output in use is from
    /// before it was used.
    #[test]
    fn a_switch_from_an_unknown_output_drops_what_is_stale() {
        let on = |o: Option<&str>, eq: bool| DeviceStatus {
            output: o.map(Into::into),
            eq_enabled: Some(eq),
            ..DeviceStatus::default()
        };
        let mut m = Memory::default();
        m.switching(&on(Some("Speakers"), true), Output::Headphones);
        m.switching(&on(Some("Headphones"), false), Output::Speakers);
        // Speakers changed meanwhile; the read before the next switch doesn't say which output it is
        assert_eq!(m.switching(&on(None, false), Output::Headphones), None);
        assert_eq!(m.last_target, Some(Output::Headphones));
        assert_eq!(
            m.switching(&on(Some("Headphones"), false), Output::Speakers),
            None,
            "no old settings are written back"
        );
    }

    /// The G6 switching by itself at its headphone jack, there and back, seen each time: neither output keeps
    /// settings from before it was in use again, and a switch through the memory is told apart from that.
    #[test]
    fn an_output_left_outside_the_memory_is_dropped_when_it_is_seen() {
        let on = |o: &str, eq: bool| DeviceStatus {
            output: Some(o.into()),
            eq_enabled: Some(eq),
            ..DeviceStatus::default()
        };
        let mut m = Memory::default();
        // nothing kept: nothing to say
        assert!(!m.found_on(Output::Speakers));
        assert_eq!(m, Memory::default());
        m.switching(&on("Speakers", true), Output::Headphones);
        // seen where the switch went: the settings of the output left stay
        let kept = m;
        assert!(!m.found_on(Output::Headphones));
        assert_eq!(m, kept);
        // unplugged: Speakers are in use again and keep what was kept for them until they are left
        assert!(m.found_on(Output::Speakers));
        assert_eq!(m.last_target, Some(Output::Speakers));
        assert!(m.headphones.is_none());
        assert_eq!(m.speakers.and_then(|s| s.eq), Some(true));
        // plugged in again: Speakers may have been changed meanwhile, so nothing is written back to them
        assert!(m.found_on(Output::Headphones));
        assert!(m.speakers.is_none());
        assert!(
            m.switching(&on("Headphones", false), Output::Speakers)
                .is_none()
        );
        // a switch that was never confirmed (no last target) and is seen late keeps the output it left
        m.last_target = None;
        assert!(m.found_on(Output::Speakers));
        assert_eq!(m.headphones.and_then(|s| s.eq), Some(false));
    }
}
