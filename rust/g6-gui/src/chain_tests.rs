//! Tests of `chain`.

use super::*;
use crate::fx::Fx;
use crate::intent::Val;
use crate::model::Conn;
use crate::sample::Sample;
use mdshared_text::Bitmap;
use mdshared_ui::gfx::Gfx;
use mdshared_ui::theme::LIGHT;
use std::time::Instant;

fn titles(n: &[Node]) -> Vec<&str> {
    n.iter().map(|n| n.title.as_str()).collect()
}

fn by<'a>(n: &'a [Node], title: &str) -> &'a Node {
    n.iter().find(|n| n.title == title).unwrap()
}

/// One frame of the chain at `width` (page area, padding included); the regions it drew and its height.
fn draw(m: &Model, width: f32) -> (kit::Hits, f32) {
    let mut bmp = Bitmap::new(width as u32, 1400);
    let mut gfx = Gfx::new();
    let mut fx = Fx::still();
    fx.anim.begin_frame(Instant::now());
    let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
    let mut env = Env::new(LIGHT, m, None, None, &mut fx.anim);
    let area = Rect::new(20.0, 0.0, width - 40.0, 0.0);
    let h = draw_chain(&mut p, &mut env, area);
    (env.hits, h)
}

fn hit_at(hits: &kit::Hits, r: Rect) -> Option<Hit> {
    hits.at(r.cx(), r.cy())
}

#[test]
fn the_playback_lane_follows_the_model() {
    let live = Sample::Live.model();
    let n = playback_nodes(&live);
    assert_eq!(
        titles(&n),
        ["PC audio", "Decoder", "SBX", "Equalizer", "DAC", "Speakers"]
    );
    // Direct mode is on in the recorded G6: SBX and the EQ are bypassed and idle.
    assert_eq!(by(&n, "SBX").sub, "Bypassed");
    assert_eq!(by(&n, "SBX").light, Light::Idle);
    assert_eq!(by(&n, "Equalizer").sub, "Bypassed");
    assert_eq!(by(&n, "Equalizer").light, Light::Idle);
    assert_eq!(by(&n, "Decoder").sub, "Normal range");
    assert_eq!(by(&n, "SBX").page, Some(Page::Sbx));
    assert_eq!(by(&n, "DAC").page, Some(Page::Playback));
    assert_eq!(by(&n, "Speakers").page, Some(Page::Playback));
    // The switches are the pages' own: same setting, state from the status.
    assert_eq!(
        by(&n, "SBX").switch,
        Some((Some(false), Bind::Live(Setting::Sbx)))
    );
    assert_eq!(
        by(&n, "Equalizer").switch,
        Some((Some(false), Bind::Live(Setting::Eq)))
    );
    assert!(by(&n, "Decoder").switch.is_none());

    let mut busy = Sample::Busy.model();
    busy.status.sbx_enabled = Some(true);
    let n = playback_nodes(&busy);
    assert_ne!(by(&n, "SBX").sub, "Bypassed");
    assert_eq!(by(&n, "SBX").light, Light::Live);
    assert_ne!(by(&n, "Equalizer").sub, "Bypassed");
    assert_eq!(by(&n, "Headphones").page, Some(Page::Playback));
    // Out of Direct mode the EQ says its own state.
    let mut out = Sample::Live.model();
    out.status.direct_mode = Some(false);
    let n = playback_nodes(&out);
    assert_eq!(by(&n, "Equalizer").sub, "Off");
    assert_eq!(by(&n, "Equalizer").light, Light::Off);
}

#[test]
fn voice_clarity_names_noise_reduction_only_when_its_switch_is_on() {
    let mut m = Sample::Live.model();
    m.status.voice_clarity = Some(true);
    let mut r = m.status.recording.unwrap_or_default();
    r.noise_reduction = Some(false);
    r.noise_reduction_level = Some(40);
    r.acoustic_echo_cancellation = Some(true);
    r.smart_volume = Some(false);
    r.mic_eq = Some(false);
    m.status.recording = Some(r);
    assert_eq!(by(&mic_nodes(&m), "Voice Clarity").sub, "Echo cancellation");
    r.mic_eq = Some(true);
    m.status.recording = Some(r);
    assert_eq!(by(&mic_nodes(&m), "Voice Clarity").sub, "2 effects");
    r.noise_reduction = Some(true);
    m.status.recording = Some(r);
    assert_eq!(
        by(&mic_nodes(&m), "Voice Clarity").sub,
        "Noise reduction 40, 2 more"
    );
}

