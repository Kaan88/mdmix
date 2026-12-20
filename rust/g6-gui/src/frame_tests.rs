//! Tests of `frame`.

use super::*;
use crate::desk::Toast;
use crate::levels::NO_METER;
use crate::prefs::Prefs;
use crate::sample::Sample;
use mdshared_text::Bitmap;
use mdshared_ui::gfx::Gfx;
use mdshared_ui::theme::{DARK, LIGHT};
use std::time::Duration;

fn render(
    page: Page,
    sample: Sample,
    pal: mdshared_ui::theme::Palette,
    size: (f32, f32),
) -> (Bitmap, FrameOut) {
    render_at(page, sample, pal, size, 0.0)
}

fn render_at(
    page: Page,
    sample: Sample,
    pal: mdshared_ui::theme::Palette,
    size: (f32, f32),
    scroll: f32,
) -> (Bitmap, FrameOut) {
    render_meters(
        page,
        sample,
        pal,
        size,
        scroll,
        &Meters::none(),
        Instant::now(),
    )
}

/// A frame with a given meter state and clock, for the Mixer's strips.
fn render_meters(
    page: Page,
    sample: Sample,
    pal: mdshared_ui::theme::Palette,
    size: (f32, f32),
    scroll: f32,
    meters: &Meters,
    now: Instant,
) -> (Bitmap, FrameOut) {
    // The frames are drawn with Windows' controls, the fullest set, the same on every machine.
    let mut model = sample.model();
    model.os = crate::os::Os::WINDOWS;
    render_model(&model, page, pal, size, scroll, meters, now)
}

/// A frame of `model` as it is, its system included.
fn render_model(
    model: &Model,
    page: Page,
    pal: mdshared_ui::theme::Palette,
    size: (f32, f32),
    scroll: f32,
    meters: &Meters,
    now: Instant,
) -> (Bitmap, FrameOut) {
    let mut bmp = Bitmap::new(size.0 as u32, size.1 as u32);
    let mut gfx = Gfx::new();
    let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
    let input = FrameIn {
        update: None,
        gear: None,
        model,
        pal,
        page,
        size,
        scroll,
        maximized: false,
        hover: None,
        pointer: None,
        now,
        pressed: None,
        dragging: None,
        focus: None,
        back: false,
        frosted: false,
        meters,
    };
    let out = draw_frame(&mut p, &input, None, &mut Fx::still());
    (bmp, out)
}

/// The first control of the page in the Tab order.
fn first_on_page(out: &FrameOut) -> Option<Focus> {
    let order = out.hits.tab_order(None);
    order.iter().find(|s| s.zone == Zone::Page).map(|s| s.focus)
}

/// A page opened from a chain stage at the narrowest window: the back button is in the page's padding box, on
/// the title's line, and the title starts after it with what is left of the width, for every page and both themes.
#[test]
fn the_back_button_fits_beside_the_title_at_the_narrowest_window() {
    let size = (crate::prefs::MIN.0 as f32, crate::prefs::MIN.1 as f32);
    for pal in [LIGHT, DARK] {
        for page in Page::ALL {
            let model = Sample::Live.model();
            let mut bmp = Bitmap::new(size.0 as u32, size.1 as u32);
            let mut gfx = Gfx::new();
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            let meters = Meters::none();
            let input = FrameIn {
                update: None,
                gear: None,
                model: &model,
                pal,
                page,
                size,
                scroll: 0.0,
                maximized: false,
                hover: None,
                pointer: None,
                now: Instant::now(),
                pressed: None,
                dragging: None,
                focus: Some(Focus::Back),
                back: true,
                frosted: false,
                meters: &meters,
            };
            let out = draw_frame(&mut p, &input, None, &mut Fx::still());
            let b = out.hits.rect_of(Hit::Back).expect("a back button");
            let x = out.view.x + PAD;
            let room = out.view.right() - PAD;
            assert!(b.x >= x - 0.5 && b.right() < room, "{page:?} {b:?}");
            let tw = p.measure(Face::Semibold, kit::SIZE_H2, page.title());
            assert!(
                b.right() + 12.0 + tw <= room,
                "{page:?}: the title fits after it"
            );
            assert_eq!(first_on_page(&out), Some(Focus::Back), "{page:?}");
        }
    }
}

/// The Mixer's Playback strip draws a level with its held peak when there is a source, and a flat track that says
/// "no meter" when there is none: the rest of the page is the same picture.
#[test]
fn the_mixer_draws_a_level_only_when_there_is_a_meter() {
    let now = Instant::now();
    let live = Meters::busy(now);
    let (with, _) = render_meters(
        Page::Mixer,
        Sample::Busy,
        DARK,
        (1100.0, 720.0),
        0.0,
        &live,
        now,
    );
    let none = Meters::none();
    let (without, _) = render_meters(
        Page::Mixer,
        Sample::Busy,
        DARK,
        (1100.0, 720.0),
        0.0,
        &none,
        now,
    );
    let mut changed = 0;
    let mut lowest = 0;
    for (i, (a, b)) in with
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(without.pixels.as_chunks::<4>().0)
        .enumerate()
    {
        if a != b {
            changed += 1;
            lowest = lowest.max(i / with.width as usize);
        }
    }
    assert!(changed > 100, "{changed} pixels changed");
    assert!(
        changed < 6000,
        "{changed} pixels changed: more than the meters"
    );
    assert!(lowest > 150, "a change at y {lowest} is above the strips");
    // The words are the plan's, and only a strip without a source draws them.
    assert_eq!(NO_METER, "no meter");
}

