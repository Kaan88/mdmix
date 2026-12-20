//! Tests of the keyboard: what Tab reaches on every page, the arrow keys in a choice and a list, the keys of what a
//! control opens, the ring, and where the focus goes when its control is gone.

use super::*;
use crate::os::Os;
use crate::sample::Sample;
use keys::KeyName as K;

/// The regions the keyboard doesn't get to by design: the caption buttons, which the system's own keys do (Alt+F4,
/// Win+Up, Win+Down). A handle on the EQ curve is its band's slider, which is checked instead.
const POINTER_ONLY: [Hit; 3] = [Hit::Min, Hit::Max, Hit::Close];

const SAMPLES: [Sample; 5] = [
    Sample::Live,
    Sample::Busy,
    Sample::Away,
    Sample::Reading,
    Sample::Cached,
];

/// The window tall enough that nothing is scrolled out of view, drawn for its hits alone.
pub(super) fn draw_all(app: &mut App) {
    draw_sized(app, 0.0, (1180.0, 4000.0), Bitmap::new(1, 1));
}

pub(super) fn app_on(page: Page, sample: Sample) -> (App, Receiver<Cmd>) {
    let (mut app, rx) = test_app();
    app.model = sample.model();
    app.model.os = Os::WINDOWS;
    app.page = page;
    draw_all(&mut app);
    (app, rx)
}

pub(super) fn press(app: &mut App, key: K) {
    assert!(!app.key_down(Some(&key), None, false), "nothing closes");
}

pub(super) fn hold(app: &mut App, key: K) {
    for _ in 0..10 {
        assert!(!app.key_down(Some(&key), None, true));
    }
}

/// The page with every kind of control live: Smart Volume on (its mode is a dropdown then), an effect with a period,
/// saved colours and profiles.
pub(super) fn full(page: Page) -> (App, Receiver<Cmd>) {
    let (mut app, rx) = app_on(page, Sample::Busy);
    fill(&mut app);
    app.model.effect = Some(Effect::Pulsate);
    draw_all(&mut app);
    (app, rx)
}

fn fill(app: &mut App) {
    if let Some(sbx) = &mut app.model.status.sbx {
        sbx[3].enabled = Some(true);
    }
    app.model.saved.swatches = vec![[1, 2, 3], [255, 0, 0]];
    app.model.saved.profiles = [("One", 1), ("Two", 2)]
        .map(|(name, red)| g6_device::lighting_store::LightingProfile {
            name: name.into(),
            rgb: Some([red, 2, 3]),
            ..Default::default()
        })
        .into();
}

/// A click on the control called `f`, on a part of it that is its own.
pub(super) fn click(app: &mut App, f: Focus) {
    let s = app.hits.focused(f).expect("a control to click");
    let (x, y) = (0..20)
        .flat_map(|i| (0..20).map(move |j| (i as f32 / 20.0 + 0.02, j as f32 / 20.0 + 0.02)))
        .map(|(i, j)| (s.rect.x + i * s.rect.w, s.rect.y + j * s.rect.h))
        .find(|&(x, y)| app.hits.at(x, y) == Some(s.hit))
        .expect("a part of it to press");
    app.pressed_at(x, y);
    assert!(!app.released_at(x, y));
}

