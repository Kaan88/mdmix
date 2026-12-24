//! Tests of the pages.

use mdshared_ui::slider::Slider;

use super::equalizer::{HANDLE_INSET, handle_x, smooth_curve};
use super::profiles::device_rows;
use super::*;
use crate::sample::Sample;

fn band_at(pre: f64, start: f64, y: f32) -> Val {
    let col = handle_column(eq_plot(Rect::new(0.0, 0.0, 600.0, 150.0)), 4);
    let sl = Slider::new(EQ_GAIN_MIN_DB as f32, EQ_GAIN_MAX_DB as f32, start as f32)
        .step(0.5)
        .vertical();
    Setting::EqBand(4).val_of(sl.value_at(handle_track(col, pre), col.cx(), y))
}

/// A pointer on a handle gives the band's own dB back, the preamp's offset taken out.
#[test]
fn a_handle_maps_its_height_to_the_band_db() {
    let area = eq_plot(Rect::new(0.0, 0.0, 600.0, 150.0));
    for pre in [0.0, 3.0, -4.5] {
        for db in [-12.0, -7.5, 0.0, 2.5, 6.0, 12.0] {
            let y = handle_y(area, db + pre);
            // Where the handle is drawn clamps at the plot's ends; inside it the mapping is exact.
            if (EQ_GAIN_MIN_DB..=EQ_GAIN_MAX_DB).contains(&(db + pre)) {
                assert_eq!(
                    band_at(pre, 0.0, y),
                    Val::Int((db * 10.0) as i64),
                    "pre {pre} db {db}"
                );
            }
        }
    }
}

#[test]
fn a_handle_drag_clamps_and_rounds_to_half_a_db() {
    let area = eq_plot(Rect::new(0.0, 0.0, 600.0, 150.0));
    // Far above and below the plot: the ends of the range.
    assert_eq!(band_at(0.0, 0.0, -500.0), Val::Int(120));
    assert_eq!(band_at(0.0, 0.0, 900.0), Val::Int(-120));
    assert_eq!(band_at(5.0, 0.0, -500.0), Val::Int(120));
    // Between two steps the value lands on a step: 0.1 dB above a handle at +3 is still +3, 0.3 dB above is +3.5.
    let per_db = (area.h - 2.0 * HANDLE_INSET) / 24.0;
    let y = handle_y(area, 3.0);
    assert_eq!(band_at(0.0, 0.0, y - 0.1 * per_db), Val::Int(30));
    assert_eq!(band_at(0.0, 0.0, y - 0.3 * per_db), Val::Int(35));
    assert_eq!(band_at(0.0, 0.0, y + 0.3 * per_db), Val::Int(25));
}

#[test]
fn the_curve_passes_through_each_handle_and_never_overshoots() {
    // Band heights in dB, the extremes and equal neighbours included.
    let dbs = [12.0, 12.0, -12.0, 0.0, 0.0, 6.0, -3.0, -12.0, -12.0, 12.0];
    let area = Rect::new(0.0, 0.0, 400.0, 134.0);
    let pts: Vec<(f32, f32)> = dbs
        .iter()
        .enumerate()
        .map(|(i, db)| (handle_x(area, i), handle_y(area, *db)))
        .collect();
    let steps = 12;
    let c = smooth_curve(&pts, steps);
    assert_eq!(c.len(), (pts.len() - 1) * steps + 1);
    for (k, pt) in pts.iter().enumerate() {
        let on = c[k * steps];
        assert!(
            (on.0 - pt.0).abs() < 1e-3 && (on.1 - pt.1).abs() < 1e-3,
            "band {k}"
        );
    }
    let (top, bottom) = (handle_y(area, 12.0), handle_y(area, -12.0));
    for (k, w) in pts.windows(2).enumerate() {
        let (lo, hi) = (w[0].1.min(w[1].1), w[0].1.max(w[1].1));
        for q in &c[k * steps..=(k + 1) * steps] {
            assert!(
                q.1 >= lo - 1e-3 && q.1 <= hi + 1e-3,
                "span {k} leaves its ends"
            );
            assert!(q.1 >= top - 1e-3 && q.1 <= bottom + 1e-3);
        }
    }
    // Equal neighbours stay flat between them.
    assert!(
        c[3 * steps..=4 * steps]
            .iter()
            .all(|q| (q.1 - pts[3].1).abs() < 1e-3)
    );
    assert_eq!(smooth_curve(&pts[..1], steps), pts[..1]);
}