/// The mute buttons of the Mixer's three groups and its faders, as drawn.
fn mixer_parts(out: &FrameOut) -> (Vec<(Setting, Rect)>, Vec<Rect>) {
    let mutes = out
        .hits
        .iter()
        .filter_map(|(h, r)| match h {
            Hit::Set(
                s @ (Setting::MasterMute | Setting::MonitoringMute(_) | Setting::RecordingMute(_)),
                _,
            ) if r.x >= out.view.x => Some((s, r)),
            _ => None,
        })
        .collect();
    (mutes, out.hits.slides().map(|(_, r)| r).collect())
}

/// The Mixer's group cards for `model` (as the frame places them).
fn mixer_cards(model: &Model) -> Vec<kit::Card<'static>> {
    pages::cards(Page::Mixer, model, &Meters::none(), Instant::now(), None)
}

/// A Busy model of `os`.
fn busy_on(os: crate::os::Os) -> Model {
    let mut m = Sample::Busy.model();
    m.os = os;
    m
}

/// What a Mute button is whole: its height and width as the strip draws it (the hits are clipped to the view).
const MUTE_SIZE: (f32, f32) = (46.0, 24.0);

#[test]
fn the_mixer_at_the_smallest_window_shows_its_groups_whole_in_whatever_font() {
    use crate::os::Os;
    let size = (760.0, 600.0);
    for os in [Os::WINDOWS, Os::MACOS, Os::LINUX] {
        for pal in [DARK, LIGHT] {
            let model = busy_on(os);
            let (_, out) = render_model(
                &model,
                Page::Mixer,
                pal,
                size,
                0.0,
                &Meters::none(),
                Instant::now(),
            );
            let (mutes, faders) = mixer_parts(&out);
            let at = |f: fn(&Setting) -> bool| mutes.iter().find(|(s, _)| f(s)).map(|m| m.1);
            let mut bmp = Bitmap::new(8, 8);
            let mut gfx = Gfx::new();
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            let cards = mixer_cards(&model);
            // Every Mute button of every strip can be reached: whole and in the view at some scroll of the page.
            let strips: usize = cards
                .iter()
                .filter_map(|c| c.rack.as_ref())
                .map(|r| r.names.len())
                .sum();
            let mut seen: Vec<Setting> = Vec::new();
            let mut scroll = 0.0;
            loop {
                let (_, at_scroll) = render_model(
                    &model,
                    Page::Mixer,
                    pal,
                    size,
                    scroll,
                    &Meters::none(),
                    Instant::now(),
                );
                for (s, r) in mixer_parts(&at_scroll).0 {
                    if (r.w, r.h) == MUTE_SIZE && !seen.contains(&s) {
                        seen.push(s);
                    }
                }
                if scroll >= out.max_scroll {
                    break;
                }
                scroll = (scroll + 100.0).min(out.max_scroll);
            }
            assert_eq!(
                seen.len(),
                strips,
                "{}: Mute buttons reached {seen:?}",
                os.name
            );
            // Whether Playback and Monitoring can share a line is the fonts' business: they do when their strips,
            // each as wide as its name, fit the page beside each other, and otherwise Monitoring wraps under Playback
            // from the page's left edge. With room for the two lines everything is in the view without a scroll.
            let room = out.view.w - 2.0 * PAD;
            if let Some(mon) = at(|s| matches!(s, Setting::MonitoringMute(0))) {
                let play = at(|s| matches!(s, Setting::MasterMute)).expect("Playback's Mute");
                let fits = kit::rack_width(&mut p, &cards[0], true)
                    + kit::GRID_GAP
                    + kit::rack_width(&mut p, &cards[1], true)
                    <= room;
                if fits {
                    let rec = at(|s| matches!(s, Setting::RecordingMute(_)))
                        .expect("Recording's Mute is in view beside two lines of groups");
                    assert_eq!(play.y, mon.y, "{}: side by side", os.name);
                    assert!(rec.y > play.y, "{}: Recording is under them", os.name);
                    for (s, r) in &mutes {
                        assert!(
                            r.y >= out.view.y && r.bottom() <= out.view.bottom(),
                            "{} {s:?} {r:?} outside {:?}",
                            os.name,
                            out.view
                        );
                    }
                    for f in faders
                        .iter()
                        .filter(|f| f.x >= out.view.x && f.y < rec.bottom())
                    {
                        assert!(f.bottom() <= out.view.bottom(), "{f:?}");
                        assert!(f.h >= 55.0, "a fader {} px high", f.h);
                    }
                } else {
                    assert!(
                        mon.y > play.y,
                        "{}: Monitoring wraps under Playback",
                        os.name
                    );
                }
            }
        }
    }
}

/// Every strip's fader and Mute button is inside the card of its group, wide or narrow, in any font.
#[test]
fn the_mixer_s_strips_stay_inside_their_cards() {
    use crate::os::Os;
    for os in [Os::WINDOWS, Os::MACOS, Os::LINUX] {
        for size in [(1180.0, 780.0), (760.0, 600.0), (560.0, 600.0)] {
            let model = busy_on(os);
            let (_, out) = render_model(
                &model,
                Page::Mixer,
                DARK,
                size,
                0.0,
                &Meters::none(),
                Instant::now(),
            );
            let mut bmp = Bitmap::new(8, 8);
            let mut gfx = Gfx::new();
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            let cards = mixer_cards(&model);
            let area = Rect::new(out.view.x + PAD, 0.0, out.view.w - 2.0 * PAD, 0.0);
            let racks: Vec<Rect> = kit::place(&mut p, area, &cards, 600.0)
                .into_iter()
                .zip(&cards)
                .filter(|(_, c)| c.rack.is_some())
                .map(|(r, _)| r)
                .collect();
            let (mutes, faders) = mixer_parts(&out);
            let parts = mutes
                .iter()
                .map(|m| m.1)
                .chain(faders.iter().copied().filter(|f| f.x >= out.view.x));
            for r in parts {
                assert!(
                    racks.iter().any(|c| r.x >= c.x && r.right() <= c.right()),
                    "{} {size:?}: {r:?} leaves its card, cards {racks:?}",
                    os.name
                );
            }
        }
    }
}

