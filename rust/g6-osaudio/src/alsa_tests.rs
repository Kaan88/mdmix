use super::*;

/// `amixer -c 3 contents` of a real G6 (firmware 2.1.250903.1324, Linux 7.3, alsa-utils 1.2.16), read only.
pub(crate) const G6_CONTENTS: &str = include_str!("../fixtures/g6-amixer-contents.txt");

/// A system with the G6 as card 3 beside two other USB cards; `cset` edits the contents text as amixer would.
pub(crate) struct Fake {
    pub cards: Vec<(u32, String)>,
    pub text: String,
    /// Every `cset` (card, id, value), in order.
    pub writes: Vec<(u32, String, String)>,
    /// `cset` fails with this and changes nothing.
    pub fail: Option<String>,
    /// `cset` says it worked and changes nothing.
    pub ignore: bool,
    /// After a `cset`, `contents` fails.
    pub unreadable_after_write: bool,
    /// How many `cget` (one control) reads there were.
    pub cgets: usize,
}

impl Fake {
    pub fn g6() -> Fake {
        Fake {
            cards: vec![
                (2, "1038:12d5".into()),
                (3, "041e:3256\n".into()),
                (4, "0db0:6c09".into()),
            ],
            text: G6_CONTENTS.into(),
            writes: Vec::new(),
            fail: None,
            ignore: false,
            unreadable_after_write: false,
            cgets: 0,
        }
    }

    pub fn control(&self, name: &str) -> Control {
        parse_contents(&self.text)
            .into_iter()
            .find(|c| c.name == name)
            .unwrap()
    }
}

impl Alsa for Fake {
    fn usb_cards(&mut self) -> Vec<(u32, String)> {
        self.cards.clone()
    }

    fn contents(&mut self, card: u32) -> Result<String, String> {
        if self.unreadable_after_write && !self.writes.is_empty() {
            return Err("amixer: Mixer hw:3 load error: Device or resource busy".into());
        }
        if card == 3 {
            Ok(self.text.clone())
        } else {
            Err(format!("amixer: Cannot find the card {card}"))
        }
    }

    fn cget(&mut self, card: u32, id: &str) -> Result<String, String> {
        self.cgets += 1;
        let text = self.contents(card)?;
        let target = |line: &str| match id.strip_prefix("numid=") {
            Some(n) => line.starts_with(&format!("numid={n},")),
            None => id
                .strip_prefix("iface=MIXER,name=")
                .is_some_and(|name| line.contains(&format!("name='{name}'"))),
        };
        let mut out = String::new();
        let mut here = false;
        for line in text.lines() {
            if line.starts_with("numid=") {
                here = target(line);
            }
            if here {
                out += line;
                out += "\n";
            }
        }
        if out.is_empty() {
            return Err("amixer: Cannot find the given element from control hw:3".into());
        }
        Ok(out)
    }

    fn cset(&mut self, card: u32, id: &str, value: &str) -> Result<(), String> {
        self.writes.push((card, id.into(), value.into()));
        if let Some(e) = &self.fail {
            return Err(e.clone());
        }
        if self.ignore {
            return Ok(());
        }
        let target = |c: &Control| match id.strip_prefix("numid=") {
            Some(n) => n.parse() == Ok(c.numid),
            None => id.strip_prefix("iface=MIXER,name=") == Some(c.name.as_str()),
        };
        let controls = parse_contents(&self.text);
        let ctl = controls
            .iter()
            .find(|c| target(c))
            .ok_or("no such control")?;
        let new = match ctl.kind {
            Kind::Enumerated => {
                let i = ctl
                    .items
                    .iter()
                    .position(|i| i == value)
                    .ok_or("no such item")?;
                i.to_string()
            }
            _ => value.to_string(),
        };
        let mut out = String::new();
        let mut here = false;
        for line in self.text.lines() {
            if line.starts_with("numid=") {
                here = line.starts_with(&format!("numid={},", ctl.numid));
            }
            if here && line.starts_with("  : values=") {
                out += &format!("  : values={new}\n");
            } else {
                out += line;
                out += "\n";
            }
        }
        self.text = out;
        Ok(())
    }
}

