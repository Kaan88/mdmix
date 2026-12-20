//! Tests of `mac_logic` on a fake Core Audio: a G6 shaped as the real one reads on macOS (two channels each way,
//! the four inputs as data sources, 44.1/48 kHz at 24 and 32 bit, each also as a hog-mode format).

use super::*;
use crate::settings::DefaultRole;

const G6: DeviceId = 86;
const MAC: DeviceId = 74;

#[derive(Clone)]
struct Side {
    volume: Vec<f32>,
    mute: bool,
    format: Asbd,
}

struct Fake {
    devices: Vec<(DeviceId, &'static str)>,
    default: [DeviceId; 2],
    out: Side,
    inp: Side,
    sources: Vec<(u32, String)>,
    source: u32,
    formats: Vec<Asbd>,
    /// Writes are answered Ok but change nothing (a refused write that reports success).
    deaf: bool,
    /// Writes fail with this error and change nothing.
    fail: Option<&'static str>,
    /// A channel element whose volume writes change nothing.
    stuck: Option<u32>,
    /// A channel element whose volume can't be read once anything was written.
    blind_after_write: Option<u32>,
    /// `set_default_device` fails with this error and changes nothing.
    fail_default: Option<&'static str>,
    /// Data source writes after the first are refused.
    source_once: bool,
    /// A successful `set_default_device` also moves the selected source here (another app racing).
    default_moves_source: Option<u32>,
    /// Channel elements with no volume control.
    uncontrolled: Vec<u32>,
    /// A main (element 0) volume control and its value.
    main: Option<f32>,
    /// The selected source can't be read until a source is written.
    source_unread: bool,
    /// The default device can't be read once a default was set.
    default_unread: bool,
    defaults_set: usize,
    /// The default device reads as None after this many reads.
    default_reads_left: Option<usize>,
    writes: usize,
}

fn pcm(rate: f64, bits: u32, bytes: u32, hog: bool) -> Asbd {
    Asbd {
        rate,
        pcm: true,
        flags: 0xc | if hog { FLAG_NON_MIXABLE } else { 0 },
        bytes_per_frame: 2 * bytes,
        channels: 2,
        bits,
    }
}

fn offered() -> Vec<Asbd> {
    let mut v = Vec::new();
    for hog in [false, true] {
        for (bits, bytes) in [(32, 4), (24, 3)] {
            for rate in [48_000.0, 44_100.0] {
                v.push(pcm(rate, bits, bytes, hog));
            }
        }
    }
    v
}

impl Fake {
    fn new() -> Fake {
        let side = |v: f32| Side {
            volume: vec![v, v],
            mute: false,
            format: pcm(48_000.0, 24, 3, false),
        };
        Fake {
            devices: vec![
                (81, "MacBook Air Microphone"),
                (G6, "Sound BlasterX G6"),
                (MAC, "MacBook Air Speakers"),
            ],
            default: [MAC, 81],
            out: side(1.0),
            inp: side(0.5),
            sources: ["Line In", "External Mic", "S/PDIF In", "What U Hear"]
                .iter()
                .enumerate()
                .map(|(i, n)| (i as u32 + 1, n.to_string()))
                .collect(),
            source: 1,
            formats: offered(),
            deaf: false,
            fail: None,
            stuck: None,
            blind_after_write: None,
            fail_default: None,
            source_once: false,
            default_moves_source: None,
            source_unread: false,
            default_unread: false,
            defaults_set: 0,
            default_reads_left: None,
            uncontrolled: Vec::new(),
            main: None,
            writes: 0,
        }
    }

    fn side(&mut self, flow: Flow) -> &mut Side {
        match flow {
            Flow::Playback => &mut self.out,
            Flow::Recording => &mut self.inp,
        }
    }