/// With room for every group on one line even with the strips as wide as the widest name, they are (one width for
/// all), and the groups are the full 340 px high, wherever the window is higher than that.
#[test]
fn the_mixer_with_room_keeps_its_uniform_strips_and_full_height() {
    let (_, out) = render(Page::Mixer, Sample::Busy, DARK, (1900.0, 900.0));
    let (mutes, _) = mixer_parts(&out);
    let ys: Vec<f32> = mutes.iter().map(|(_, r)| r.y).collect();
    assert!(ys.iter().all(|y| *y == ys[0]), "{ys:?}");
    assert!(ys[0] - out.view.y > 340.0);
    // Uniform strips: Monitoring's Mute buttons are evenly spaced.
    let mon: Vec<f32> = mutes
        .iter()
        .filter(|(s, _)| matches!(s, Setting::MonitoringMute(_)))
        .map(|(_, r)| r.x)
        .collect();
    assert!(mon.len() >= 3);
    let step = mon[1] - mon[0];
    assert!(
        mon.windows(2).all(|w| (w[1] - w[0] - step).abs() < 0.01),
        "{mon:?}"
    );
    let (_, out2) = render(Page::Mixer, Sample::Busy, DARK, (1900.0, 1400.0));
    let (mutes2, _) = mixer_parts(&out2);
    assert_eq!(mutes2[0].1.y - out2.view.y, ys[0] - out.view.y);
}

#[test]
fn every_page_draws_in_both_themes_without_a_device() {
    for pal in [LIGHT, DARK] {
        for page in Page::ALL {
            for sample in [Sample::Live, Sample::Busy, Sample::Away] {
                let (bmp, out) = render(page, sample, pal, (1100.0, 720.0));
                assert_eq!(bmp.width, 1100);
                // Every page and the settings button can be hit.
                for pg in Page::ALL {
                    assert!(out.hits.rect_of(Hit::Nav(pg)).is_some());
                }
                assert!(out.hits.rect_of(Hit::Settings).is_some());
                assert_eq!(
                    out.hits.rect_of(Hit::Retry).is_some(),
                    sample == Sample::Away
                );
            }
        }
    }
}

/// Windows' title row has the window's own caption buttons; macOS's has none (the system's traffic lights are at its
/// left, over the row), its name starts after them, and the settings button keeps its place at the right.
#[test]
fn the_caption_buttons_are_the_window_s_own_only_where_it_draws_its_frame() {
    let size = (1100.0, 720.0);
    for os in [crate::os::Os::WINDOWS, crate::os::Os::MACOS] {
        let mut model = Sample::Live.model();
        model.os = os;
        let (_, out) = render_model(
            &model,
            Page::Playback,
            DARK,
            size,
            0.0,
            &Meters::none(),
            Instant::now(),
        );
        for hit in [Hit::Min, Hit::Max, Hit::Close] {
            assert_eq!(
                out.hits.rect_of(hit).is_some(),
                os.own_caption_buttons,
                "{} {hit:?}",
                os.name
            );
        }
        let settings = out
            .hits
            .rect_of(Hit::Settings)
            .expect("the settings button");
        assert!(settings.right() <= size.0 && settings.y >= 0.0);
        if !os.own_caption_buttons {
            assert!(settings.right() > size.0 - 20.0, "at the right edge");
        }
        // The empty row still drags the window, under the system's buttons too.
        assert_eq!(out.hits.at(40.0, 20.0), Some(Hit::Drag));
    }
}

/// The Profiles page scrolled through: its controls (Read again, low on the page) pass behind the title row and the
/// banner. They must not take the click there.
#[test]
fn scrolled_out_controls_do_not_cover_the_title_row_or_the_banner() {
    let size = (760.0, 600.0);
    for (page, sample) in [Page::Profiles, Page::Mixer, Page::Playback]
        .into_iter()
        .flat_map(|pg| [Sample::Live, Sample::Away].map(move |s| (pg, s)))
    {
        let (_, top) = render(page, sample, LIGHT, size);
        assert!(
            top.max_scroll > 100.0,
            "the page has to scroll for this test"
        );
        let mut at_title = 0;
        let mut s = 0.0;
        // Past the end too: the window clamps the scroll, the frame must not depend on it.
        while s <= top.max_scroll + 700.0 {
            let (_, out) = render_at(page, sample, LIGHT, size, s);
            // The title row, left of the window buttons.
            for x in (250..570).step_by(10) {
                assert_eq!(
                    out.hits.at(x as f32, 20.0),
                    Some(Hit::Drag),
                    "x {x}, scroll {s}"
                );
                at_title += 1;
            }
            if let Some(retry) = out.hits.rect_of(Hit::Retry) {
                assert_eq!(
                    out.hits.at(retry.cx(), retry.cy()),
                    Some(Hit::Retry),
                    "scroll {s}"
                );
                // The page's view starts below the banner, so nothing of the page is under it.
                assert!(out.view.y >= retry.bottom());
                for x in (retry.x as i32..retry.right() as i32 - 60).step_by(10) {
                    let hit = out.hits.at(x as f32, retry.cy());
                    assert!(
                        matches!(hit, None | Some(Hit::Retry)),
                        "{page:?} x {x}, scroll {s}: {hit:?}"
                    );
                }
            }
            s += 40.0;
        }
        assert!(at_title > 0);
    }
}