#[test]
fn the_g6_controls_parse() {
    let controls = parse_contents(G6_CONTENTS);
    assert_eq!(controls.len(), 25);
    let speaker = controls
        .iter()
        .find(|c| c.name == "Speaker Playback Volume")
        .unwrap();
    assert_eq!(speaker.numid, 14);
    assert_eq!(speaker.kind, Kind::Integer);
    assert_eq!((speaker.min, speaker.max), (0, 128));
    assert_eq!(speaker.values, vec![120, 120]);
    assert_eq!(
        speaker.db,
        Some(DbScale::MinMax {
            min_db: -64.0,
            max_db: 0.0
        })
    );
    assert_eq!(speaker.db_of(120), Some(-4.0));
    let mic = controls
        .iter()
        .find(|c| c.name == "External Mic Playback Switch")
        .unwrap();
    assert_eq!((mic.kind, mic.values.clone()), (Kind::Boolean, vec![0]));
    let source = controls
        .iter()
        .find(|c| c.name == "PCM Capture Source")
        .unwrap();
    assert_eq!(
        source.items,
        ["Line In", "External Mic", "S/PDIF In", "What U Hear"]
    );
    assert_eq!(source.item(), Some("Line In"));
    let clock = controls
        .iter()
        .find(|c| c.name == "Speaker Clock Source")
        .unwrap();
    assert_eq!(clock.items, ["DSP Clock", "Stereo Direct"]);
}

#[test]
fn ranges_and_steps_are_the_drivers() {
    let f = Fake::g6();
    let r = f.control("Line In Playback Volume").range().unwrap();
    assert_eq!((r.min_db, r.max_db, r.step_db), (-64.0, 9.0, 0.5));
    let r = f.control("What U Hear Capture Volume").range().unwrap();
    assert_eq!((r.min_db, r.max_db, r.step_db), (-48.0, 9.0, 1.0));
    let ctl = f.control("Line In Playback Volume");
    assert_eq!(ctl.raw_of_db(0.0), Some(128));
    assert_eq!(ctl.raw_of_db(-100.0), Some(0));
    assert_eq!(ctl.raw_of_db(0.3), Some(129));
}

#[test]
fn percents_are_alsas_mapped_volume() {
    let f = Fake::g6();
    let speaker = f.control("Speaker Playback Volume");
    // what `amixer -M` showed on the G6 for these steps: -4 dB is 84 %, the ends 0 and 100
    assert_eq!(speaker.percent_of(120), Some(84));
    assert_eq!(
        f.control("What U Hear Capture Volume").percent_of(52),
        Some(80)
    );
    assert_eq!(f.control("Line In Capture Volume").percent_of(48), Some(67));
    assert_eq!(
        f.control("Line In Playback Volume").percent_of(128),
        Some(69)
    );
    assert_eq!(speaker.percent_of(0), Some(0));
    assert_eq!(speaker.percent_of(128), Some(100));
    assert_eq!(speaker.raw_of_percent(100), Some(128));
    assert_eq!(speaker.raw_of_percent(0), Some(0));
    assert_eq!(speaker.raw_of_percent(-5), Some(0));
    // every percent goes to a step that reads back within the control's slack
    for name in [
        "Speaker Playback Volume",
        "Line In Capture Volume",
        "Line In Playback Volume",
    ] {
        let c = f.control(name);
        let slack = c.percent_slack().unwrap();
        for p in 0..=100 {
            let raw = c.raw_of_percent(p).unwrap();
            let back = c.percent_of(raw).unwrap();
            assert!(
                (back - p).abs() <= slack,
                "{name}: {p}% -> {raw} -> {back}% (slack {slack})"
            );
        }
    }
    // a capture volume's 1 dB steps are about 4 % apart at the top: 98 % reads back as 100 %
    let capture = f.control("Line In Capture Volume");
    assert_eq!(capture.percent_slack(), Some(3));
    assert_eq!(
        capture.percent_of(capture.raw_of_percent(98).unwrap()),
        Some(100)
    );
    assert_eq!(speaker.percent_slack(), Some(2));
}

