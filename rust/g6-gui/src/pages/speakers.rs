//! The speaker test: the speakers of Windows' speaker setup round the listener; a click plays noise on that one.
//!
//! The toolkit has no such diagram, so it is drawn here from its buttons: a candidate for the toolkit
//! (`doc/gui-audit.md`).

use super::prelude::*;

/// The speakers of Windows' speaker setup round the listener, as SBC draws them: a click plays noise on that one
/// speaker (Windows), the button below on each in turn.
pub(crate) fn speakers_card(m: &Model) -> Card<'static> {
    let mask = m
        .mixer
        .as_ref()
        .and_then(MixerView::layout_index)
        .map(|i| [0x3u32, 0x60F, 0x63F][i]);
    let speakers: Vec<(u8, &'static str, &'static str)> = mask
        .map(|mask| {
            g6_osaudio::signal::channels_of_mask(mask)
                .into_iter()
                .filter_map(|(_, short, long)| {
                    g6_osaudio::signal::SPEAKER_BITS
                        .iter()
                        .position(|(_, s, _)| *s == short)
                        .map(|k| (k as u8, short, long))
                })
                .collect()
        })
        .unwrap_or_default();
    // The card is drawn only where the system has the test (`Os::speaker_test`).
    let can = !speakers.is_empty();
    let note = if speakers.is_empty() {
        "Windows' speaker setup isn't known, so there are no speakers to test."
    } else {
        "Click a speaker to hear noise from it alone, or test each in turn. Played by this window through Windows; nothing is sent to the G6."
    };
    let mut items = vec![Item::Note(note.into())];
    if can {
        items.push(Item::inline(vec![(
            String::new(),
            Ctl::Button {
                label: "Test all speakers".into(),
                hit: Hit::Run(Job::SpeakerTest(kit::ALL_SPEAKERS)),
            },
        )]));
    }
    Card::new("Speaker test", vec![])
        .then(Part::Draw(Draw {
            h: 220.0,
            f: Box::new(move |p, env, r| speaker_diagram(p, env, r, &speakers, can)),
        }))
        .then(Part::Items(items))
        .span()
}

/// Where a speaker stands round the listener, in degrees clockwise from straight ahead.
pub(crate) fn speaker_angle(short: &str) -> f32 {
    match short {
        "FL" => -30.0,
        "FR" => 30.0,
        "C" => 0.0,
        "LFE" => 15.0,
        "SL" => -90.0,
        "SR" => 90.0,
        "BL" => -145.0,
        "BR" => 145.0,
        _ => 180.0,
    }
}

pub(crate) fn speaker_diagram(
    p: &mut Painter,
    env: &mut Env,
    r: Rect,
    speakers: &[(u8, &'static str, &'static str)],
    can: bool,
) {
    let pal = env.pal;
    let c = (r.cx(), r.y + r.h / 2.0);
    let rad = (r.h / 2.0 - 26.0).max(20.0);
    // the circle the speakers stand on, and the listener in the middle
    p.rbox(
        Rect::new(c.0 - rad, c.1 - rad, rad * 2.0, rad * 2.0),
        rad,
        mix(pal.text, pal.popup, 0.85),
    );
    p.rbox(
        Rect::new(
            c.0 - rad + 2.0,
            c.1 - rad + 2.0,
            rad * 2.0 - 4.0,
            rad * 2.0 - 4.0,
        ),
        rad - 2.0,
        pal.popup,
    );
    p.rbox(Rect::new(c.0 - 9.0, c.1 - 9.0, 18.0, 18.0), 9.0, pal.muted);
    for (k, short, long) in speakers {
        // the subwoofer sits a little inside the circle, beside the centre
        let (a, d) = if *short == "LFE" {
            (speaker_angle(short), rad * 0.55)
        } else {
            (speaker_angle(short), rad)
        };
        let t = a.to_radians();
        // spread sideways, so the front three don't touch
        let (x, y) = (c.0 + d * 1.8 * t.sin(), c.1 - d * t.cos());
        let b = Rect::new(x - 22.0, y - 13.0, 44.0, 26.0);
        if can {
            let hit = Hit::Run(Job::SpeakerTest(*k));
            widgets::button(p, env, &pal, b, short, Kind::Secondary, hit);
            env.hits.add(hit, b);
            env.hits
                .describe(|| (format!("Test {long}"), crate::access::Kind::Button));
            env.hits.add_tip(b, *long);
        } else {
            p.rbox(b, 6.0, mix(pal.text, pal.popup, 0.85));
            let w = p.measure(Face::Ui, 12.0, short);
            p.text(Face::Ui, 12.0, x - w / 2.0, y, short, pal.muted, 44.0);
        }
    }
}