#[test]
fn a_read_only_control_is_inert_and_a_click_on_it_does_nothing() {
    let (_, out) = render(Page::Playback, Sample::Live, LIGHT, (1100.0, 720.0));
    assert!(!Hit::Inert(Why::Windows).acts() && !Hit::Drag.acts());
    assert!(Hit::Retry.acts() && Hit::Nav(Page::Sbx).acts() && Hit::Refresh.acts());
    // The controls of the page are there to be found, as inert regions.
    let found = (0..1100).step_by(6).any(|x| {
        (60..720)
            .step_by(6)
            .any(|y| matches!(out.hits.at(x as f32, y as f32), Some(Hit::Inert(_))))
    });
    assert!(found);
}

/// The pixels of a Playback frame with the pointer at `at`, with or without the settings dialog open.
fn frame_pixels(at: Option<(f32, f32)>, dialog: bool) -> Vec<u8> {
    let model = Sample::Live.model();
    let prefs = Prefs::default();
    let size = (1100.0, 720.0);
    let mut bmp = Bitmap::new(1100, 720);
    let mut gfx = Gfx::new();
    let mut form =
        dialog.then(|| crate::dialog::form_at(&prefs, &model, 0, crate::update::UNCHECKED));
    let meters = Meters::none();
    let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
    let input = FrameIn {
        update: None,
        gear: None,
        model: &model,
        pal: LIGHT,
        page: Page::Playback,
        size,
        scroll: 0.0,
        maximized: false,
        hover: None,
        pointer: at,
        now: Instant::now(),
        pressed: None,
        dragging: None,
        focus: None,
        back: false,
        frosted: false,
        meters: &meters,
    };
    draw_frame(&mut p, &input, form.as_mut(), &mut Fx::still());
    bmp.pixels
}

/// The window's own frame draws the Device facts plainly: the field boxes of the disabled rows are painted over.
#[test]
fn the_frame_draws_the_device_facts_over_their_disabled_rows() {
    for pal in [DARK, LIGHT] {
        let model = Sample::Busy.model();
        let size = (900.0, 700.0);
        let mut bmp = Bitmap::new(size.0 as u32, size.1 as u32);
        let mut gfx = Gfx::new();
        let mut form =
            crate::dialog::form_at(&Prefs::default(), &model, 1, crate::update::UNCHECKED);
        let meters = Meters::none();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let input = FrameIn {
            update: None,
            gear: None,
            model: &model,
            pal,
            page: Page::Playback,
            size,
            scroll: 0.0,
            maximized: false,
            hover: None,
            pointer: None,
            now: Instant::now(),
            pressed: None,
            dragging: None,
            focus: None,
            back: false,
            frosted: false,
            meters: &meters,
        };
        draw_frame(&mut p, &input, Some(&mut form), &mut Fx::still());
        for id in [
            crate::dialog::FIRMWARE,
            crate::dialog::CONNECTION,
            crate::dialog::TRANSPORT,
        ] {
            let c = form.control_rect(id);
            assert!(c.w > 0.0);
            for (x, y) in [(c.x + 1.0, c.y + 1.0), (c.x + 1.0, c.bottom() - 2.0)] {
                let i = ((y as u32 * bmp.width + x as u32) * 4) as usize;
                let px = [bmp.pixels[i + 2], bmp.pixels[i + 1], bmp.pixels[i]];
                assert_eq!(px, pal.popup, "row {id}: a field box is drawn at {x},{y}");
            }
        }
    }
}

#[test]
fn the_read_only_tip_shows_over_a_control_and_never_over_the_dialog() {
    let (_, out) = render(Page::Playback, Sample::Live, LIGHT, (1100.0, 720.0));
    let at = (0..1100)
        .step_by(4)
        .flat_map(|x| (60..720).step_by(4).map(move |y| (x as f32, y as f32)))
        .find(|&(x, y)| matches!(out.hits.at(x, y), Some(Hit::Inert(_))))
        .expect("an inert control");
    assert_ne!(frame_pixels(Some(at), false), frame_pixels(None, false));
    assert_eq!(frame_pixels(Some(at), true), frame_pixels(None, true));
}

#[test]
fn the_smallest_window_draws_every_page() {
    for page in Page::ALL {
        let (_, out) = render(page, Sample::Busy, LIGHT, (760.0, 600.0));
        assert!(out.view.h > 0.0);
    }
}

#[test]
fn the_sidebar_is_one_colour_pane_and_the_page_another() {
    let (bmp, _) = render(Page::Sbx, Sample::Live, LIGHT, (1100.0, 720.0));
    let at = |x: usize, y: usize| {
        let o = (y * bmp.width as usize + x) * 4;
        [bmp.pixels[o + 2], bmp.pixels[o + 1], bmp.pixels[o]]
    };
    assert_eq!(at(5, 700), LIGHT.pane);
    assert_eq!(at(1090, 700), LIGHT.page);
    assert_eq!(at(500, 5), LIGHT.title);
}

// ---- motion, on a clock moved by hand ----

use mdshared_ui::anim::document::TIP_DELAY;
use mdshared_ui::anim::{Clock, ManualClock};

/// A window drawn frame by frame on a clock that stands still until it is moved.
struct Rig {
    bmp: Bitmap,
    gfx: Gfx,
    fx: Fx,
    clock: ManualClock,
    model: crate::model::Model,
    view: Rect,
}