#[test]
fn the_other_lanes_follow_the_model() {
    let mut m = Sample::Live.model();
    let n = mic_nodes(&m);
    assert_eq!(
        titles(&n),
        [
            "Mic in",
            "Mic boost",
            "Voice Clarity",
            "Recording",
            "Monitoring",
            "Mixer"
        ]
    );
    assert_eq!(by(&n, "Mic boost").sub, "+0 dB");
    assert_eq!(by(&n, "Voice Clarity").sub, "Off");
    // The G6 sets Voice Clarity itself; it has no write of its own, so the stage has no switch.
    assert_eq!(by(&n, "Voice Clarity").switch, None);
    assert_eq!(by(&n, "Recording").page, Some(Page::Mixer));
    // Direct mode is on in the recorded G6: nothing is recorded, and the lane says so.
    assert_eq!(by(&n, "Recording").sub, "Off in Direct Mode");
    assert_eq!(by(&n, "Recording").light, Light::Idle);
    assert_eq!(by(&n, "Mic boost").light, Light::Idle);
    let mut out = Sample::Live.model();
    out.status.direct_mode = Some(false);
    let n = mic_nodes(&out);
    assert_ne!(by(&n, "Recording").sub, "Off in Direct Mode");
    assert_eq!(by(&n, "Mic boost").light, Light::Live);
    let d = device_nodes(&m);
    assert_eq!(titles(&d), ["Lighting", "G6"]);
    assert_eq!(by(&d, "G6").sub, "2.1.250903.1324");
    assert_eq!(by(&d, "G6").page, Some(Page::Profiles));
    // The light can't be turned on from here until a colour is known, as on its page.
    assert_eq!(
        by(&d, "Lighting").switch,
        Some((Some(false), Bind::Off(kit::Why::NoColour)))
    );
    m.colour = Some([1, 2, 3]);
    assert_eq!(
        by(&device_nodes(&m), "Lighting").switch.unwrap().1,
        Bind::Live(Setting::Lighting)
    );
    // Nothing read: dashes and no state, never a guess.
    let none = Model::starting();
    let n = playback_nodes(&none);
    assert_eq!(by(&n, "SBX").switch.unwrap().0, None);
    assert_eq!(by(&n, "Decoder").sub, DASH);
}

#[test]
fn a_page_under_730_wide_is_columns() {
    assert_eq!(flow_for(729.9), Flow::Column);
    assert_eq!(flow_for(730.0), Flow::Wide);
    assert_eq!(flow_for(500.0), Flow::Column);
}

#[test]
fn a_column_stacks_the_stages_inside_the_width() {
    let area = Rect::new(20.0, 100.0, 400.0, 0.0);
    let a = arrange(Flow::Column, 6, area, &[150.0; 6], 0.0, Some((2, 3, 116.0)));
    assert_eq!(a.rects.len(), 6);
    for (i, r) in a.rects.iter().enumerate() {
        assert_eq!(r.x, 20.0);
        assert!(r.right() <= area.right() + 0.01);
        if i > 0 {
            assert!(r.y >= a.rects[i - 1].bottom() + COL_WIRE - 0.01);
        }
    }
    assert_eq!(a.rects[2].w, 400.0 - 116.0);
    assert_eq!(a.rects[3].w, 400.0 - 116.0);
    assert_eq!(a.rects[1].w, 400.0);
    assert_eq!(a.rects[4].w, 400.0);
    assert_eq!(a.height, a.rects[5].bottom() - area.y);
}

#[test]
fn six_stages_fit_one_row_at_the_threshold() {
    // The narrowest wide page: 730 wide, 20 px of padding either side.
    let a = arrange(
        Flow::Wide,
        6,
        Rect::new(20.0, 0.0, 690.0, 0.0),
        &[NODE_MIN; 6],
        0.0,
        None,
    );
    assert!(a.rects.iter().all(|r| r.y == 0.0 && r.w >= NODE_MIN));
}