/// The settings written since the last look.
pub(super) fn written(rx: &Receiver<Cmd>) -> Vec<(Setting, Val)> {
    rx.try_iter()
        .filter_map(|c| match c {
            Cmd::Write(w) => Some((w.setting, w.val)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_repeat_cannot_take_over_a_slider_gesture() {
    let (mut app, rx) = app_on(Page::Playback, Sample::Busy);
    let s = Setting::MasterVolume;
    press(&mut app, K::End);
    app.intent(s, Val::Int(31), Phase::Drag);
    assert_eq!(written(&rx), [(s, Val::Int(31))]);
    app.focus = Some(Focus::Slide(s));

    hold(&mut app, K::End);
    assert_eq!(s.current(&app.desk.shown(&app.model)), Some(Val::Int(31)));
    assert!(written(&rx).is_empty());
}

#[test]
fn keys_held_elsewhere_do_not_edit_the_picker_or_settings() {
    let (mut app, rx) = app_on(Page::Lighting, Sample::Busy);
    app.model.colour = Some([80, 100, 120]);
    press(&mut app, K::Down);
    click(&mut app, Focus::Open(Setting::Colour));
    let initial = app.fx.pick.as_ref().unwrap().colour();
    hold(&mut app, K::Down);
    assert_eq!(app.fx.pick.as_ref().unwrap().colour(), initial);
    assert!(written(&rx).is_empty());

    app.model.os.autostart = false;
    app.prefs.theme = Theme::from_index(0);
    app.open_dialog(0);
    draw_all(&mut app);
    assert!(app.dialog.as_ref().unwrap().focus_in_list());
    let theme = app.prefs.theme;
    press(&mut app, K::Right);
    for _ in 0..10 {
        if app.dialog.as_ref().unwrap().focus_id() == Some(dialog::THEME) {
            break;
        }
        press(&mut app, K::Tab);
    }
    assert_eq!(app.dialog.as_ref().unwrap().focus_id(), Some(dialog::THEME));
    hold(&mut app, K::Right);
    assert_eq!(app.prefs.theme, theme);
    app.key_up(Some(&K::Right));
    press(&mut app, K::Right);
    assert_ne!(app.prefs.theme, theme);
}

#[test]
fn settings_shortcut_releases_the_mouse_slider_and_redraws() {
    let (mut app, rx) = app_on(Page::Playback, Sample::Busy);
    app.model.os.autostart = false;
    let s = Setting::MasterVolume;
    let rect = app.hits.rect_of(Hit::Slide(s)).unwrap();
    app.pressed_at(rect.x + rect.w * 0.31, rect.cy());
    assert!(app.capture.is_some());
    app.pointer_moved(rect.x + rect.w * 0.63, rect.cy());
    let last = s.current(&app.desk.shown(&app.model)).unwrap();
    assert_eq!(written(&rx).len(), 1);
    let redraws = app.redraws.get();
    app.mods.ctrl = true;
    press(&mut app, K::Char(','));
    assert!(app.dialog.is_some() && app.capture.is_none());
    assert!(app.redraws.get() > redraws);
    app.pointer_moved(rect.x + rect.w * 0.85, rect.cy());
    assert_eq!(written(&rx), [(s, last)]);
}

#[test]
fn settings_shortcut_redraws_without_an_autostart_read_or_drag() {
    let (mut app, _) = test_app();
    app.model.os.autostart = false;
    let redraws = app.redraws.get();
    app.mods.ctrl = true;
    press(&mut app, K::Char(','));
    assert!(app.dialog.is_some());
    assert!(app.redraws.get() > redraws);
}

#[test]
fn restored_focus_redraws_the_ring() {
    let (mut app, _) = app_on(Page::Playback, Sample::Busy);
    let focus = Focus::Slide(Setting::MasterVolume);
    app.place = Some(app.hits.place(focus).unwrap());
    app.lost = true;
    let redraws = app.redraws.get();
    app.settle_focus();
    assert_eq!(app.focus, Some(focus));
    assert!(app.redraws.get() > redraws);
}

#[test]
fn wheel_beside_a_list_clears_its_press_and_redraws_a_page_that_cannot_scroll() {
    let (mut app, _) = app_on(Page::Playback, Sample::Busy);
    app.open_menu(Setting::DacFilter);
    assert!(app.fx.menu.is_some());
    assert_eq!(app.max_scroll, 0.0);
    app.menu_down = true;
    let redraws = app.redraws.get();
    app.wheel_beside_menu(WHEEL_LINE);
    assert!(app.fx.menu.is_none() && !app.menu_down);
    assert!(app.redraws.get() > redraws);
}

#[test]
fn a_settings_sync_preserves_a_pressed_toggle() {
    let (mut app, _) = test_app();
    app.model.os.autostart = false;
    let id = crate::update::view::CHECK_UPDATES;
    let page = dialog::pages(&app.prefs, &app.model, &app.updates.result).len() - 1;
    app.open_dialog(page);
    draw_all(&mut app);
    let f = app.dialog.as_mut().unwrap();
    let r = f.control_rect(id);
    assert!(r.w > 0.0 && r.h > 0.0);
    f.press(r.cx(), r.cy(), Mods::default(), 1);
    app.sync_dialog();
    let outcome = app.dialog.as_mut().unwrap().release(r.cx(), r.cy());
    assert!(matches!(outcome, Outcome::Changed { id: changed, .. } if changed == id));
}

/// Everything Tab stops at, and what the arrow keys reach from there, by pressing the keys.
fn reached(app: &mut App) -> Vec<Focus> {
    (app.focus, app.place) = (None, None);
    let mut out = Vec::new();
    let mut first = None;
    for _ in 0..200 {
        press(app, K::Tab);
        let at = app.focus.expect("Tab always lands on something");
        if first.is_none() {
            first = Some(at);
        } else if first == Some(at) {
            return out;
        }
        out.push(at);
        if app.hits.group_of(at).len() > 1 {
            press(app, K::Home);
            let next = if matches!(at, Focus::Nav(_)) {
                K::Down
            } else {
                K::Right
            };
            loop {
                let f = app.focus.unwrap();
                if !out.contains(&f) {
                    out.push(f);
                }
                press(app, next.clone());
                if app.focus == Some(f) {
                    break;
                }
            }
        }
    }
    panic!("Tab never came round: {out:?}");
}

/// Every region a click acts on is one the keyboard reaches: on each page, in each state of the G6, on each system,
/// with each gear open, with saved lighting, and opened from the Signal chain. A new control that is drawn without
/// a way in for the keyboard fails here (or, with a new kind of `Hit`, in `Focus::of`, which has no wildcard).
#[test]
fn every_control_of_every_page_is_reached_by_the_keyboard() {
    let check = |app: &mut App, what: &str| {
        draw_all(app);
        let got = reached(app);
        for (hit, r) in app.hits.iter().collect::<Vec<_>>() {
            if !hit.acts() || POINTER_ONLY.contains(&hit) {
                continue;
            }
            if let Hit::Handle(s) = hit {
                assert!(got.contains(&Focus::Slide(s)), "{what}: {hit:?}");
                continue;
            }
            // The control there, not another one with the same click.
            let f = app.hits.stop_at(r.cx(), r.cy());
            let f = f.or_else(|| app.hits.stop_at(r.x + 1.0, r.y + 1.0));
            assert!(
                f.is_some_and(|f| got.contains(&f)),
                "{what}: {hit:?} at {r:?} is out of the keyboard's reach: {got:?}"
            );
        }
        // And nothing that does nothing.
        for f in &got {
            assert!(app.hits.focused(*f).is_some_and(|s| s.hit.acts()));
        }
    };
    let (mut with_update, _) = full(Page::Mixer);
    with_update
        .updates
        .checked(Ok(Some(update_offer())), Instant::now(), true);
    check(&mut with_update, "update banner");
    for (os, samples) in [
        (Os::WINDOWS, &SAMPLES[..]),
        (Os::MACOS, &SAMPLES[..2]),
        (Os::LINUX, &SAMPLES[..2]),
    ] {
        for &sample in samples {
            for page in Page::ALL {
                let (mut app, rx) = app_on(page, sample);
                app.model.os = os;
                fill(&mut app);
                let gears = match page {
                    Page::Playback | Page::Microphone => crate::model::OS_ENDPOINTS as u8,
                    _ => 0,
                };
                for gear in std::iter::once(None).chain((0..gears).map(Some)) {
                    app.gear = gear;
                    check(
                        &mut app,
                        &format!("{} {sample:?} {page:?} {gear:?}", os.name),
                    );
                }
                app.from_stage = Some((page, 0));
                check(&mut app, &format!("{} {page:?} from a stage", os.name));
                // An effect running brings its own controls to life.
                app.model.effect = Some(Effect::Pulsate);
                check(&mut app, &format!("{} {page:?} pulsating", os.name));
                assert!(rx.try_recv().is_err(), "walking about writes nothing");
            }
        }
    }
}

/// What a press left behind: the commands sent and everything of the window it can change.
fn outcome(app: &App, rx: &Receiver<Cmd>) -> String {
    let cmds: Vec<Cmd> = rx.try_iter().collect();
    let menu = app.fx.menu.as_ref().map(|m| m.items.len());
    let effect = (app.model.effect, app.model.effect_period);
    let open = (menu, app.fx.pick.is_some(), app.dialog.is_some(), app.gear);
    let saved = app.model.saved.to_text();
    let said = toasts(app);
    format!(
        "{cmds:?} {:?} {open:?} {effect:?} {saved:?} {said:?}",
        app.page
    )
}

/// The keys do what a click does: for each stop of each page, Enter on it and a click on it (for a choice, an arrow and
/// a click on the segment beside) send the same commands and leave the window the same.
#[test]
fn the_keys_do_what_a_click_does_on_every_stop() {
    let mut seen = Vec::new();
    for page in Page::ALL {
        let open = || {
            let (mut app, rx) = full(page);
            app.from_stage = (page != Page::Chain).then_some((page, 0));
            // No sound is played in the tests; with one playing, each test button says so.
            (app.sounding, app.speaker_testing) = (true, true);
            draw_all(&mut app);
            (app, rx)
        };
        let (app, rx) = open();
        let untouched = outcome(&app, &rx);
        let stops = app.hits.tab_order(None).into_iter().flat_map(|s| {
            let group = app.hits.group_of(s.focus);
            if group.is_empty() { vec![s] } else { group }
        });
        for f in stops.map(|s| s.focus) {
            let ((mut keyed, krx), (mut clicked, crx)) = (open(), open());
            keyed.focus = Some(f);
            seen.push(f);
            if let Some(s) = f.slider() {
                press(&mut keyed, K::Left);
                press(&mut keyed, K::Right);
                assert!(written(&krx).iter().any(|(of, _)| *of == s), "{f:?}");
                continue;
            }
            if let Some(s) = f.choice() {
                let hits = keyed.hits.choice(f).unwrap().to_vec();
                let now = Hit::Set(s, s.current(&keyed.model).unwrap());
                let at = hits.iter().position(|h| *h == now).unwrap();
                let (key, to) = match at {
                    0 => (K::Right, 1),
                    _ => (K::Left, at - 1),
                };
                press(&mut keyed, key);
                let bar = clicked.hits.focused(f).unwrap().rect;
                let beside = |(h, r): &(Hit, Rect)| *h == hits[to] && bar.contains(r.cx(), r.cy());
                let (_, r) = clicked.hits.iter().find(beside).unwrap();
                clicked.pressed_at(r.cx(), r.cy());
                clicked.released_at(r.cx(), r.cy());
            } else {
                press(&mut keyed, K::Enter);
                click(&mut clicked, f);
            }
            let by_key = outcome(&keyed, &krx);
            assert_eq!(by_key, outcome(&clicked, &crx), "{page:?} {f:?}");
            // Both did something, but for the entry of the page that is open already.
            let idle = f == Focus::Nav(page);
            assert_eq!(by_key == untouched, idle, "{page:?} {f:?}: {by_key}");
        }
    }
    for f in [
        Focus::Side(Side::Output),
        Focus::Side(Side::Mute),
        Focus::Side(Side::Volume),
        Focus::Open(Setting::SmartMode),
        Focus::Pick(Setting::EffectPeriod, 0, 1),
        Focus::Pick(Setting::Colour, 1, 0),
        Focus::Back,
        Focus::Settings,
        Focus::Refresh,
        Focus::Gear(0),
    ] {
        assert!(seen.contains(&f), "{f:?}");
    }
}

/// The order is the one the eye goes in: the sidebar's output, mute, volume and pages, the banner, the page, the title
/// row's button; and Shift+Tab is the same the other way round.
#[test]
fn tab_goes_through_the_window_from_the_sidebar_to_the_title_row() {
    let (mut app, _rx) = app_on(Page::Playback, Sample::Busy);
    let there = order(&app);
    assert_eq!(
        there[..5],
        [
            Focus::Side(Side::Output),
            Focus::Side(Side::Mute),
            Focus::Side(Side::Volume),
            Focus::Nav(Page::Playback),
            // The page's own, though the setting is the sidebar's too.
            Focus::Choice(Setting::Output),
        ]
    );
    assert_eq!(there.last(), Some(&Focus::Settings));
    let mut back = Vec::new();
    for _ in 0..there.len() {
        app.mods.shift = true;
        press(&mut app, K::Tab);
        back.push(app.focus.unwrap());
    }
    back.reverse();
    assert_eq!(back, there);
    // With the G6 away the banner's button comes before the page, and what is out of use is passed over.
    let (app, _rx) = app_on(Page::Playback, Sample::Away);
    let away = order(&app);
    let nav = away
        .iter()
        .position(|f| *f == Focus::Nav(Page::Playback))
        .unwrap();
    assert_eq!(away[nav + 1], Focus::Retry);
    assert!(!away.contains(&Focus::Choice(Setting::Output)), "{away:?}");
}

/// Left and Right on a choice are a click on the segment beside: one write for a press, none for the repeats of a held
/// key, none past the ends. The output is the one that matters most, in the sidebar and on its page.
#[test]
fn the_arrows_change_a_choice_once_for_each_press() {
    for f in [Focus::Side(Side::Output), Focus::Choice(Setting::Output)] {
        let (mut app, rx) = app_on(Page::Playback, Sample::Busy);
        assert_eq!(Setting::Output.current(&app.model), Some(Val::Int(1)));
        app.focus = Some(f);
        press(&mut app, K::Right);
        assert!(
            written(&rx).is_empty(),
            "already at the last: no going round"
        );
        press(&mut app, K::Left);
        assert_eq!(written(&rx), [(Setting::Output, Val::Int(0))]);
        hold(&mut app, K::Left);
        draw_all(&mut app);
        hold(&mut app, K::Left);
        hold(&mut app, K::Right);
        assert!(written(&rx).is_empty(), "a held key writes once");
        assert_eq!(app.focus, Some(f), "and stays");
        // Enter and Space are for buttons; the keys that scroll are still the page's.
        press(&mut app, K::Enter);
        press(&mut app, K::Space);
        for key in [K::Up, K::Down, K::Home, K::End, K::PageDown] {
            assert!(!app.focus_key(Some(&key), false), "{key:?} scrolls");
        }
        assert!(written(&rx).is_empty());
        // From the value shown, the pending one, with no frame between.
        press(&mut app, K::Right);
        assert_eq!(written(&rx), [(Setting::Output, Val::Int(1))]);
    }
}

/// Every segmented choice of every page goes to its neighbour from where it is drawn to be.
#[test]
fn every_choice_moves_to_its_neighbour() {
    let mut seen = Vec::new();
    for page in Page::ALL {
        let (app, _rx) = app_on(page, Sample::Busy);
        for f in order(&app) {
            let Some(s) = f.choice() else { continue };
            let (mut app, rx) = app_on(page, Sample::Busy);
            let segments = app.hits.choice(f).expect("its segments").to_vec();
            let was = s.current(&app.model).expect("a value that was read");
            let at = segments
                .iter()
                .position(|h| *h == Hit::Set(s, was))
                .unwrap_or_else(|| panic!("{s:?} {was:?} is not in {segments:?}"));
            app.focus = Some(f);
            let (key, to) = if at + 1 < segments.len() {
                (K::Right, at + 1)
            } else {
                (K::Left, at - 1)
            };
            press(&mut app, key);
            let now = s.current(&app.desk.shown(&app.model));
            assert_eq!(now.map(|v| Hit::Set(s, v)), Some(segments[to]), "{s:?}");
            assert!(rx.try_recv().is_ok(), "{s:?}");
            seen.push(s);
        }
    }
    for s in [
        Setting::MicBoost,
        Setting::DecoderMode,
        Setting::SpeakerSetup,
        Setting::Effect,
    ] {
        assert!(seen.contains(&s), "{s:?} in {seen:?}");
    }
}

/// A dropdown: Enter or Space opens it with the choice that is set highlighted, the arrows move, Enter picks, Escape
/// closes, and the keyboard is on the dropdown again. A held key does each once.
#[test]
fn a_dropdown_is_opened_moved_in_picked_from_and_closed_by_the_keys() {
    let s = Setting::DacFilter;
    let f = Focus::Open(s);
    for key in [K::Enter, K::Space] {
        let (mut app, rx) = app_on(Page::Playback, Sample::Busy);
        let options = s.options_in(&app.model);
        let was = s.current(&app.model).unwrap();
        let at = options.iter().position(|(_, v)| *v == was).unwrap();
        app.focus = Some(f);
        press(&mut app, key.clone());
        hold(&mut app, key.clone());
        let m = app.fx.menu.as_ref().expect("open, and still open");
        assert_eq!(m.chosen(), Some(Hit::Set(s, was)), "the current choice");
        // Escape closes it, and only it.
        press(&mut app, K::Escape);
        hold(&mut app, K::Escape);
        assert!(app.fx.menu.is_none());
        assert_eq!(app.focus, Some(f));
        assert!(written(&rx).is_empty());
        // Another choice.
        press(&mut app, K::Enter);
        press(&mut app, K::Down);
        let to = options[(at + 1) % options.len()].1;
        press(&mut app, key.clone());
        hold(&mut app, key.clone());
        assert!(app.fx.menu.is_none());
        assert_eq!(written(&rx), [(s, to)]);
        assert_eq!(app.focus, Some(f));
        // Home and End go to the ends of the list.
        press(&mut app, K::Enter);
        press(&mut app, K::End);
        let last = options.last().unwrap().1;
        assert_eq!(
            app.fx.menu.as_ref().unwrap().chosen(),
            Some(Hit::Set(s, last))
        );
        press(&mut app, K::Home);
        assert_eq!(
            app.fx.menu.as_ref().unwrap().chosen(),
            Some(Hit::Set(s, options[0].1))
        );
        // Tab closes it too, and stays.
        press(&mut app, K::Tab);
        assert!(app.fx.menu.is_none());
        assert_eq!(app.focus, Some(f));
    }
    // Opened with the pointer and closed with a key, the keyboard is on it all the same.
    let (mut app, _rx) = app_on(Page::Playback, Sample::Busy);
    let r = app.hits.focused(f).unwrap().rect;
    app.pressed_at(r.cx(), r.cy());
    app.released_at(r.cx(), r.cy());
    assert!(app.fx.menu.is_some());
    assert_eq!(app.focus, None);
    press(&mut app, K::Escape);
    assert_eq!((app.focus, app.ringed()), (Some(f), Some(f)));
    // Opened with a key and left with the pointer, nothing is left for the keys to press unseen.
    press(&mut app, K::Enter);
    app.pressed_at(2.0, 3000.0);
    assert!(app.fx.menu.is_none());
    assert_eq!(app.focus, None);
    press(&mut app, K::Enter);
    assert!(app.fx.menu.is_none());
}

/// The sidebar's list: Up and Down move along the pages and open nothing, Enter opens one, and the keyboard stays on
/// its entry, from which Tab goes into the page.
#[test]
fn the_pages_list_is_walked_with_the_arrows_and_opened_with_enter() {
    let (mut app, rx) = app_on(Page::Sbx, Sample::Busy);
    let pages: Vec<Focus> = Page::ALL.iter().map(|p| Focus::Nav(*p)).collect();
    app.focus = Some(Focus::Nav(Page::Sbx));
    let at = pages.iter().position(|f| Some(*f) == app.focus).unwrap();
    press(&mut app, K::Down);
    assert_eq!(app.focus, Some(pages[at + 1]));
    assert_eq!(app.page, Page::Sbx, "nothing opened");
    press(&mut app, K::End);
    press(&mut app, K::Down);
    assert_eq!(app.focus, pages.last().copied());
    press(&mut app, K::Home);
    press(&mut app, K::Up);
    assert_eq!(app.focus, Some(pages[0]));
    app.focus = Some(Focus::Nav(Page::Mixer));
    press(&mut app, K::Enter);
    hold(&mut app, K::Enter);
    assert_eq!(app.page, Page::Mixer);
    assert_eq!(app.focus, Some(Focus::Nav(Page::Mixer)));
    draw_all(&mut app);
    assert_eq!(app.focus, Some(Focus::Nav(Page::Mixer)));
    press(&mut app, K::Tab);
    let on = app.hits.focused(app.focus.unwrap()).unwrap();
    assert_eq!(on.zone, Zone::Page);
    // Back out of the page, it is the page shown that the list is entered at.
    app.mods.shift = true;
    press(&mut app, K::Tab);
    assert_eq!(app.focus, Some(Focus::Nav(Page::Mixer)));
    assert!(rx.try_recv().is_err());
}

#[test]
fn a_gear_retry_and_read_again_are_pressed_with_the_keys() {
    let (mut app, _rx) = app_on(Page::Playback, Sample::Busy);
    let stops = order(&app).len();
    app.focus = Some(Focus::Gear(0));
    press(&mut app, K::Enter);
    assert_eq!(app.gear, Some(0));
    draw_all(&mut app);
    assert_eq!(app.focus, Some(Focus::Gear(0)));
    assert!(order(&app).len() > stops, "what it shows is reached");
    press(&mut app, K::Space);
    hold(&mut app, K::Space);
    assert_eq!(app.gear, None);

    let (mut app, rx) = app_on(Page::Profiles, Sample::Busy);
    app.focus = Some(Focus::Refresh);
    press(&mut app, K::Enter);
    hold(&mut app, K::Enter);
    let asked: Vec<Cmd> = rx.try_iter().collect();
    assert!(matches!(asked[..], [Cmd::Read { user: true }]), "{asked:?}");

    // Retry goes away while the G6 is asked, and has the keyboard again when it is back with the bad news.
    let (mut app, rx) = app_on(Page::Sbx, Sample::Away);
    let away = app.model.conn.clone();
    app.focus = Some(Focus::Retry);
    draw_all(&mut app);
    press(&mut app, K::Enter);
    assert!(matches!(rx.try_recv(), Ok(Cmd::Read { user: true })));
    draw_all(&mut app);
    assert_eq!(app.focus, None);
    app.model.conn = away;
    draw_all(&mut app);
    assert_eq!(app.focus, Some(Focus::Retry));
}

/// A row of swatches is one stop, entered at the colour that is set; the arrows move along it and write nothing, Enter
/// writes the colour. Faster and Slower are pressed the same way.
#[test]
fn swatches_and_steps_are_a_row_for_the_arrows_and_enter_presses_one() {
    let (mut app, rx) = test_app();
    app.model = Sample::Busy.model();
    app.model.os = Os::WINDOWS;
    app.model.effect = None;
    app.page = Page::Lighting;
    let (third, saved) = (intent::SWATCHES[2].1, [9, 8, 7]);
    app.model.colour = Some(third);
    app.model.saved.swatches = vec![saved, third];
    draw_all(&mut app);
    let (quick, own) = (
        |k| Focus::Pick(Setting::Colour, 0, k),
        |k| Focus::Pick(Setting::Colour, 1, k),
    );
    let picks: Vec<Focus> = order(&app)
        .into_iter()
        .filter(|f| matches!(f, Focus::Pick(Setting::Colour, ..)))
        .collect();
    assert_eq!(picks, [quick(2), own(1)], "each row at the colour set");
    app.focus = Some(own(1));
    press(&mut app, K::Right);
    assert_eq!(app.focus, Some(own(1)), "the row's end");
    press(&mut app, K::Left);
    assert_eq!(app.focus, Some(own(0)));
    assert!(rx.try_recv().is_err(), "moving writes nothing");
    press(&mut app, K::Space);
    hold(&mut app, K::Space);
    assert_eq!(written(&rx), [(Setting::Colour, intent::rgb_val(saved))]);

    app.model.effect = Some(Effect::Pulsate);
    draw_all(&mut app);
    let step = |k| Focus::Pick(Setting::EffectPeriod, 0, k);
    app.focus = Some(step(0));
    press(&mut app, K::Right);
    assert_eq!(app.focus, Some(step(1)));
    assert!(rx.try_recv().is_err());
    let was = app.model.period_of(Effect::Pulsate);
    press(&mut app, K::Enter);
    hold(&mut app, K::Enter);
    assert_eq!(app.model.period_of(Effect::Pulsate), was * 2.0, "Slower");
}

/// The Colour row opens the picker, whose keys are its own; Escape and Enter give the keyboard back to the row.
#[test]
fn the_colour_picker_is_opened_and_left_with_the_keys() {
    let (mut app, _rx) = app_on(Page::Lighting, Sample::Busy);
    let row = Focus::Open(Setting::Colour);
    for close in [K::Escape, K::Enter] {
        app.focus = Some(row);
        press(&mut app, K::Enter);
        hold(&mut app, K::Enter);
        let pk = app.fx.pick.as_ref().expect("open, and still open");
        assert!(pk.look().ring, "the part with the keys shows it");
        assert_eq!(app.ringed(), None, "one ring at a time");
        press(&mut app, close.clone());
        hold(&mut app, close);
        assert!(app.fx.pick.is_none());
        assert_eq!(app.ringed(), Some(row));
    }
    // Opened with the pointer and closed with a key, the keyboard is on the row too.
    let (mut app, _rx) = app_on(Page::Lighting, Sample::Busy);
    click(&mut app, row);
    assert!(app.fx.pick.is_some());
    assert_eq!(app.focus, None);
    press(&mut app, K::Escape);
    assert_eq!(app.ringed(), Some(row));
}

/// The title row's button opens the settings dialog; the Enter held on it presses nothing in there, every stop of
/// each of its pages is in its own Tab order, and Escape gives the keyboard back.
#[test]
fn the_settings_dialog_is_opened_walked_and_closed_with_the_keys() {
    let (mut app, rx) = app_on(Page::Sbx, Sample::Busy);
    // The options of the tray are in use with its icon.
    app.prefs.tray = true;
    app.updates
        .checked(Ok(Some(update_offer())), Instant::now(), true);
    app.focus = Some(Focus::Settings);
    let theme = app.prefs.theme;
    press(&mut app, K::Enter);
    draw_all(&mut app);
    hold(&mut app, K::Enter);
    let f = app.dialog.as_ref().expect("open");
    assert!(f.focus_in_list(), "still where it opened");
    assert_eq!(app.prefs.theme, theme);
    assert_eq!(app.ringed(), None);
    let mut seen = Vec::new();
    for _ in 0..f.pages().len() {
        for _ in 0..12 {
            press(&mut app, K::Tab);
            seen.extend(app.dialog.as_ref().unwrap().focus_id());
        }
        while !app.dialog.as_ref().unwrap().focus_in_list() {
            press(&mut app, K::Tab);
        }
        press(&mut app, K::Down);
    }
    for id in [
        dialog::THEME,
        dialog::CORNERS,
        dialog::READ,
        dialog::MUTE_SWITCH,
        dialog::PROFILE_SAVE,
        dialog::PROFILE_LOAD,
        dialog::AUTOSTART,
        dialog::TRAY,
        dialog::BACKDROP,
        dialog::CLOSE_TRAY,
        dialog::MIN_TRAY,
        dialog::START_MIN,
        crate::update::view::CHECK_UPDATES,
        crate::update::view::CHECK_NOW,
        crate::update::view::INSTALL,
        dialog::NOTIFICATIONS,
    ] {
        assert!(seen.contains(&id), "{id} in {seen:?}");
    }
    press(&mut app, K::Escape);
    hold(&mut app, K::Escape);
    assert!(app.dialog.is_none());
    assert_eq!(app.ringed(), Some(Focus::Settings));
    assert!(rx.try_recv().is_err());
}

/// The ring is where the keys go: a button pressed with the pointer has neither, a slider taken with it has both. It is
/// gone while the window is behind another.
#[test]
fn the_ring_shows_where_the_keys_go() {
    let (mut app, _rx) = app_on(Page::Microphone, Sample::Busy);
    press(&mut app, K::Tab);
    assert_eq!(app.ringed(), app.focus);
    assert!(app.ringed().is_some());
    app.focused = false;
    assert_eq!(app.ringed(), None);
    app.focused = true;
    click(&mut app, Focus::Switch(Setting::NoiseReductionSwitch));
    assert_eq!((app.focus, app.ringed()), (None, None));
    let f = Focus::Slide(Setting::NoiseReduction);
    click(&mut app, f);
    assert_eq!((app.focus, app.ringed()), (Some(f), Some(f)));
    // Pressed beside it, the ring goes, and the window is drawn again for that.
    let before = app.redraws.get();
    app.focus_by_pointer(None);
    assert_eq!(app.ringed(), None);
    assert!(app.redraws.get() > before);
}

/// Tab goes on from the control the pointer pressed last, and from the one Escape let go.
#[test]
fn tab_goes_on_from_the_last_press() {
    let (mut app, _rx) = app_on(Page::Playback, Sample::Busy);
    let all = order(&app);
    let at = all
        .iter()
        .position(|f| *f == Focus::Switch(Setting::DirectMode))
        .unwrap();
    let r = app.hits.focused(all[at]).unwrap().rect;
    app.pressed_at(r.cx(), r.cy());
    app.released_at(r.cx(), r.cy());
    assert_eq!(app.focus, None);
    press(&mut app, K::Tab);
    assert_eq!(app.focus, Some(all[at + 1]));
    press(&mut app, K::Escape);
    assert_eq!(app.focus, None);
    press(&mut app, K::Tab);
    assert_eq!(app.focus, Some(all[at + 2]));
}

/// A control that goes out of use under the keyboard (the G6 reconnecting after Direct mode) gives no key anything to
/// press, and has the keyboard again when it is back. One that is gone for good is where Tab goes on from.
#[test]
fn the_focus_comes_back_after_a_read_and_tab_goes_on_from_what_is_gone() {
    let (mut app, rx) = app_on(Page::Playback, Sample::Busy);
    for f in [
        Focus::Switch(Setting::DirectMode),
        Focus::Choice(Setting::Output),
        Focus::Slide(Setting::MasterVolume),
    ] {
        app.focus = Some(f);
        draw_all(&mut app);
        app.model.conn = Conn::Reading;
        draw_all(&mut app);
        assert_eq!(app.focus, None, "{f:?}");
        // The Enter that turned it on, still held, is not a new use of the keyboard.
        hold(&mut app, K::Enter);
        app.model.conn = Conn::Connected;
        draw_all(&mut app);
        assert_eq!(app.focus, Some(f));
        // A key for something else is: the page scrolled, or Escape. Tab then goes on from the place.
        for key in [K::Enter, K::Space, K::Left, K::Down, K::Escape] {
            app.focus = Some(f);
            draw_all(&mut app);
            app.model.conn = Conn::Away("gone".into());
            draw_all(&mut app);
            press(&mut app, key.clone());
            app.model.conn = Conn::Connected;
            draw_all(&mut app);
            assert_eq!(app.focus, None, "{f:?} {key:?}");
            press(&mut app, K::Tab);
            app.mods.shift = true;
            press(&mut app, K::Tab);
            app.mods.shift = false;
            assert_eq!(app.focus, Some(f), "{key:?}");
        }
        assert!(written(&rx).is_empty());
    }
    // The only saved profile deleted: Tab lands on what took the place of its Delete.
    let (mut app, _rx) = app_on(Page::Lighting, Sample::Busy);
    app.run_job(Job::SaveLighting);
    draw_all(&mut app);
    let gone = Focus::Run(Job::DeleteLighting(Saved::of("Profile 1")));
    app.focus = Some(gone);
    draw_all(&mut app);
    press(&mut app, K::Enter);
    draw_all(&mut app);
    assert_eq!(app.focus, None);
    press(&mut app, K::Tab);
    assert_eq!(app.focus, Some(Focus::Run(Job::SaveLighting)));
}

/// In a small window every control is in view once it has the keyboard, and after the wheel took it out of view, once
/// it is used.
#[test]
fn what_has_the_keyboard_is_scrolled_into_view() {
    let size = (760.0, 600.0);
    let draw = |app: &mut App| {
        let at = app.scroll.target();
        draw_sized(app, at, size, Bitmap::new(1, 1));
    };
    let in_view = |app: &App, f: Focus| {
        let s = app.hits.focused(f).unwrap();
        s.zone != Zone::Page || s.rect.y >= app.view.y && s.rect.bottom() <= app.view.bottom()
    };
    for page in Page::ALL {
        let (mut app, _rx) = app_on(page, Sample::Busy);
        draw(&mut app);
        let n = order(&app).len();
        for shift in [false, true] {
            app.mods.shift = shift;
            for _ in 0..n {
                press(&mut app, K::Tab);
                draw(&mut app);
                let f = app.focus.unwrap();
                assert!(in_view(&app, f), "{page:?}: {f:?}");
            }
        }
    }
    let (mut app, _rx) = app_on(Page::Equalizer, Sample::Busy);
    draw(&mut app);
    let f = Focus::Slide(Setting::EqBand(3));
    app.focus = Some(f);
    assert!(!in_view(&app, f), "under the fold");
    press(&mut app, K::Up);
    draw(&mut app);
    assert!(in_view(&app, f));
}

/// Every control draws its ring, in both themes, where a card is dimmed too (Direct mode, the light off) and in the
/// banner, and the ring is all that changes: every pixel that differs is within its reach of the control.
#[test]
fn every_stop_has_a_ring_and_nothing_else_moves() {
    let size = (1100.0, 1500.0);
    for theme in [Theme::Light, Theme::Dark] {
        let dimmed = [Page::Sbx, Page::Equalizer, Page::Lighting].map(|p| (p, true));
        let mut seen = Vec::new();
        for (page, dim) in Page::ALL.map(|p| (p, false)).into_iter().chain(dimmed) {
            let (mut app, _rx) = full(page);
            app.prefs.theme = theme;
            if page == Page::Mixer {
                app.updates
                    .checked(Ok(Some(update_offer())), Instant::now(), true);
            }
            app.model.status.direct_mode = Some(dim);
            app.model.status.rgb_enabled = Some(!dim);
            app.gear = (page == Page::Playback).then_some(0);
            app.from_stage = (page == Page::Sbx).then_some((page, 0));
            if page == Page::Profiles {
                app.model.conn = Conn::Away("gone".into());
            }
            let blank = || Bitmap::new(1100, 1500);
            let plain = draw_sized(&mut app, 0.0, size, blank());
            let accent = app.pal().accent;
            // One of each kind is enough of the many alike.
            let mut kinds = Vec::new();
            for s in app.hits.tab_order(None) {
                // (A dial and a slider are two.)
                let dial = s.focus.slider().is_some_and(|s| app.hits.is_dial(s));
                let of = match s.focus {
                    Focus::Side(_) => format!("{:?}", s.focus),
                    Focus::Pick(of, ..) => format!("{of:?}"),
                    // Some are on a dimmed card, some beside its title.
                    Focus::Switch(of) if dim => format!("{of:?}"),
                    _ => String::new(),
                };
                let kind = (std::mem::discriminant(&s.focus), s.zone, dial, of);
                if kinds.contains(&kind) {
                    continue;
                }
                kinds.push(kind);
                seen.push(s.focus);
                app.focus = Some(s.focus);
                let ringed = draw_sized(&mut app, 0.0, size, blank());
                let near = s.rect.inset(-8.0);
                let mut lit = 0;
                for (i, (a, b)) in plain
                    .pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(ringed.pixels.as_chunks::<4>().0)
                    .enumerate()
                {
                    if a == b {
                        continue;
                    }
                    let (x, y) = ((i % 1100) as f32 + 0.5, (i / 1100) as f32 + 0.5);
                    assert!(
                        near.contains(x, y),
                        "{page:?} {:?}: ({x}, {y}) changed, away from {:?}",
                        s.focus,
                        s.rect
                    );
                    lit += usize::from([b[2], b[1], b[0]] == accent);
                }
                assert!(lit > 20, "{theme:?} {page:?} {:?}: {lit}", s.focus);
            }
        }
        for f in [
            Focus::Run(Job::Update(crate::update::Action::Releases)),
            Focus::Retry,
            Focus::Back,
            Focus::Side(Side::Mute),
            Focus::Side(Side::Volume),
            Focus::Switch(Setting::VolumeRing),
            Focus::Pick(Setting::EffectPeriod, 0, 0),
        ] {
            assert!(seen.contains(&f), "{f:?}");
        }
    }
}