impl Rig {
    fn new() -> Rig {
        Rig {
            bmp: Bitmap::new(1100, 720),
            gfx: Gfx::new(),
            fx: Fx::new(),
            clock: ManualClock::new(),
            model: Sample::Live.model(),
            view: Rect::default(),
        }
    }

    /// A frame `ms` after the last, with the pointer's hover at `hover` and no pointer; the next moment the loop
    /// wants a frame, as the app's `draw` works it out.
    fn frame(&mut self, page: Page, ms: u64, hover: Option<Hit>) -> (Option<Instant>, FrameOut) {
        self.frame_pointer(page, ms, hover, None)
    }

    /// The same with the pointer at `pointer`: the tooltip's delay counts from where it comes to rest.
    fn frame_pointer(
        &mut self,
        page: Page,
        ms: u64,
        hover: Option<Hit>,
        pointer: Option<(f32, f32)>,
    ) -> (Option<Instant>, FrameOut) {
        self.clock.advance_ms(ms);
        let now = self.clock.now();
        self.fx.anim.begin_frame(now);
        let meters = Meters::none();
        let input = FrameIn {
            update: None,
            gear: None,
            model: &self.model,
            pal: LIGHT,
            page,
            size: (1100.0, 720.0),
            scroll: 0.0,
            maximized: false,
            hover,
            pointer,
            now,
            pressed: None,
            dragging: None,
            focus: None,
            back: false,
            frosted: false,
            meters: &meters,
        };
        let mut p = Painter::new(&mut self.bmp, &mut self.gfx, 1.0);
        let out = draw_frame(&mut p, &input, None, &mut self.fx);
        self.view = out.view;
        (self.fx.wake(), out)
    }

    /// What the window does when a page is clicked: the picture of the old one is kept, then the page changes.
    fn switch(&mut self) {
        let p = Painter::new(&mut self.bmp, &mut self.gfx, 1.0);
        self.fx.begin_page(&p, self.view);
    }

    /// Frames until nothing is asked for; how many it took.
    fn settle(&mut self, page: Page) -> usize {
        for n in 1..200 {
            if self.frame(page, 16, None).0.is_none() {
                return n;
            }
        }
        panic!("it never settles");
    }
}

#[test]
fn a_window_at_rest_asks_for_no_frame_however_long_it_sleeps() {
    let mut rig = Rig::new();
    assert!(rig.frame(Page::Sbx, 0, None).0.is_none());
    assert!(rig.frame(Page::Sbx, 3_600_000, None).0.is_none());
    assert!(!rig.fx.anim.animating());
    assert!(!rig.fx.page.running());
}

#[test]
fn a_page_switch_draws_frames_then_settles_on_the_page_at_rest() {
    let mut rig = Rig::new();
    rig.frame(Page::Sbx, 0, None);
    let old = rig.bmp.pixels.clone();
    rig.switch();
    assert!(rig.fx.page.running());
    // The frame that draws the new page after the switch already blends the old one in.
    let (more, _) = rig.frame(Page::Playback, 16, None);
    assert!(more.is_some());
    let first = rig.bmp.pixels.clone();
    let (more, _) = rig.frame(Page::Playback, 80, None);
    assert!(more.is_some());
    assert_ne!(rig.bmp.pixels, first);
    assert_ne!(rig.bmp.pixels, old);
    let frames = rig.settle(Page::Playback);
    assert!((4..=40).contains(&frames), "{frames} frames");
    assert!(!rig.fx.page.running());
    // Settled, the window is exactly the page drawn with nothing in flight.
    let mut still = Rig::new();
    still.fx = Fx::still();
    still.frame(Page::Playback, 0, None);
    assert_eq!(rig.bmp.pixels, still.bmp.pixels);
}

#[test]
fn clicking_through_the_pages_quickly_never_stops_halfway() {
    let mut rig = Rig::new();
    rig.frame(Page::Sbx, 0, None);
    let mut page = Page::Sbx;
    for next in [
        Page::Equalizer,
        Page::Playback,
        Page::Mixer,
        Page::Sbx,
        Page::Lighting,
    ] {
        rig.switch();
        page = next;
        // A few frames of the one switch, then the next click arrives while it still runs.
        for _ in 0..3 {
            rig.frame(page, 16, None);
        }
        assert!(rig.fx.page.running());
    }
    rig.settle(page);
    assert!(!rig.fx.page.running());
    let mut still = Rig::new();
    still.fx = Fx::still();
    still.frame(page, 0, None);
    assert_eq!(rig.bmp.pixels, still.bmp.pixels);
}

/// The selected row's place in the animator: y relative to the list.
fn highlight_y(rig: &Rig) -> f32 {
    rig.fx.anim.get::<Rect>("nav-selected").expect("drawn").y
}

#[test]
fn the_nav_highlight_moves_down_to_its_row_without_going_back() {
    let mut rig = Rig::new();
    rig.frame(Page::Playback, 0, None);
    let from = highlight_y(&rig);
    rig.frame(Page::Equalizer, 16, None);
    let mut ys = vec![from, highlight_y(&rig)];
    for _ in 0..40 {
        if rig.frame(Page::Equalizer, 16, None).0.is_none() {
            break;
        }
        ys.push(highlight_y(&rig));
    }
    ys.push(highlight_y(&rig));
    let to = *ys.last().unwrap();
    assert!(to > from + 30.0, "{from} -> {to}");
    assert!(ys.windows(2).all(|w| w[1] >= w[0] - 1e-3), "{ys:?}");
    assert!(ys.iter().any(|&y| y > from + 1.0 && y < to - 1.0), "{ys:?}");
    // It ends on the row the page's own frame puts it on.
    let (_, out) = rig.frame(Page::Equalizer, 16, None);
    let row = out.hits.rect_of(Hit::Nav(Page::Equalizer)).unwrap();
    let first = out.hits.rect_of(Hit::Nav(Page::Playback)).unwrap();
    assert!((to - (row.y - first.y)).abs() < 1e-3);
}