#[test]
fn a_wide_lane_shares_the_width_and_wraps_evenly() {
    let area = Rect::new(0.0, 0.0, 900.0, 0.0);
    let a = arrange(Flow::Wide, 6, area, &[NODE_MIN; 6], 22.0, None);
    assert!(a.rects.iter().all(|r| r.y == 22.0 && r.right() <= 900.0));
    assert!(a.rects.windows(2).all(|w| w[1].x >= w[0].right() + WIRE));
    // Too narrow for six: two rows of three, not five and a stray.
    let b = arrange(
        Flow::Wide,
        6,
        Rect::new(0.0, 0.0, 520.0, 0.0),
        &[140.0; 6],
        0.0,
        None,
    );
    let rows: Vec<f32> = b.rects.iter().map(|r| r.y).collect();
    assert_eq!(rows.iter().filter(|y| **y == 0.0).count(), 3);
    assert!(b.rects.iter().all(|r| r.right() <= 520.0));
}

#[test]
fn the_bypass_goes_round_sbx_and_the_eq_only_where_they_are_wired_on_one_row() {
    let wide = arrange(
        Flow::Wide,
        6,
        Rect::new(0.0, 0.0, 900.0, 0.0),
        &[NODE_MIN; 6],
        22.0,
        None,
    );
    // From before SBX (2) to before the DAC (4): over SBX and the EQ.
    let b = bypass(Flow::Wide, &wide.rects, 2, 4, 90.0, 1.5).unwrap();
    assert!(b.pill.x >= wide.rects[2].x && b.pill.right() <= wide.rects[3].right());
    assert!(b.pill.y < wide.rects[2].y);
    let left = b.bars.iter().map(|r| r.x).fold(f32::MAX, f32::min);
    let right = b.bars.iter().map(|r| r.right()).fold(0.0, f32::max);
    assert!(left < wide.rects[2].x && right > wide.rects[3].right() && right < wide.rects[4].x);
    // A wrap between SBX and the DAC: no bypass.
    let wrapped = arrange(
        Flow::Wide,
        6,
        Rect::new(0.0, 0.0, 520.0, 0.0),
        &[140.0; 6],
        0.0,
        None,
    );
    assert!(wrapped.rects[2].y != wrapped.rects[3].y);
    assert!(bypass(Flow::Wide, &wrapped.rects, 2, 4, 90.0, 1.5).is_none());
    // A column: the rail and its button are right of SBX and the EQ, inside the width, from above SBX to below the EQ.
    let area = Rect::new(20.0, 0.0, 400.0, 0.0);
    let col = arrange(Flow::Column, 6, area, &[140.0; 6], 0.0, Some((2, 3, 106.0)));
    let b = bypass(Flow::Column, &col.rects, 2, 4, 90.0, 1.5).unwrap();
    assert!(b.pill.x >= col.rects[2].right() && b.pill.x >= col.rects[3].right());
    assert!(b.pill.right() <= area.right() + 0.01);
    let mid = (col.rects[2].y + col.rects[3].bottom()) / 2.0;
    assert!((b.pill.cy() - mid).abs() < 0.01);
    let top = b.bars.iter().map(|r| r.y).fold(f32::MAX, f32::min);
    let bottom = b.bars.iter().map(|r| r.bottom()).fold(0.0, f32::max);
    assert!(top < col.rects[2].y && bottom > col.rects[3].bottom() && bottom < col.rects[4].y);
    assert!(b.bars.iter().all(|r| r.right() <= area.right() + 2.0));
}

fn connected(mut m: Model) -> Model {
    m.conn = Conn::Connected;
    m
}