#[test]
fn audio_quality_says_why_it_cant_be_chosen() {
    use g6_osaudio::{DeviceFormat, FormatChoices, Probe, ProbeError};
    let s = Setting::PlaybackQuality;
    let cur = DeviceFormat::pcm(2, 24, 32, 48_000);
    let fc = |probe, supported: Vec<DeviceFormat>| FormatChoices {
        current: Some(cur),
        supported,
        probe,
        current_text: None,
    };
    assert_eq!(quality_bind(None, s), Err(Why::NoEndpoint));
    assert_eq!(
        quality_bind(Some(&fc(Probe::NotYet, vec![cur])), s),
        Err(Why::FormatsPending)
    );
    assert_eq!(
        quality_bind(
            Some(&fc(
                Probe::Refused(ProbeError::ExclusiveNotAllowed),
                vec![cur]
            )),
            s
        ),
        Err(Why::ExclusiveNotAllowed)
    );
    assert_eq!(
        quality_bind(
            Some(&fc(Probe::Refused(ProbeError::DeviceInUse), vec![cur])),
            s
        ),
        Err(Why::DeviceInUse)
    );
    assert_eq!(
        quality_bind(Some(&fc(Probe::Done, vec![])), s),
        Err(Why::NoFormats)
    );
    assert_eq!(quality_bind(Some(&fc(Probe::Done, vec![cur])), s), Ok(s));
}

#[test]
fn every_page_has_cards_but_the_chain() {
    let m = Sample::Live.model();
    for page in Page::ALL {
        assert_eq!(
            cards(page, &m, &Meters::none(), Instant::now(), None).is_empty(),
            page == Page::Chain,
            "{page:?}"
        );
    }
}

#[test]
fn direct_mode_is_the_first_notice_on_the_sbx_and_equalizer_pages() {
    let m = Sample::Live.model();
    for page in [Page::Sbx, Page::Equalizer] {
        let n = notices(page, &m);
        assert_eq!(n.len(), 1, "{page:?}");
        assert!(n[0].warn);
        assert_eq!(
            n[0].text,
            "Direct mode is on: SBX, Scout Mode and EQ are bypassed."
        );
    }
    assert!(notices(Page::Playback, &m).is_empty());
    // Direct mode bypasses the EQ: its card is out of use, as SBX's are.
    let eq = cards(Page::Equalizer, &m, &Meters::none(), Instant::now(), None);
    assert!(eq[0].off);
    let sbx = cards(Page::Sbx, &m, &Meters::none(), Instant::now(), None);
    assert!(sbx.iter().all(|c| c.off));
    let mut busy = Sample::Busy.model();
    assert!(notices(Page::Sbx, &busy).is_empty());
    assert!(notices(Page::Equalizer, &busy).is_empty());
    let eq = cards(
        Page::Equalizer,
        &busy,
        &Meters::none(),
        Instant::now(),
        None,
    );
    assert!(!eq[0].off);
    busy.status.sbx_enabled = Some(false);
    assert!(notices(Page::Sbx, &busy)[0].text.starts_with("SBX is off"));
}

/// Direct mode stops recording: the page says so first, all of its cards are out of use, and so is the voice test.
#[test]
fn direct_mode_puts_the_recording_page_out_of_use() {
    let mut m = Sample::Busy.model();
    let page = |m: &Model| cards(Page::Microphone, m, &Meters::none(), Instant::now(), None);
    let test_hit = |m: &Model| {
        page(m)
            .iter()
            .flat_map(|c| c.parts.iter())
            .filter_map(|p| match p {
                Part::Items(items) => Some(items.clone()),
                Part::Draw(_) => None,
            })
            .flatten()
            .find_map(|i| match i {
                Item::Inline(parts) => parts.iter().find_map(|e| match &e.ctl {
                    Ctl::Button { hit, .. } => Some(*hit),
                    _ => None,
                }),
                _ => None,
            })
    };
    m.os = crate::os::Os::WINDOWS;
    assert!(notices(Page::Microphone, &m).is_empty());
    assert!(page(&m).iter().all(|c| !c.off));
    assert_eq!(test_hit(&m), Some(Hit::Run(Job::VoiceTest)));
    m.status.direct_mode = Some(true);
    let n = notices(Page::Microphone, &m);
    assert!(n.len() == 1 && n[0].warn);
    assert_eq!(n[0].text, DIRECT_RECORDING);
    assert!(page(&m).iter().all(|c| c.off));
    assert_eq!(test_hit(&m), Some(Hit::Inert(Why::DirectMode)));
}