#[test]
fn reduced_motion_makes_a_switch_and_the_highlight_land_at_once() {
    let mut rig = Rig::new();
    rig.fx.anim.set_system_reduced(true);
    rig.frame(Page::Sbx, 0, None);
    rig.switch();
    assert!(!rig.fx.page.running());
    let (more, out) = rig.frame(Page::Mixer, 16, Some(Hit::Nav(Page::Equalizer)));
    assert!(more.is_none());
    let row = out.hits.rect_of(Hit::Nav(Page::Mixer)).unwrap();
    let first = out.hits.rect_of(Hit::Nav(Page::Playback)).unwrap();
    assert!((highlight_y(&rig) - (row.y - first.y)).abs() < 1e-3);
    // And the same picture as a window that never animates.
    let mut still = Rig::new();
    still.fx = Fx::still();
    still.frame(Page::Mixer, 0, Some(Hit::Nav(Page::Equalizer)));
    assert_eq!(rig.bmp.pixels, still.bmp.pixels);
}

#[test]
fn hovering_a_nav_row_fades_in_and_the_toast_rises_and_goes() {
    let mut rig = Rig::new();
    rig.frame(Page::Sbx, 0, None);
    let rest = rig.bmp.pixels.clone();
    rig.frame(Page::Sbx, 16, Some(Hit::Nav(Page::Mixer)));
    let (more, _) = rig.frame(Page::Sbx, 32, Some(Hit::Nav(Page::Mixer)));
    assert!(more.is_some());
    let mid = rig.bmp.pixels.clone();
    assert_ne!(mid, rest);
    rig.settle(Page::Sbx);
    assert_ne!(rig.bmp.pixels, mid);
    // The toast: in over 167 ms, out over 167 ms, then nothing to wait for.
    let until = rig.clock.now() + crate::fx::TOAST_FOR;
    rig.fx
        .announce(Toast::plain("Status read from the G6."), until);
    assert!(rig.frame(Page::Sbx, 16, None).0.is_some());
    // Frames until its entrance has played; its own time is then the next wake.
    let mut due = None;
    for _ in 0..30 {
        due = rig.frame(Page::Sbx, 16, None).0;
        if due == Some(until) {
            break;
        }
    }
    assert_eq!(due, Some(until), "the toast's time is the next wake");
    let shown = rig.bmp.pixels.clone();
    rig.fx.toasts.hide_all();
    assert!(rig.frame(Page::Sbx, 16, None).0.is_some());
    rig.settle(Page::Sbx);
    assert_ne!(rig.bmp.pixels, shown);
    assert!(rig.fx.toasts.is_empty());
}

#[test]
fn a_tip_waits_for_the_pointer_to_rest_and_not_after_a_press() {
    let mut rig = Rig::new();
    let (_, out) = rig.frame(Page::Playback, 0, None);
    let (_, r) = out
        .hits
        .iter()
        .find(|(h, _)| matches!(h, Hit::Inert(_)))
        .expect("a read-only control to rest on");
    let at = (r.cx(), r.cy());
    let t0 = rig.clock.now();
    let ms = TIP_DELAY.as_millis() as u64;
    rig.frame_pointer(Page::Playback, 0, None, Some(at));
    assert!(rig.fx.tip.shown().is_none());
    assert_eq!(rig.fx.tip.deadline(), Some(t0 + TIP_DELAY));
    // A move on the same control starts the wait again: it counts from the pointer coming to rest.
    let moved = (at.0 + 2.0, at.1);
    rig.frame_pointer(Page::Playback, 300, None, Some(moved));
    assert_eq!(
        rig.fx.tip.deadline(),
        Some(t0 + Duration::from_millis(300) + TIP_DELAY)
    );
    rig.frame_pointer(Page::Playback, ms - 1, None, Some(moved));
    assert!(rig.fx.tip.shown().is_none(), "not a moment early");
    rig.frame_pointer(Page::Playback, 1, None, Some(moved));
    assert_eq!(rig.fx.tip.shown().map(|o| o.anchor), Some(r));
    // Pressed: it goes, and it stays away while the pointer rests on that control.
    rig.fx.tip.press(Some(r));
    rig.frame_pointer(Page::Playback, 16, None, Some(moved));
    assert!(rig.fx.tip.shown().is_none());
    rig.frame_pointer(Page::Playback, 4 * ms, None, Some(moved));
    assert!(rig.fx.tip.shown().is_none());
    // Away from it and back: it waits the whole delay again.
    rig.frame_pointer(Page::Playback, 16, None, Some((5.0, 400.0)));
    rig.frame_pointer(Page::Playback, 16, None, Some(at));
    assert!(rig.fx.tip.shown().is_none());
    rig.frame_pointer(Page::Playback, ms, None, Some(at));
    assert!(rig.fx.tip.shown().is_some());
}