#[test]
fn the_switches_and_the_direct_button_write_through_the_pages_settings_in_both_layouts() {
    let m = connected(Sample::Live.model());
    for width in [480.0, 640.0, 729.0, 760.0, 1000.0, 1100.0] {
        let (hits, _) = draw(&m, width);
        let mut seen = 0;
        for (hit, r) in hits.iter() {
            if let Hit::Set(s, v) = hit {
                // The region is what a click on its middle reaches, at least 24 high.
                assert_eq!(hit_at(&hits, r), Some(hit), "{width}: {s:?}");
                assert!(r.h >= 24.0 - 0.01, "{width}: {s:?} is {} high", r.h);
                assert!(r.x >= 0.0 && r.right() <= width, "{width}: {s:?} sideways");
                seen += 1;
                match s {
                    Setting::Sbx | Setting::Eq => {
                        assert_eq!(v, Val::On(true), "{s:?}")
                    }
                    // Direct mode is on: the button switches it off.
                    Setting::DirectMode => assert_eq!(v, Val::On(false)),
                    other => panic!("{other:?}"),
                }
            }
        }
        // SBX, Equalizer and the Direct mode button. Lighting has no colour yet: inert.
        assert_eq!(seen, 3, "{width}");
    }
}

/// The region of the stage with this title in lane 0 (playback), 1 (microphone) or 2 (device).
fn stage(hits: &kit::Hits, m: &Model, lane: u8, title: &str) -> (Hit, Rect) {
    let nodes = [playback_nodes(m), mic_nodes(m), device_nodes(m)];
    let i = nodes[lane as usize]
        .iter()
        .position(|n| n.title == title)
        .unwrap() as u8;
    let page = nodes[lane as usize][i as usize].page.unwrap();
    let hit = Hit::Stage(page, lane * 8 + i);
    (hit, hits.rect_of(hit).unwrap())
}

#[test]
fn a_stage_opens_its_page_from_its_body_and_its_switch_beats_the_body() {
    let m = connected(Sample::Live.model());
    let (hits, _) = draw(&m, 900.0);
    let (hit, sbx) = stage(&hits, &m, 0, "SBX");
    assert_eq!(hit, Hit::Stage(Page::Sbx, 2));
    // The middle of the stage opens SBX; its switch, at the foot of the stage, does not.
    assert_eq!(hits.at(sbx.x + 20.0, sbx.y + 45.0), Some(hit));
    assert_eq!(
        hits.at(sbx.right() - 12.0 - 17.0, sbx.y + NODE_H - 20.0),
        Some(Hit::Set(Setting::Sbx, Val::On(true)))
    );
}

#[test]
fn stages_that_share_a_page_hover_and_press_on_their_own() {
    let m = connected(Sample::Live.model());
    for width in [500.0, 1000.0] {
        let (hits, _) = draw(&m, width);
        let ids: Vec<Hit> = [(0, "Decoder"), (0, "DAC"), (0, "Speakers")]
            .iter()
            .map(|(l, t)| stage(&hits, &m, *l, t).0)
            .collect();
        assert!(
            ids.iter()
                .all(|h| matches!(h, Hit::Stage(Page::Playback, _)))
        );
        assert!(ids[0] != ids[1] && ids[1] != ids[2] && ids[0] != ids[2]);
        let mixer: Vec<Hit> = [(1, "Recording"), (1, "Monitoring"), (1, "Mixer")]
            .iter()
            .map(|(l, t)| stage(&hits, &m, *l, t).0)
            .collect();
        assert!(mixer[0] != mixer[1] && mixer[1] != mixer[2] && mixer[0] != mixer[2]);
        // None of them is the sidebar's hit, so the list entry does not light with a stage.
        assert!(hits.rect_of(Hit::Nav(Page::Playback)).is_none());
    }
}

#[test]
fn the_controls_are_inert_while_the_g6_is_away_or_not_read() {
    for m in [Sample::Away.model(), Sample::Reading.model()] {
        for width in [640.0, 1000.0] {
            let (hits, _) = draw(&m, width);
            assert!(
                hits.iter().all(|(h, _)| !matches!(h, Hit::Set(..))),
                "a switch writes with no G6"
            );
            assert!(hits.iter().any(|(h, _)| matches!(h, Hit::Inert(_))));
            // The stages still open their pages.
            let (_, eq) = stage(&hits, &m, 0, "Equalizer");
            assert!(matches!(
                hits.at(eq.x + 10.0, eq.y + 45.0),
                Some(Hit::Stage(Page::Equalizer, _))
            ));
        }
    }
}