/// What works apart from its card's state is not drawn faint with it: the volume ring while the RGB light is off, the
/// microphone's monitoring in Direct mode.
#[test]
fn a_row_that_works_on_its_own_is_not_faint_with_its_card() {
    let mut m = Sample::Busy.model();
    m.os = crate::os::Os::WINDOWS;
    m.status.rgb_enabled = Some(false);
    m.status.direct_mode = Some(true);
    let own = |page| -> Vec<String> {
        cards(page, &m, &Meters::none(), Instant::now(), None)
            .iter()
            .flat_map(|c| c.parts.iter())
            .filter_map(|p| match p {
                Part::Items(items) => Some(items.iter()),
                Part::Draw(_) => None,
            })
            .flatten()
            .filter_map(|i| match i {
                Item::Row(r) if r.own => Some(r.label.clone()),
                _ => None,
            })
            .collect()
    };
    assert_eq!(own(Page::Lighting), ["Volume ring light"]);
    assert_eq!(own(Page::Microphone), ["Mic monitoring volume"]);
}

#[test]
fn the_sbx_and_eq_cards_say_how_the_g6_ties_them() {
    let m = Sample::Busy.model();
    let notes = |page| -> Vec<String> {
        cards(page, &m, &Meters::none(), Instant::now(), None)
            .iter()
            .flat_map(|c| c.parts.iter())
            .filter_map(|p| match p {
                Part::Items(items) => Some(items.iter()),
                Part::Draw(_) => None,
            })
            .flatten()
            .filter_map(|i| match i {
                Item::Note(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    };
    assert!(notes(Page::Equalizer).contains(&"Turning EQ on also turns SBX on.".to_string()));
    assert!(notes(Page::Sbx).contains(
        &"Turning SBX off also turns EQ off. The G6 runs EQ on the SBX processor.".to_string()
    ));
}

#[test]
fn the_device_rows_show_a_dash_for_what_was_not_read() {
    let rows = device_rows(&DeviceStatus::default());
    assert!(rows.iter().all(|(_, v)| v == DASH), "{rows:?}");
    let live = device_rows(&crate::sample::live_status());
    assert_eq!(live[0].1, "2.1.250903.1324");
}

/// The Profiles page holds only what the settings dialog lacks: its Profiles card (Save… and Load…) and the device
/// status. No Appearance card, and no backdrop, theme or corners row on any system.
#[test]
fn the_profiles_page_has_no_appearance_card() {
    for os in [
        crate::os::Os::WINDOWS,
        crate::os::Os::MACOS,
        crate::os::Os::LINUX,
    ] {
        let mut m = Sample::Live.model();
        m.os = os;
        let c = cards(Page::Profiles, &m, &Meters::none(), Instant::now(), None);
        let titles: Vec<&str> = c.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["Profiles", "Device status"], "{}", os.name);
        let rows: Vec<(String, Option<Hit>)> = c
            .iter()
            .flat_map(|c| c.parts.iter())
            .filter_map(|p| match p {
                Part::Items(items) => Some(items.iter()),
                Part::Draw(_) => None,
            })
            .flatten()
            .filter_map(|i| match i {
                Item::Row(r) => Some((
                    r.label.clone(),
                    match &r.ctl {
                        Ctl::Button { hit, .. } => Some(*hit),
                        _ => None,
                    },
                )),
                _ => None,
            })
            .collect();
        for (label, _) in &rows {
            for appearance in ["Theme", "backdrop", "Backdrop", "corners", "Corners"] {
                assert!(!label.contains(appearance), "{}: {label}", os.name);
            }
        }
        for f in intent::ProfileFile::ALL {
            assert!(
                rows.iter()
                    .any(|(_, h)| *h == Some(Hit::Run(kit::Job::Profile(f)))),
                "{}: {f:?}",
                os.name
            );
        }
        assert!(rows.iter().any(|(_, h)| *h == Some(Hit::Refresh)));
    }
}

/// The page's old names still open it.
#[test]
fn the_profiles_page_answers_to_its_old_names() {
    for name in ["profiles", "system", "settings", "Settings"] {
        assert_eq!(Page::from_key(name), Some(Page::Profiles), "{name}");
    }
    assert_eq!(Page::Profiles.key(), "profiles");
    assert_eq!(Page::Profiles.title(), "Profiles");
}