#[test]
fn toasts_expire_and_the_window_sleeps_when_nothing_moves() {
    let mut rig = Rig::new();
    rig.frame(Page::Sbx, 0, None);
    let t0 = rig.clock.now();
    let until = t0 + crate::fx::TOAST_FOR;
    rig.fx
        .announce(Toast::about(Setting::Sbx, "SBX turned on."), until);
    let mut due = None;
    for _ in 0..30 {
        due = rig.frame(Page::Sbx, 16, None).0;
        if due == Some(until) {
            break;
        }
    }
    assert_eq!(due, Some(until));
    // Its time comes: it goes, its exit plays, and then nothing waits at all.
    rig.clock
        .advance_ms(crate::fx::TOAST_FOR.as_millis() as u64);
    assert!(rig.fx.toasts.tick(rig.clock.now()));
    let frames = rig.settle(Page::Sbx);
    assert!(frames < 30, "{frames} frames");
    assert!(rig.fx.toasts.is_empty());
    assert!(rig.frame(Page::Sbx, 16, None).0.is_none());
}

/// Every tip of the frame: the text over the middle of each region that has one.
fn tips(out: &FrameOut) -> Vec<String> {
    out.hits
        .iter()
        .filter_map(|(_, r)| out.hits.tip_at(r.cx(), r.cy()).map(|(_, t)| t.to_string()))
        .collect()
}

/// What Direct Mode, SPDIF-Out Direct Mode and the speaker setup are is said by a tip over the label (and over the
/// switch), not by a paragraph printed under the rows.
#[test]
fn the_signal_path_and_the_speaker_setup_explain_themselves_in_tips() {
    let (_, out) = render_at(Page::Playback, Sample::Busy, DARK, (1180.0, 1400.0), 0.0);
    let tips = tips(&out);
    let count = |start: &str| tips.iter().filter(|t| t.starts_with(start)).count();
    // The label and the switch of each (a row of its own now, one control column).
    assert_eq!(count(pages::DIRECT_HELP), 2, "{tips:?}");
    assert_eq!(count("Passes the stream to the optical output"), 2);
    // The heading and both rows of the speaker setup.
    assert_eq!(count("Windows' speaker setup of the G6"), 3);
    // The switch still writes: the tip rides on its region, it does not replace it.
    let direct = out
        .hits
        .iter()
        .find(|(h, _)| matches!(h, Hit::Set(Setting::DirectMode, _)))
        .expect("the Direct Mode switch");
    assert_eq!(
        out.hits
            .tip_at(direct.1.cx(), direct.1.cy())
            .map(|(_, t)| t),
        Some(pages::DIRECT_HELP)
    );
}

/// On macOS only the selected input has a volume. With the mixer read, the others say they are not selected (by the
/// tip of their row) and the Mixer has a strip for the selected one alone; with no mixer, or no input's volume
/// read, nothing is known and no input claims to be unselected.
#[test]
fn macos_names_the_unselected_inputs_only_when_the_selection_is_known() {
    let unselected = "macOS sets the volume of the selected input only.";
    let mut m = Sample::Busy.model();
    m.os = crate::os::Os::MACOS;
    let draw = |m: &Model, page| {
        render_model(
            m,
            page,
            DARK,
            (1180.0, 1400.0),
            0.0,
            &Meters::none(),
            Instant::now(),
        )
        .1
    };
    // Line In (index 2) selected: the only input with a volume.
    let mx = m.mixer.as_mut().unwrap();
    for (i, s) in mx.recording.iter_mut().enumerate() {
        if i != 2 {
            s.volume = None;
            s.db = None;
        }
    }
    let rec = draw(&m, Page::Microphone);
    assert!(
        tips(&rec).iter().any(|t| t == unselected),
        "{:?}",
        tips(&rec)
    );
    let mixer = draw(&m, Page::Mixer);
    let strips: Vec<Setting> = mixer
        .hits
        .iter()
        .filter_map(|(h, _)| match h {
            Hit::Slide(s @ Setting::RecordingVolume(_)) => Some(s),
            _ => None,
        })
        .collect();
    assert_eq!(strips, [Setting::RecordingVolume(2)]);
    // No volume read at all, or no mixer: no input is called unselected.
    let none_read = m.mixer.clone().map(|mut v| {
        v.recording[2].volume = None;
        v
    });
    for mixer in [none_read, None] {
        let mut m = m.clone();
        m.mixer = mixer;
        let rec = draw(&m, Page::Microphone);
        assert!(!tips(&rec).iter().any(|t| t == unselected));
    }
}

/// A frosted list over the Mixer's moving meters: its blurred copy is taken at the first frame and never again while
/// the levels move or the pointer does, and once more when the app says the page under it changed. The plain list
/// takes none.
#[test]
fn a_frosted_list_blurs_the_page_once_not_at_every_frame() {
    let mut model = Sample::Busy.model();
    model.os = crate::os::Os::WINDOWS;
    let size = (1180.0, 780.0);
    let taken = |frosted: bool| {
        let mut bmp = Bitmap::new(size.0 as u32, size.1 as u32);
        let mut gfx = Gfx::new();
        let mut fx = Fx::still();
        let start = Instant::now();
        let meters = Meters::busy(start);
        let over = Rect::new(300.0, 120.0, 200.0, 28.0);
        fx.menu = Some(crate::fx::choices(
            crate::intent::Setting::EqPreset,
            &model,
            over,
            frosted,
        ));
        let mut draw = |fx: &mut Fx, ms: u64| {
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            let input = FrameIn {
                update: None,
                gear: None,
                model: &model,
                pal: DARK,
                page: Page::Mixer,
                size,
                scroll: 0.0,
                maximized: false,
                hover: None,
                pointer: None,
                now: start + Duration::from_millis(ms),
                pressed: None,
                dragging: None,
                focus: None,
                back: false,
                frosted,
                meters: &meters,
            };
            draw_frame(&mut p, &input, None, fx);
        };
        for i in 0..6 {
            draw(&mut fx, i * 400);
            if let Some(m) = &mut fx.menu {
                m.pointer(320.0, 180.0 + i as f32 * 20.0);
            }
        }
        let steady = fx.menu.as_ref().map(|m| m.glass_taken());
        if let Some(m) = &mut fx.menu {
            m.under_changed();
        }
        draw(&mut fx, 3000);
        (steady, fx.menu.as_ref().map(|m| m.glass_taken()))
    };
    assert_eq!(taken(true), (Some(1), Some(2)));
    assert_eq!(taken(false), (Some(0), Some(0)));
}