#[test]
fn the_direct_mode_button_has_the_pages_help_and_a_size_that_does_not_depend_on_its_state() {
    let on = connected(Sample::Live.model());
    let mut off = on.clone();
    off.status.direct_mode = Some(false);
    let mut sizes = Vec::new();
    for m in [&on, &off] {
        for width in [500.0, 1000.0] {
            let (hits, _) = draw(m, width);
            let (_, r) = hits
                .iter()
                .find(|(h, _)| matches!(h, Hit::Set(Setting::DirectMode, _)))
                .expect("a live button");
            let tip = hits.tip_at(r.cx(), r.cy()).expect("a tip");
            assert_eq!(tip.1, pages::DIRECT_HELP);
            assert!(tip.1.contains("Bypasses SBX, Scout Mode and EQ"));
            // The stages did not move either.
            let (_, sbx) = stage(&hits, m, 0, "SBX");
            sizes.push((width, r.w, sbx.x, sbx.w));
        }
    }
    for width in [500.0, 1000.0] {
        let same: Vec<_> = sizes.iter().filter(|s| s.0 == width).collect();
        assert!(
            same.iter()
                .all(|s| s.1 == same[0].1 && s.2 == same[0].2 && s.3 == same[0].3)
        );
    }
}

#[test]
fn the_playback_lane_is_one_row_with_its_rail_from_the_threshold_up() {
    for sample in [Sample::Live, Sample::Busy] {
        let m = connected(sample.model());
        // At the threshold itself the stages fit with the fonts of Windows and macOS. Linux draws with the system's
        // sans (DejaVu Sans in CI), which is wider, so there the lane may still wrap at 730 and is checked from 760.
        let from = if cfg!(target_os = "linux") { 1 } else { 0 };
        for page_w in [730.0, 760.0, 966.0, 1100.0, 1400.0].into_iter().skip(from) {
            let (hits, _) = draw(&m, page_w);
            let ys: Vec<f32> = ["Decoder", "SBX", "Equalizer", "DAC"]
                .iter()
                .map(|t| stage(&hits, &m, 0, t).1.y)
                .collect();
            assert!(ys.iter().all(|y| *y == ys[0]), "{page_w}: {ys:?}");
        }
    }
}

#[test]
fn no_title_is_cut_in_a_wide_window() {
    let m = connected(Sample::Busy.model());
    let mut bmp = Bitmap::new(100, 100);
    let mut gfx = Gfx::new();
    let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
    let nodes = [playback_nodes(&m), mic_nodes(&m), device_nodes(&m)];
    for page_w in [730.0, 966.0, 1100.0, 1210.0, 1400.0] {
        let (hits, _) = draw(&m, page_w);
        for (lane, ns) in nodes.iter().enumerate() {
            for (i, n) in ns.iter().enumerate() {
                let Some(pg) = n.page else { continue };
                let r = hits
                    .rect_of(Hit::Stage(pg, lane as u8 * 8 + i as u8))
                    .unwrap();
                let icon = if n.icon.is_some() { 22.0 } else { 0.0 };
                let want = p.measure(Face::Semibold, 13.0, &n.title) + 20.0 + icon;
                assert!(
                    r.w + 0.5 >= want,
                    "{page_w}: {} is {} wide, wants {want}",
                    n.title,
                    r.w
                );
            }
        }
    }
}

#[test]
fn a_pending_write_shows_on_the_switch_and_flips_the_next_click() {
    // The model the frame gets has the desk's pending value laid over the status: the switch is then on, and a
    // click asks for off.
    let mut m = connected(Sample::Live.model());
    m.status.eq_enabled = Some(true);
    let (hits, _) = draw(&m, 900.0);
    assert!(
        hits.iter()
            .any(|(h, _)| h == Hit::Set(Setting::Eq, Val::On(false)))
    );
}

#[test]
fn the_column_layout_fits_and_is_taller_than_the_wide_one() {
    let m = connected(Sample::Busy.model());
    let (hits, narrow_h) = draw(&m, 500.0);
    let (_, wide_h) = draw(&m, 1000.0);
    assert!(narrow_h > wide_h);
    for (h, r) in hits.iter() {
        assert!(r.x >= 0.0 && r.right() <= 500.0, "{h:?} {r:?}");
    }
}