#[test]
fn the_mixer_is_named_as_on_windows() {
    let f = Fake::g6();
    let m = mixer_of(&parse_contents(&f.text), (true, true));
    assert_eq!(
        m.playback,
        vec![(
            "Speakers".to_string(),
            EndpointEntry {
                level_percent: 84,
                level_db: -4.0,
                muted: false,
                default: true,
                percent_slack: Some(2),
            }
        )]
    );
    let names: Vec<&str> = m.recording.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        ["Line In", "External Mic", "SPDIF In", "What U Hear"]
    );
    // the selected capture source is the default input
    let defaults: Vec<bool> = m.recording.iter().map(|(_, e)| e.default).collect();
    assert_eq!(defaults, [true, false, false, false]);
    let wuh = &m.recording[3].1;
    assert_eq!((wuh.level_db, wuh.muted), (4.0, false));
    let names: Vec<&str> = m.monitoring.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["Line In", "External Mic", "SPDIF In"]);
    let mic = &m.monitoring[1].1;
    assert_eq!(mic.level_db, Some(9.0));
    assert_eq!(mic.muted, Some(true));
    assert_eq!(mic.level_range.unwrap().step_db, 0.5);
    assert_eq!(m.speaker_layout, None);
    // not the default when the server's default is elsewhere
    let m = mixer_of(&parse_contents(&f.text), (false, false));
    assert!(!m.playback[0].1.default);
    assert!(m.recording.iter().all(|(_, e)| !e.default));
}

#[test]
fn the_card_is_found_by_usb_id() {
    let mut f = Fake::g6();
    assert_eq!(g6_card(&mut f), Ok(3));
    assert!(
        read_mixer(&mut f, |c| (c == 3, false)).unwrap().playback[0]
            .1
            .default
    );
    f.cards.retain(|(n, _)| *n != 3);
    assert!(
        g6_card(&mut f)
            .unwrap_err()
            .contains("not among ALSA's sound cards")
    );
    let e = read_mixer(&mut f, |_| (false, false)).unwrap_err();
    assert!(e.contains("not among ALSA's sound cards"), "{e}");
}

#[test]
fn the_default_nodes_card_is_read_from_pactl() {
    let list = "Sink #65\n\tState: SUSPENDED\n\tName: alsa_output.usb-Other-00.analog-stereo\n\tProperties:\n\t\talsa.card = \"4\"\n\
                Sink #75\n\tName: alsa_output.usb-Creative_Technology_Ltd_Sound_BlasterX_G6_SERIAL-00.analog-stereo\n\tProperties:\n\t\talsa.card = \"3\"\n\t\tapi.alsa.card = \"3\"\n";
    assert_eq!(
        card_of_node(
            list,
            "alsa_output.usb-Creative_Technology_Ltd_Sound_BlasterX_G6_SERIAL-00.analog-stereo"
        ),
        Some(3)
    );
    assert_eq!(
        card_of_node(list, "alsa_output.usb-Other-00.analog-stereo"),
        Some(4)
    );
    assert_eq!(card_of_node(list, "bluez_output.x"), None);
    assert_eq!(card_of_node(list, ""), None);
}

#[test]
fn a_volume_write_keeps_the_balance_and_reads_back() {
    let mut f = Fake::g6();
    // left 4 steps below right
    f.cset(3, "numid=14", "116,120").unwrap();
    f.writes.clear();
    set_endpoint_volume(&mut f, Flow::Playback, None, 100).unwrap();
    // read back as that one control
    assert_eq!(f.cgets, 1);
    assert_eq!(f.writes, [(3, "numid=14".into(), "124,128".into())]);
    assert_eq!(f.control("Speaker Playback Volume").values, [124, 128]);
    set_endpoint_volume(&mut f, Flow::Recording, Some("spdif in"), 0).unwrap();
    assert_eq!(f.control("S/PDIF In Capture Volume").values, [0, 0]);
    // no endpoint argument on the recording side: the selected input (Line In)
    set_endpoint_volume(&mut f, Flow::Recording, None, 100).unwrap();
    assert_eq!(f.control("Line In Capture Volume").values, [57, 57]);
}

#[test]
fn a_channel_write_moves_that_channel_only() {
    let mut f = Fake::g6();
    set_endpoint_channel_volume(&mut f, Flow::Recording, Some("What U Hear"), 1, 100).unwrap();
    assert_eq!(f.control("What U Hear Capture Volume").values, [52, 57]);
    let e = set_endpoint_channel_volume(&mut f, Flow::Playback, None, 2, 10).unwrap_err();
    assert!(e.contains("no channel 2"), "{e}");
}

#[test]
fn mutes_are_the_switches_off() {
    let mut f = Fake::g6();
    set_endpoint_mute(&mut f, Flow::Playback, None, true).unwrap();
    assert_eq!(f.writes.last().unwrap().2, "off");
    assert_eq!(f.control("Speaker Playback Switch").values, [0]);
    set_endpoint_mute(&mut f, Flow::Recording, Some("External Mic"), true).unwrap();
    assert_eq!(f.control("External Mic Capture Switch").values, [0]);
    set_monitoring_mute(&mut f, "External Mic", false).unwrap();
    assert_eq!(f.control("External Mic Playback Switch").values, [1]);
    set_monitoring_mute(&mut f, "SPDIF In", true).unwrap();
    assert_eq!(f.control("S/PDIF In Playback Switch").values, [0]);
}