    /// Whether a write goes through, counting it.
    fn write(&mut self) -> Result<bool, String> {
        self.writes += 1;
        match self.fail {
            Some(e) => Err(e.into()),
            None => Ok(!self.deaf),
        }
    }
}

fn idx(flow: Flow) -> usize {
    match flow {
        Flow::Playback => 0,
        Flow::Recording => 1,
    }
}

impl Hal for Fake {
    fn devices(&mut self) -> Result<Vec<DeviceId>, String> {
        Ok(self.devices.iter().map(|(d, _)| *d).collect())
    }
    fn name(&mut self, dev: DeviceId) -> Option<String> {
        self.devices
            .iter()
            .find(|(d, _)| *d == dev)
            .map(|(_, n)| n.to_string())
    }
    fn default_device(&mut self, flow: Flow) -> Option<DeviceId> {
        if let Some(n) = &mut self.default_reads_left {
            if *n == 0 {
                return None;
            }
            *n -= 1;
        }
        if self.default_unread && self.defaults_set > 0 {
            return None;
        }
        Some(self.default[idx(flow)])
    }
    fn set_default_device(&mut self, flow: Flow, dev: DeviceId) -> Result<(), String> {
        if let Some(e) = self.fail_default {
            self.writes += 1;
            return Err(e.into());
        }
        if self.write()? {
            self.defaults_set += 1;
            self.default[idx(flow)] = dev;
            if let Some(s) = self.default_moves_source {
                self.source = s;
            }
        }
        Ok(())
    }
    fn channels(&mut self, dev: DeviceId, flow: Flow) -> u32 {
        if dev == G6 {
            self.side(flow).volume.len() as u32
        } else {
            0
        }
    }
    fn has_volume(&mut self, dev: DeviceId, flow: Flow, element: u32) -> bool {
        // The G6 has channel volumes only, no main one.
        dev == G6
            && if element == 0 {
                self.main.is_some()
            } else {
                element as usize <= self.side(flow).volume.len()
                    && !self.uncontrolled.contains(&element)
            }
    }
    fn volume(&mut self, dev: DeviceId, flow: Flow, element: u32) -> Option<f32> {
        // The G6 has channel volumes only, no main one.
        if self.writes > 0 && self.blind_after_write == Some(element) {
            return None;
        }
        if element == 0 && dev == G6 {
            return self.main;
        }
        let el = usize::try_from(element).ok()?.checked_sub(1)?;
        (dev == G6)
            .then(|| self.side(flow).volume.get(el).copied())
            .flatten()
    }
    fn volume_db(&mut self, dev: DeviceId, flow: Flow, element: u32) -> Option<f32> {
        // -64 dB at 0, 0 dB at 1, as the G6's output range is.
        self.volume(dev, flow, element).map(|v| (v - 1.0) * 64.0)
    }
    fn set_volume(
        &mut self,
        dev: DeviceId,
        flow: Flow,
        element: u32,
        v: f32,
    ) -> Result<(), String> {
        assert_eq!(dev, G6);
        if self.write()? && self.stuck != Some(element) {
            self.side(flow).volume[element as usize - 1] = v;
        }
        Ok(())
    }
    fn mute(&mut self, dev: DeviceId, flow: Flow, element: u32) -> Option<bool> {
        (dev == G6 && element == 0).then(|| self.side(flow).mute)
    }
    fn set_mute(&mut self, dev: DeviceId, flow: Flow, element: u32, m: bool) -> Result<(), String> {
        assert_eq!((dev, element), (G6, 0));
        if self.write()? {
            self.side(flow).mute = m;
        }
        Ok(())
    }
    fn data_sources(&mut self, dev: DeviceId, flow: Flow) -> Vec<(u32, String)> {
        if dev == G6 && flow == Flow::Recording {
            self.sources.clone()
        } else {
            Vec::new()
        }
    }
    fn data_source(&mut self, dev: DeviceId, flow: Flow) -> Option<u32> {
        (dev == G6 && flow == Flow::Recording && !self.source_unread).then_some(self.source)
    }
    fn set_data_source(&mut self, dev: DeviceId, flow: Flow, id: u32) -> Result<(), String> {
        assert_eq!((dev, flow), (G6, Flow::Recording));
        if self.source_once && self.writes > 0 {
            self.writes += 1;
            return Err("Core Audio error 'busy'".into());
        }
        if self.write()? {
            self.source_unread = false;
            self.source = id;
        }
        Ok(())
    }
    fn formats(&mut self, dev: DeviceId, _: Flow) -> Vec<Asbd> {
        if dev == G6 {
            self.formats.clone()
        } else {
            Vec::new()
        }
    }
    fn format(&mut self, dev: DeviceId, flow: Flow) -> Option<Asbd> {
        (dev == G6).then(|| self.side(flow).format)
    }
    fn set_format(&mut self, dev: DeviceId, flow: Flow, f: &Asbd) -> Result<(), String> {
        assert_eq!(dev, G6);
        assert!(
            self.formats.contains(f),
            "only an offered format is written"
        );
        if self.write()? {
            // one clock: both directions move
            let rate = f.rate;
            self.side(flow).format = *f;
            let other = match flow {
                Flow::Playback => Flow::Recording,
                Flow::Recording => Flow::Playback,
            };
            self.side(other).format.rate = rate;
        }
        Ok(())
    }
}

fn mixer(f: &mut Fake) -> Mixer {
    read_mixer(f).expect("the fake has a G6")
}

#[test]
fn the_mixer_has_speakers_and_the_selected_input_under_windows_names() {
    let mut f = Fake::new();
    f.default = [G6, 81];
    f.source = 3; // S/PDIF In
    let m = mixer(&mut f);
    assert_eq!(m.playback.len(), 1);
    let (name, e) = &m.playback[0];
    assert_eq!(name, "Speakers");
    assert_eq!(
        (e.level_percent, e.level_db, e.muted, e.default),
        (100, 0.0, false, true)
    );
    assert_eq!(m.recording.len(), 1);
    let (name, e) = &m.recording[0];
    assert_eq!(name, "SPDIF In");
    assert_eq!((e.level_percent, e.level_db, e.default), (50, -32.0, false));
    assert!(m.monitoring.is_empty());
    assert_eq!(m.speaker_layout, None);
}

#[test]
fn no_g6_no_mixer_and_writes_say_so() {
    let mut f = Fake::new();
    f.devices.retain(|(d, _)| *d != G6);
    assert_eq!(read_mixer(&mut f), None);
    assert_eq!(read_settings(&mut f), OsSettings::default());
    let e = set_endpoint_volume(&mut f, Flow::Playback, None, 40).unwrap_err();
    assert!(e.contains("not among macOS's audio devices"), "{e}");
    assert_eq!(f.writes, 0);
}

#[test]
fn the_volume_keeps_the_balance_and_is_read_back() {
    let mut f = Fake::new();
    f.out.volume = vec![0.8, 0.4];
    set_endpoint_volume(&mut f, Flow::Playback, Some("Speakers"), 50).unwrap();
    assert_eq!(f.out.volume, vec![0.5, 0.25]);
    // clamped like the Windows slider
    set_endpoint_volume(&mut f, Flow::Playback, None, 250).unwrap();
    assert_eq!(f.out.volume, vec![1.0, 0.5]);
    // from silence both sides get the level
    f.out.volume = vec![0.0, 0.0];
    set_endpoint_volume(&mut f, Flow::Playback, None, 30).unwrap();
    assert_eq!(f.out.volume, vec![0.3, 0.3]);
}

#[test]
fn a_write_that_did_not_take_is_an_error_naming_what_is_there() {
    let mut f = Fake::new();
    f.deaf = true;
    let e = set_endpoint_volume(&mut f, Flow::Playback, None, 40).unwrap_err();
    assert_eq!(
        e,
        "macOS did not take 40% for the G6's output (the value did not change); it is 100%."
    );
    f.deaf = false;
    f.fail = Some("Core Audio error 'nope'");
    let e = set_endpoint_mute(&mut f, Flow::Playback, None, true).unwrap_err();
    assert_eq!(
        e,
        "macOS did not mute the G6's output (Core Audio error 'nope')."
    );
    // a failing call whose value is there anyway counts as done
    f.fail = Some("Core Audio error 'nope'");
    set_endpoint_mute(&mut f, Flow::Playback, None, false).unwrap();
}

#[test]
fn only_the_selected_input_takes_a_volume() {
    let mut f = Fake::new();
    set_endpoint_volume(&mut f, Flow::Recording, Some("Line In"), 70).unwrap();
    assert_eq!(f.inp.volume, vec![0.7, 0.7]);
    let e = set_endpoint_volume(&mut f, Flow::Recording, Some("External Mic"), 20).unwrap_err();
    assert_eq!(
        e,
        "macOS sets the volume of the G6's selected input only, which is Line In, not External Mic."
    );
    let e = set_endpoint_mute(&mut f, Flow::Recording, Some("Microphone"), true).unwrap_err();
    assert_eq!(e, "The G6 has no input called Microphone on macOS.");
    let e = set_endpoint_volume(&mut f, Flow::Playback, Some("Headphones"), 20).unwrap_err();
    assert_eq!(e, "The G6 has no output called Headphones on macOS.");
    assert_eq!(f.writes, 2, "one write per channel, none for the refusals");
    // 'SPDIF In' is macOS's 'S/PDIF In'
    f.source = 3;
    set_endpoint_mute(&mut f, Flow::Recording, Some("SPDIF In"), true).unwrap();
    assert!(f.inp.mute);
}

#[test]
fn one_channel() {
    let mut f = Fake::new();
    set_endpoint_channel_volume(&mut f, Flow::Playback, None, 1, 20).unwrap();
    assert_eq!(f.out.volume, vec![1.0, 0.2]);
    let e = set_endpoint_channel_volume(&mut f, Flow::Playback, None, 2, 20).unwrap_err();
    assert_eq!(e, "macOS shows no volume for channel 2 of the G6's output.");
}

#[test]
fn balance_keeps_the_louder_side_and_is_read_back() {
    let mut f = Fake::new();
    f.out.volume = vec![0.6, 0.6];
    set_balance(&mut f, Flow::Playback, None, 50).unwrap();
    assert_eq!(f.out.volume, vec![0.3, 0.6]);
    set_balance(&mut f, Flow::Playback, None, -100).unwrap();
    assert_eq!(f.out.volume, vec![0.6, 0.0]);
    f.out.volume = vec![0.0, 0.0];
    let e = set_balance(&mut f, Flow::Playback, None, 10).unwrap_err();
    assert!(e.contains("volume is 0"), "{e}");
    f.out.volume = vec![0.6, 0.6];
    f.deaf = true;
    let e = set_balance(&mut f, Flow::Playback, None, 20).unwrap_err();
    assert_eq!(
        e,
        "macOS did not take the balance +20 for the G6's output (the value did not change); it is +0."
    );
}

#[test]
fn the_default_device_and_the_input_it_records_from() {
    let mut f = Fake::new();
    set_default_endpoint(&mut f, "Speakers", DefaultRole::Device).unwrap();
    assert_eq!(f.default, [G6, 81]);
    set_default_endpoint(&mut f, "External Mic", DefaultRole::Device).unwrap();
    assert_eq!((f.default, f.source), ([G6, G6], 2));
    // already so: nothing is written
    let before = f.writes;
    set_default_endpoint_of(
        &mut f,
        Flow::Recording,
        Some("External Mic"),
        DefaultRole::Device,
    )
    .unwrap();
    assert_eq!(f.writes, before);
    // macOS has one role: Both (the CLI's default) is it, Communication alone is refused
    set_default_endpoint(&mut f, "Speakers", DefaultRole::Both).unwrap();
    assert_eq!(
        set_default_endpoint(&mut f, "Speakers", DefaultRole::Communication).unwrap_err(),
        NO_COMMUNICATION_ROLE
    );
    assert_eq!(f.writes, before);
    // a source that did not take leaves the default input alone
    f.default = [G6, 81];
    f.deaf = true;
    let e = set_default_endpoint(&mut f, "What U Hear", DefaultRole::Device).unwrap_err();
    assert_eq!(
        e,
        "macOS did not select the G6's What U Hear (the value did not change); the default input was left alone."
    );
    assert_eq!((f.default, f.source), ([G6, 81], 2));
    assert_eq!(f.writes, before + 1);
    // the source took, the default device did not
    f.deaf = false;
    f.fail = None;
    f.source = 4;
    f.deaf = true;
    let e = set_default_endpoint(&mut f, "What U Hear", DefaultRole::Device).unwrap_err();
    assert_eq!(
        e,
        "macOS did not make the G6's What U Hear the default input (the value did not change)."
    );
}

#[test]
fn an_unreadable_default_after_a_successful_set_keeps_the_new_source() {
    let mut f = Fake::new();
    f.default_unread = true;
    let e = set_default_endpoint(&mut f, "What U Hear", DefaultRole::Device).unwrap_err();
    assert_eq!(
        e,
        "macOS accepted the G6 as the default input, but the default could not be read back. The G6's selected input is What U Hear."
    );
    assert_eq!((f.default, f.source), ([MAC, G6], 4));
}

#[test]
fn an_unreadable_default_rechecks_the_selected_input() {
    let mut f = Fake::new();
    f.default_unread = true;
    f.default_moves_source = Some(2);
    let e = set_default_endpoint(&mut f, "What U Hear", DefaultRole::Device).unwrap_err();
    assert_eq!(
        e,
        "macOS accepted the G6 as the default input, but the default could not be read back. The G6's selected input is now External Mic, not What U Hear."
    );
    assert_eq!(f.source, 2);
}

#[test]
fn an_already_default_g6_whose_default_cannot_be_reread_is_not_said_to_be_set() {
    let mut f = Fake::new();
    f.default = [MAC, G6];
    f.default_reads_left = Some(1);
    let e = set_default_endpoint(&mut f, "What U Hear", DefaultRole::Device).unwrap_err();
    assert_eq!(
        e,
        "The G6 was already the default input, but the default could not be read back. The G6's selected input is What U Hear."
    );
    assert_eq!(f.defaults_set, 0);
}

#[test]
fn a_failed_default_input_puts_the_old_source_back() {
    let mut f = Fake::new();
    f.fail_default = Some("Core Audio error 'nope'");
    let e = set_default_endpoint(&mut f, "What U Hear", DefaultRole::Device).unwrap_err();
    assert_eq!(
        e,
        "macOS did not make the G6's What U Hear the default input (Core Audio error 'nope'). The G6's selected input was put back to Line In."
    );
    assert_eq!((f.default, f.source), ([MAC, 81], 1));
}

#[test]
fn a_source_that_can_not_be_put_back_is_named() {
    let mut f = Fake::new();
    f.fail_default = Some("Core Audio error 'nope'");
    f.source_once = true;
    let e = set_default_endpoint(&mut f, "SPDIF In", DefaultRole::Device).unwrap_err();
    assert_eq!(
        e,
        "macOS did not make the G6's SPDIF In the default input (Core Audio error 'nope'). The G6's selected input is now SPDIF In, not Line In: it could not be put back (Core Audio error 'busy')."
    );
    assert_eq!(f.source, 3);
}

#[test]
fn a_default_that_took_with_a_moved_source_says_so() {
    let mut f = Fake::new();
    f.default_moves_source = Some(1);
    let e = set_default_endpoint(&mut f, "What U Hear", DefaultRole::Device).unwrap_err();
    assert_eq!(
        e,
        "The G6 is now the default input, but it records from Line In, not What U Hear."
    );
    assert_eq!(f.default, [MAC, G6]);
}

#[test]
fn an_unknown_old_source_is_not_put_back() {
    let mut f = Fake::new();
    f.source_unread = true;
    f.fail_default = Some("Core Audio error 'nope'");
    let e = set_default_endpoint(&mut f, "External Mic", DefaultRole::Device).unwrap_err();
    assert_eq!(
        e,
        "macOS did not make the G6's External Mic the default input (Core Audio error 'nope'). The G6's selected input was changed to External Mic; the input selected before is unknown, so it was not put back."
    );
    assert_eq!(f.source, 2);
}

#[test]
fn a_channel_left_behind_fails_the_volume() {
    let mut f = Fake::new();
    f.out.volume = vec![1.0, 0.5];
    f.stuck = Some(2);
    let e = set_endpoint_volume(&mut f, Flow::Playback, None, 50).unwrap_err();
    assert_eq!(
        e,
        "macOS did not take 50% for the G6's output (the value did not change); it is 50%."
    );
    assert_eq!(f.out.volume, vec![0.5, 0.5]);
}

#[test]
fn a_channel_that_can_not_be_read_back_fails_the_volume() {
    // Left takes the write, Right can't be read afterwards: only Left reading back is not success.
    let mut f = Fake::new();
    f.blind_after_write = Some(2);
    let e = set_endpoint_volume(&mut f, Flow::Playback, None, 50).unwrap_err();
    assert!(
        e.starts_with("macOS did not take 50% for the G6's output"),
        "{e}"
    );
    assert!(e.ends_with("it is unreadable."), "{e}");
}

#[test]
fn a_partly_readable_device_has_no_levels() {
    let mut f = Fake::new();
    f.blind_after_write = Some(2);
    f.writes = 1;
    assert_eq!(levels(&mut f, G6, Flow::Playback), Vec::new());
    let e = set_endpoint_volume(&mut f, Flow::Playback, None, 50).unwrap_err();
    assert_eq!(e, "macOS shows no volume for the G6's output.");
    assert_eq!(f.writes, 1, "nothing is written");
    f.blind_after_write = None;
    assert_eq!(levels(&mut f, G6, Flow::Playback), vec![(1, 1.0), (2, 1.0)]);
}

#[test]
fn with_two_g6s_the_first_is_used() {
    let mut f = Fake::new();
    f.devices.push((99, "Sound BlasterX G6"));
    assert_eq!(g6_all(&mut f), Ok(vec![G6, 99]));
    assert_eq!(g6(&mut f), Ok(G6));
}

#[test]
fn levels_count_only_elements_with_a_control() {
    let mut f = Fake::new();
    f.out.volume = vec![1.0, 0.4];
    // channel 1 has no control: skipped, not unreadable
    f.uncontrolled = vec![1];
    assert_eq!(levels(&mut f, G6, Flow::Playback), vec![(2, 0.4)]);
    // no channel control: the main one
    f.uncontrolled = vec![1, 2];
    f.main = Some(0.7);
    assert_eq!(levels(&mut f, G6, Flow::Playback), vec![(0, 0.7)]);
    // a control that does not read: unreadable
    f.uncontrolled = vec![];
    f.blind_after_write = Some(2);
    f.writes = 1;
    assert_eq!(levels(&mut f, G6, Flow::Playback), Vec::new());
}

#[test]
fn names_match_ignoring_case_as_on_windows() {
    let mut f = Fake::new();
    set_default_endpoint(&mut f, "speakers", DefaultRole::Both).unwrap();
    assert_eq!(f.default[0], G6);
    set_endpoint_volume(&mut f, Flow::Recording, Some("line in"), 40).unwrap();
    set_default_endpoint(&mut f, "spdif in", DefaultRole::Device).unwrap();
    assert_eq!((f.default[1], f.source), (G6, 3));
    assert!(read_formats(&mut f, Flow::Playback, Some("SPEAKERS")).is_some());
}

#[test]
fn settings_list_each_input_and_the_balances() {
    let mut f = Fake::new();
    f.default = [G6, G6];
    f.source = 2;
    f.out.volume = vec![0.5, 1.0];
    let s = read_settings(&mut f);
    let d = s.defaults.unwrap();
    let names: Vec<(&str, bool)> = d
        .iter()
        .map(|e| (e.name.as_str(), e.default_device))
        .collect();
    assert_eq!(
        names,
        [
            ("Speakers", true),
            ("Line In", false),
            ("External Mic", true),
            ("SPDIF In", false),
            ("What U Hear", false)
        ]
    );
    assert!(d.iter().all(|e| !e.default_communication));
    assert_eq!(
        s.balance.unwrap(),
        [
            (Flow::Playback, "Speakers".to_string(), 50),
            (Flow::Recording, "External Mic".to_string(), 0)
        ]
    );
}

#[test]
fn formats_are_the_shared_pcm_ones() {
    let mut f = Fake::new();
    f.formats.push(Asbd {
        flags: FLAG_FLOAT | 0x8,
        ..pcm(48_000.0, 32, 4, false)
    });
    let c = read_formats(&mut f, Flow::Playback, None).unwrap();
    assert_eq!(c.probe, Probe::Done);
    assert_eq!(c.current, Some(DeviceFormat::pcm(2, 24, 24, 48_000)));
    let labels: Vec<String> = c.supported.iter().map(DeviceFormat::label).collect();
    assert_eq!(
        labels,
        [
            "24 bit, 44.1 kHz",
            "24 bit, 48 kHz",
            "32 bit, 44.1 kHz",
            "32 bit, 48 kHz"
        ]
    );
    // any input names the device's formats
    assert!(read_formats(&mut f, Flow::Recording, Some("What U Hear")).is_some());
    assert!(read_formats(&mut f, Flow::Recording, Some("Microphone")).is_none());
    // a float format in use is described, not a choice
    f.out.format = Asbd {
        flags: FLAG_FLOAT,
        ..pcm(48_000.0, 32, 4, false)
    };
    let c = read_formats(&mut f, Flow::Playback, None).unwrap();
    assert_eq!(
        (c.current, c.current_text.as_deref()),
        (None, Some("2 channel, 32 bit float, 48 kHz"))
    );
}

#[test]
fn a_format_is_written_as_offered_and_read_back() {
    let mut f = Fake::new();
    set_device_format(
        &mut f,
        Flow::Playback,
        None,
        DeviceFormat::pcm(2, 32, 32, 44_100),
    )
    .unwrap();
    assert_eq!(f.out.format, pcm(44_100.0, 32, 4, false));
    assert_eq!(f.inp.format.rate, 44_100.0);
    let e = set_device_format(
        &mut f,
        Flow::Playback,
        None,
        DeviceFormat::pcm(2, 16, 16, 96_000),
    )
    .unwrap_err();
    assert_eq!(
        e,
        "The G6's output doesn't offer 2 channel, 16 bit, 96 kHz on macOS."
    );
    f.deaf = true;
    let e = set_device_format(
        &mut f,
        Flow::Recording,
        Some("Line In"),
        DeviceFormat::pcm(2, 24, 24, 48_000),
    )
    .unwrap_err();
    // The shared check names the system the build runs on (these tests run on every system).
    assert_eq!(
        e,
        format!(
            "{} did not take 2 channel, 24 bit, 48 kHz (the format did not change); it uses 2 channel, 24 bit, 44.1 kHz.",
            crate::OS_NAME
        )
    );
}

#[test]
fn macos_names_and_formats() {
    assert_eq!(source_key("S/PDIF In"), "SPDIF In");
    assert_eq!(source_key("Line In"), "Line In");
    // 24 bit in four bytes has a 32-bit container
    assert_eq!(
        device_format(&pcm(48_000.0, 24, 4, false)),
        Some(DeviceFormat::pcm(2, 24, 32, 48_000))
    );
    assert_eq!(
        device_format(&Asbd {
            pcm: false,
            ..pcm(48_000.0, 16, 2, false)
        }),
        None
    );
    assert_eq!(
        device_format(&Asbd {
            channels: 0,
            ..pcm(48_000.0, 16, 2, false)
        }),
        None
    );
}

#[test]
fn the_playback_mute_is_read_with_the_name_a_write_takes() {
    let mut f = Fake::new();
    assert_eq!(playback_mute(&mut f, None), Ok(("Speakers".into(), false)));
    set_endpoint_mute(&mut f, Flow::Playback, Some("Speakers"), true).unwrap();
    assert_eq!(
        playback_mute(&mut f, Some("Speakers")),
        Ok(("Speakers".into(), true))
    );
    assert!(playback_mute(&mut f, Some("Headphones")).is_err());
    f.devices.clear();
    assert!(playback_mute(&mut f, None).is_err());
}