/// The row under the pointer, and the one the arrow keys are on, stand out from how they look at rest as much on a
/// frosted list as on the plain one, in both themes, drawn as the window draws them.
#[test]
fn the_row_under_the_pointer_shows_on_a_frosted_list() {
    let mut model = Sample::Busy.model();
    model.os = crate::os::Os::WINDOWS;
    let step = |pal: mdshared_ui::theme::Palette, frosted: bool, keys: bool| {
        let mut bmp = Bitmap::new(1180, 780);
        let mut gfx = Gfx::new();
        let mut fx = Fx::still();
        let meters = Meters::none();
        fx.menu = Some(crate::fx::choices(
            crate::intent::Setting::DacFilter,
            &model,
            Rect::new(400.0, 300.0, 200.0, 28.0),
            frosted,
        ));
        let mut grey = |fx: &mut Fx, at: (usize, usize)| {
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            let input = FrameIn {
                update: None,
                gear: None,
                model: &model,
                pal,
                page: Page::Equalizer,
                size: (1180.0, 780.0),
                scroll: 0.0,
                maximized: false,
                hover: None,
                pointer: None,
                now: Instant::now(),
                pressed: None,
                dragging: None,
                focus: None,
                back: false,
                frosted,
                meters: &meters,
            };
            draw_frame(&mut p, &input, None, fx);
            i32::from(bmp.pixels[(at.1 * 1180 + at.0) * 4])
        };
        grey(&mut fx, (0, 0));
        // Right of the labels, in the first row.
        let list = fx.menu.as_ref().expect("a list").rect();
        let at = (list.right() as usize - 12, list.y as usize + 22);
        let rest = grey(&mut fx, at);
        let list = fx.menu.as_mut().expect("a list");
        assert!(if keys {
            list.highlight(0)
        } else {
            list.pointer(at.0 as f32, at.1 as f32)
        });
        (grey(&mut fx, at) - rest).abs()
    };
    for (pal, keys) in [(LIGHT, false), (DARK, false), (LIGHT, true), (DARK, true)] {
        let (plain, frosted) = (step(pal, false, keys), step(pal, true, keys));
        assert!(plain >= 12, "the plain list's row: {plain}");
        assert!((plain - frosted).abs() <= 3, "{plain} and {frosted}");
    }
}

/// Where the fill of a highlighted row is lost on what the list shows through, the toolkit marks the keyboard's row with
/// a line. The pointer's row never gets one.
#[test]
fn only_the_keyboards_row_is_marked_by_a_line() {
    let model = Sample::Busy.model();
    let area = Rect::new(0.0, 0.0, 400.0, 400.0);
    let drawn = |under: u8, keyboard: bool| {
        let mut bmp = Bitmap::new(400, 400);
        let mut gfx = Gfx::new();
        let mut m = crate::fx::choices(
            crate::intent::Setting::DacFilter,
            &model,
            Rect::new(20.0, 20.0, 200.0, 28.0),
            true,
        );
        let pal = crate::fx::list_pal(&DARK, &m);
        for _ in 0..2 {
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            p.fill(area, [under; 3]);
            m.draw_in(&mut p, &pal, area);
            if !keyboard {
                m.pointer(60.0, 70.0);
            } else if m.chosen().is_none() {
                m.step(true);
            }
        }
        (m.chosen(), bmp.pixels)
    };
    // The same row in both, so only the line can differ; over some grey the fill is lost and there is one.
    let mut lines = 0;
    for under in (40..=160u8).step_by(8) {
        let (keys, pointer) = (drawn(under, true), drawn(under, false));
        assert!(keys.0.is_some() && keys.0 == pointer.0);
        lines += usize::from(keys.1 != pointer.1);
    }
    assert!(lines > 0, "the keyboard's row is marked somewhere");
}

/// A frosted list opened while the page still moves ends on the page at rest: it is blurred anew until that is there,
/// and then no more. So for a page switch; a scroll that glides and a dialog that fades move by the same animator.
#[test]
fn a_frosted_list_follows_a_page_that_still_moves() {
    let mut rig = Rig::new();
    rig.frame(Page::Playback, 0, None);
    rig.switch();
    rig.frame(Page::Equalizer, 16, None);
    let list = |rig: &Rig| {
        crate::fx::choices(
            crate::intent::Setting::DacFilter,
            &rig.model,
            Rect::new(400.0, 200.0, 200.0, 28.0),
            true,
        )
    };
    rig.fx.menu = Some(list(&rig));
    rig.frame(Page::Equalizer, 16, None);
    assert!(rig.fx.page.running(), "opened in the middle of it");
    rig.settle(Page::Equalizer);
    let taken = |rig: &Rig| rig.fx.menu.as_ref().expect("a list").glass_taken();
    let (moved, blurs) = (rig.bmp.pixels.clone(), taken(&rig));
    for _ in 0..3 {
        rig.frame(Page::Equalizer, 400, None);
    }
    assert_eq!(taken(&rig), blurs, "at rest nothing is blurred again");
    // The same list opened on the page at rest.
    rig.fx.menu = Some(list(&rig));
    rig.settle(Page::Equalizer);
    assert!(
        rig.bmp.pixels == moved,
        "nothing of the switch is left in it"
    );
}