#[test]
fn the_playback_mute_is_read_with_the_name_a_write_takes() {
    let mut f = Fake::g6();
    assert_eq!(playback_mute(&mut f, None), Ok(("Speakers".into(), false)));
    set_endpoint_mute(&mut f, Flow::Playback, Some("Speakers"), true).unwrap();
    assert_eq!(
        playback_mute(&mut f, Some("Speakers")),
        Ok(("Speakers".into(), true))
    );
    assert!(playback_mute(&mut f, Some("Headphones")).is_err());
    // a switch that reads nothing is unknown, not unmuted
    f.unreadable_after_write = true;
    assert!(playback_mute(&mut f, None).is_err());
    f.cards.clear();
    assert!(playback_mute(&mut f, None).is_err());
}

#[test]
fn monitoring_levels_are_clamped_to_the_range_and_its_steps() {
    let mut f = Fake::g6();
    set_monitoring_level(&mut f, "Line In", None, -6.2).unwrap();
    assert_eq!(f.control("Line In Playback Volume").values, [116, 116]);
    set_monitoring_level(&mut f, "Line In", Some(0), 20.0).unwrap();
    assert_eq!(f.control("Line In Playback Volume").values, [146, 116]);
    let e = set_monitoring_level(&mut f, "What U Hear", None, 0.0).unwrap_err();
    assert!(e.contains("no monitoring part called What U Hear"), "{e}");
}

#[test]
fn unknown_names_are_refused_before_any_write() {
    let mut f = Fake::g6();
    let e = set_endpoint_volume(&mut f, Flow::Recording, Some("Mic"), 10).unwrap_err();
    assert!(e.contains("no input called Mic"), "{e}");
    let e = set_endpoint_mute(&mut f, Flow::Playback, Some("Headphones"), true).unwrap_err();
    assert!(e.contains("no playback endpoint called Headphones"), "{e}");
    assert!(f.writes.is_empty());
}

#[test]
fn a_write_that_does_not_read_back_is_an_error() {
    let mut f = Fake::g6();
    f.ignore = true;
    let e = set_endpoint_volume(&mut f, Flow::Playback, None, 50).unwrap_err();
    assert_eq!(
        e,
        "ALSA did not take 50% for Speakers (the value did not change); it is 84%."
    );
    f.ignore = false;
    f.fail = Some("amixer: Control hw:3 element write error: Device or resource busy".into());
    let e = set_endpoint_mute(&mut f, Flow::Recording, Some("Line In"), true).unwrap_err();
    assert_eq!(
        e,
        "ALSA did not mute Line In (amixer: Control hw:3 element write error: Device or resource busy)."
    );
}

#[test]
fn a_write_whose_read_back_fails_is_unverified_not_unmade() {
    let mut f = Fake::g6();
    f.unreadable_after_write = true;
    let e = set_endpoint_volume(&mut f, Flow::Playback, None, 50).unwrap_err();
    assert!(
        e.starts_with(
            "50% for Speakers was sent, but could not be verified: amixer: Mixer hw:3 load error"
        ),
        "{e}"
    );
    let mut f = Fake::g6();
    f.unreadable_after_write = true;
    let e = set_endpoint_mute(&mut f, Flow::Playback, None, true).unwrap_err();
    assert!(
        e.starts_with("the mute of Speakers was sent, but could not be verified"),
        "{e}"
    );
    let mut f = Fake::g6();
    f.unreadable_after_write = true;
    let e = set_monitoring_level(&mut f, "Line In", None, -6.0).unwrap_err();
    assert!(e.contains("was sent, but could not be verified"), "{e}");
}

#[test]
fn a_switch_without_a_value_is_unknown_not_unmuted() {
    let mut controls = parse_contents(G6_CONTENTS);
    let sw = controls
        .iter_mut()
        .find(|c| c.name == "Speaker Playback Switch")
        .unwrap();
    sw.values.clear();
    let m = mixer_of(&controls, (false, false));
    assert!(m.playback.is_empty(), "{:?}", m.playback);
    // no switch at all: never muted
    controls.retain(|c| c.name != "Speaker Playback Switch");
    let m = mixer_of(&controls, (false, false));
    assert!(!m.playback[0].1.muted);
}
