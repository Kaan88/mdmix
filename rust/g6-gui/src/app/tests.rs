//! Tests of `app`.

use super::*;
use crate::kit::{Saved, Side};

mod keyboard;
mod scrollbar;
mod unmeant_keys;

#[test]
fn a_window_that_cannot_draw_ignores_frame_deadlines_but_expires_toasts() {
    let (mut app, _) = test_app();
    let past = Instant::now() - Duration::from_secs(1);
    let toast_at = past + Duration::from_secs(10);
    app.size = (760, 600);
    app.deadline = Some(past);
    assert_eq!(app.visual_deadline(true), Some(past));
    assert_eq!(frame_deadline(true, None, Some(past)), Some(past));
    assert_eq!(frame_deadline(false, None, Some(past)), None);
    assert_eq!(app.visual_deadline(false), None);
    app.fx.announce(Toast::plain("A message"), toast_at);
    assert_eq!(app.visual_deadline(false), Some(toast_at));
    app.hidden = true;
    assert_eq!(app.visual_deadline(true), Some(toast_at));
    app.hidden = false;
    app.start_hidden = true;
    assert_eq!(app.visual_deadline(true), Some(toast_at));
    app.start_hidden = false;
    app.minimized = true;
    assert_eq!(app.visual_deadline(true), Some(past));
    app.minimized = false;
    app.occluded = true;
    assert_eq!(app.visual_deadline(true), Some(past));
    app.occluded = false;
    app.size = (760, 0);
    assert_eq!(app.visual_deadline(true), Some(toast_at));
}

#[cfg(target_os = "linux")]
#[test]
fn letting_the_wayland_window_go_releases_the_held_slider_and_press() {
    let (mut app, _) = test_app();
    app.page = Page::Sbx;
    draw_now(&mut app);
    let setting = Setting::EffectLevel(0);
    let hit = Hit::Slide(setting);
    let bounds = app.hits.rect_of(hit).expect("a live slider");
    app.grab(setting, bounds, bounds.cx(), bounds.cy());
    app.pressed = Some(hit);
    assert!(app.capture.is_some());
    assert_eq!(app.desk.dragging(), Some(setting));

    app.let_window_go();
    assert!(app.capture.is_none());
    assert!(app.pressed.is_none());
    assert_eq!(app.desk.dragging(), None);
}

#[test]
fn releasing_without_a_pointer_sends_the_held_volume_and_ends_capture() {
    let (mut app, rx) = test_app();
    app.model.mixer = Some(crate::sample::busy_mixer());
    let setting = Setting::MasterVolume;
    let bounds = Rect::new(20.0, 20.0, 200.0, 28.0);
    app.grab(setting, bounds, bounds.cx(), bounds.cy());
    app.pointer_moved(bounds.right() - 10.0, bounds.cy());
    let value = app.capture.as_ref().unwrap().val();
    app.pointer = None;
    app.release_without_position();
    assert!(app.capture.is_none());
    assert!(
        matches!(rx.try_iter().last(), Some(Cmd::Write(w)) if w.setting == setting && w.val == value)
    );
}

/// The toolkit's slider, given the rectangle the kit drew it in, puts the value where the thumb is drawn (half a
/// thumb, 9 px, in from each end), so a press on the thumb keeps the value and a press elsewhere takes the value
/// under the pointer.
#[test]
fn the_slider_arithmetic_matches_the_drawn_knob() {
    let m = crate::sample::Sample::Busy.model();
    let r = Rect::new(100.0, 50.0, 200.0, 28.0);
    let s = Setting::EffectLevel(0);
    let sl = slider_for(s, Val::Int(62), &m, vertical(s, r)).unwrap();
    let t = r;
    // The thumb: 9 px in from each end.
    let kx = r.x + 9.0 + 0.62 * (r.w - 18.0);
    assert_eq!(s.val_of(sl.value_at(t, kx, r.cy())), Val::Int(62));
    assert_eq!(s.val_of(sl.value_at(t, r.x, r.cy())), Val::Int(0));
    assert_eq!(s.val_of(sl.value_at(t, r.right(), r.cy())), Val::Int(100));
    // Upright, in steps of half a dB: the top is +12.
    let band = Setting::EqBand(2);
    let vr = Rect::new(10.0, 10.0, 30.0, 172.0);
    let v = slider_for(band, Val::Int(25), &m, vertical(band, vr)).unwrap();
    let tv = vr;
    assert_eq!(band.val_of(v.value_at(tv, vr.cx(), vr.y)), Val::Int(120));
    let ky = vr.bottom() - 9.0 - (2.5 + 12.0) / 24.0 * (vr.h - 18.0);
    assert_eq!(band.val_of(v.value_at(tv, vr.cx(), ky)), Val::Int(25));
    // Flat, a band is Bass or Treble: whole dB, -12 at the left, +12 at the right.
    let tone = Setting::EqBand(1);
    let hr = Rect::new(100.0, 50.0, 300.0, 22.0);
    let h = tone_slider(tone, Val::Int(25), &m).unwrap();
    let th = hr;
    assert_eq!(tone.val_of(h.value_at(th, hr.x, hr.cy())), Val::Int(-120));
    assert_eq!(
        tone.val_of(h.value_at(th, hr.right(), hr.cy())),
        Val::Int(120)
    );
    let near = hr.x + 9.0 + (2.6 + 12.0) / 24.0 * (hr.w - 18.0);
    assert_eq!(tone.val_of(h.value_at(th, near, hr.cy())), Val::Int(30));
    // Noise reduction moves in steps of 20.
    let nr = slider_for(Setting::NoiseReduction, Val::Int(40), &m, false).unwrap();
    let x = r.x + 9.0 + 0.55 * (r.w - 18.0);
    assert_eq!(
        Setting::NoiseReduction.val_of(nr.value_at(t, x, r.cy())),
        Val::Int(60)
    );
}

#[test]
fn a_drag_follows_the_pointer_and_ends_on_release() {
    let m = crate::sample::Sample::Busy.model();
    let r = Rect::new(0.0, 0.0, 214.0, 28.0);
    let s = Setting::EffectLevel(3);
    let mut sl = slider_for(s, Val::Int(0), &m, vertical(s, r)).unwrap();
    let t = r;
    assert!(sl.press(t, 107.0, 14.0));
    assert_eq!(s.val_of(sl.value()), Val::Int(50));
    assert!(sl.drag(t, 207.0, 14.0));
    assert_eq!(s.val_of(sl.value()), Val::Int(100));
    // Off the track the value stays at the end.
    sl.drag(t, 400.0, 90.0);
    assert_eq!(s.val_of(sl.value()), Val::Int(100));
    assert!(sl.release());
    assert!(!sl.drag(t, 7.0, 14.0));
}

/// A read that ends the effect clears it: the worker's own stop says why in a toast, while a G6 that went away
/// just takes the effect with it (the banner already says the G6 is gone).
#[test]
fn a_finished_read_clears_an_effect_the_worker_stopped() {
    let mut m = crate::sample::Sample::Busy.model();
    assert_eq!(m.effect, Some(Effect::Music));
    let t = effect_after_read(
        &mut m,
        Some("Music stopped: the G6 went away.".into()),
        true,
    );
    assert_eq!(m.effect, None);
    assert_eq!(
        t.map(|t| t.text).as_deref(),
        Some("Music stopped: the G6 went away.")
    );
    // A read that says nothing about the effect leaves it running.
    let mut m = crate::sample::Sample::Busy.model();
    assert!(effect_after_read(&mut m, None, true).is_none());
    assert_eq!(m.effect, Some(Effect::Music));
    // The G6 away: the effect goes with it, and no toast is made over the banner.
    m.conn = Conn::Away("No G6 could be found.".into());
    // ...but not from a read-back that is not the turn's last, or one after writes the G6 all took
    assert!(effect_after_read(&mut m, None, false).is_none());
    assert_eq!(m.effect, Some(Effect::Music));
    assert!(effect_after_read(&mut m, None, true).is_none());
    assert_eq!(m.effect, None);
}

#[test]
fn only_a_last_read_back_with_a_write_unsent_may_end_the_effect() {
    use crate::worker::WriteOutcome;
    let out = |result: Result<(), String>| WriteOutcome {
        setting: Setting::Sbx,
        val: Val::On(true),
        result,
        follow_up: None,
        recheck: false,
    };
    let mut r = ReadResult {
        user: false,
        status: Err("gone".into()),
        mixer: None,
        mixer_why: None,
        notice: None,
        writes: Vec::new(),
        effect_ended: None,
        more: false,
        mute_notice: None,
        outside: None,
        outside_mdmix: false,
        accepted_output: None,
        switch_attempted: None,
        presence: None,
    };
    assert!(r.may_end_effect(), "a plain read");
    r.writes = vec![out(Ok(()))];
    assert!(!r.may_end_effect(), "every HID write went out");
    r.writes = vec![out(Err("gone".into()))];
    assert!(r.may_end_effect());
    r.more = true;
    assert!(!r.may_end_effect(), "more of the turn follows");
}

// ---- a press the window lost ----

use crate::worker::EffectRun;
use mdshared_ui::menu::{Item as MenuItem, Menu};
use mdshared_ui::settings::Outcome as Out;
use std::sync::mpsc::Receiver;

pub(super) fn test_app() -> (App, Receiver<Cmd>) {
    let (worker, rx) = Worker::idle();
    let mut app = App::new(Prefs::default(), worker, LevelsHandle::idle(), None);
    app.model = crate::sample::Sample::Live.model();
    app.page = Page::Playback;
    app.fx = Fx::still();
    app.test_now = Instant::now();
    (app, rx)
}

#[test]
fn notifications_follow_the_desktop_choice_and_actual_background_state() {
    let (mut app, _) = test_app();
    app.model.os = crate::os::Os::WINDOWS;
    app.hidden = true;
    assert!(!app.allows_notices());
    app.apply_setting(dialog::NOTIFICATIONS, &Value::Choice(1));
    assert!(app.allows_notices());
    app.show_window();
    assert!(!app.allows_notices());
    app.minimized = true;
    assert!(app.allows_notices());
    app.minimized = false;
    app.start_hidden = true;
    assert!(app.allows_notices());
    app.apply_setting(dialog::NOTIFICATIONS, &Value::Choice(0));
    assert!(!app.allows_notices());
    app.apply_setting(dialog::NOTIFICATIONS, &Value::Choice(1));
    app.torn_down = true;
    assert!(!app.allows_notices());
}

#[test]
fn read_done_routes_external_output_and_a_listed_devices_implicit_effect_error() {
    use crate::notices::Notice;
    use crate::worker::{Presence, PresenceReading, PresenceSample};
    use g6_proto::model::Output;

    let (mut app, _) = test_app();
    app.model.os = crate::os::Os::WINDOWS;
    app.hidden = true;
    app.prefs.notifications = true;
    let mut baseline = first_read(None);
    baseline.status.as_mut().unwrap().output = Some("Headphones".into());
    baseline.accepted_output = Some(Output::Headphones);
    app.read_done(baseline);
    let mut read = first_read(None);
    read.status.as_mut().unwrap().output = Some("Speakers".into());
    read.outside = Some(Output::Speakers);
    read.accepted_output = Some(Output::Speakers);
    app.read_done(read);
    assert!(app.notices_sent.is_empty(), "the CLI switch is quiet");
    let mut read = first_read(None);
    read.status.as_mut().unwrap().output = Some("Headphones".into());
    read.outside = Some(Output::Headphones);
    read.accepted_output = Some(Output::Headphones);
    read.outside_mdmix = true;
    app.read_done(read);
    assert_eq!(app.notices_sent, [Notice::Output(Output::Headphones)]);

    let sample = |at| PresenceSample {
        state: Presence::Listed,
        at,
    };
    app.model.effect = Some(Effect::Music);
    let at = Instant::now();
    let mut read = first_read(None);
    read.presence = Some(PresenceReading::WithStatus(sample(at)));
    read.status = Err("status timed out".into());
    app.read_done(read);
    assert!(app.model.effect.is_none());
    assert_eq!(app.notices_sent.len(), 1);
    for n in 1..=2 {
        let mut check = first_read(None);
        check.presence = Some(PresenceReading::Check(sample(
            at + crate::worker::PRESENCE_GAP * n,
        )));
        app.read_done(check);
    }
    assert!(
        matches!(app.model.conn, Conn::Away(_)),
        "a listing does not replace the status"
    );
    assert_eq!(
        app.notices_sent,
        [Notice::Output(Output::Headphones), Notice::EffectStopped]
    );
}

/// The saved lighting changes in the model (the tests write no file); applying a profile writes its colour and
/// ring, and a test sound in the tests (no proxy) starts nothing.
#[test]
fn saved_lighting_jobs_change_the_store_and_apply_writes_the_light() {
    let (mut app, rx) = test_app();
    app.model = crate::sample::Sample::Busy.model();
    app.model.colour = Some([1, 2, 3]);
    app.model.effect = None;
    app.run_job(Job::SaveSwatch);
    app.run_job(Job::SaveSwatch);
    assert_eq!(app.model.saved.swatches, [[1, 2, 3]]);
    app.run_job(Job::SaveLighting);
    assert_eq!(app.model.saved.profiles[0].name, "Profile 1");
    assert_eq!(app.model.saved.profiles[0].rgb, Some([1, 2, 3]));
    app.run_job(Job::RemoveSwatch);
    assert!(app.model.saved.swatches.is_empty());
    app.model.colour = Some([9, 9, 9]);
    while rx.try_recv().is_ok() {}
    app.run_job(Job::ApplyLighting(Saved::of("Profile 1")));
    let sent: Vec<Cmd> = rx.try_iter().collect();
    assert!(
        sent.iter()
            .any(|c| matches!(c, Cmd::Write(w) if format!("{w:?}").contains("Colour"))),
        "{sent:?}"
    );
    app.run_job(Job::DeleteLighting(Saved::of("Profile 1")));
    assert!(app.model.saved.profiles.is_empty());
    app.run_job(Job::VoiceTest);
    assert!(!app.sounding);
}

/// Failures the saved-lighting file gives in a test (the tests write no file): `load` or `save` set makes that step
/// fail with the text.
#[derive(Default)]
pub(super) struct StoreFail {
    pub load: Option<String>,
    pub save: Option<String>,
    /// What the file holds: a reload reads it in.
    pub file: Option<g6_device::lighting_store::LightingStore>,
}

thread_local! {
    pub(super) static STORE_FAIL: std::cell::RefCell<StoreFail> = std::cell::RefCell::new(StoreFail::default());
}

/// Runs `job` and gives the toasts it stood.
fn job_toasts(app: &mut App, job: Job) -> Vec<String> {
    app.fx = Fx::still();
    app.run_job(job);
    app.fx
        .toasts
        .current()
        .map(|(_, t)| t.text.clone())
        .collect()
}

/// A store that can't be read aborts the change (the model's stale store is neither changed nor saved), and a save
/// that fails says so instead of "Saved" or "Deleted".
#[test]
fn saved_lighting_errors_abort_the_change_and_never_claim_success() {
    let (mut app, _rx) = test_app();
    app.model = crate::sample::Sample::Busy.model();
    app.model.colour = Some([1, 2, 3]);
    app.model.effect = None;
    STORE_FAIL.with(|f| f.borrow_mut().load = Some("denied".into()));
    let read = ["The saved lighting could not be read: denied".to_string()];
    assert_eq!(job_toasts(&mut app, Job::SaveLighting), read);
    assert_eq!(job_toasts(&mut app, Job::SaveSwatch), read);
    assert!(app.model.saved.profiles.is_empty());
    assert!(app.model.saved.swatches.is_empty());
    STORE_FAIL.with(|f| *f.borrow_mut() = StoreFail::default());
    assert_eq!(
        job_toasts(&mut app, Job::SaveLighting),
        ["Saved the lighting as Profile 1."]
    );
    STORE_FAIL.with(|f| f.borrow_mut().load = Some("denied".into()));
    assert_eq!(
        job_toasts(&mut app, Job::DeleteLighting(Saved::of("Profile 1"))),
        read
    );
    assert_eq!(
        app.model.saved.profiles.len(),
        1,
        "a failed read deletes nothing"
    );
    STORE_FAIL.with(|f| {
        *f.borrow_mut() = StoreFail {
            save: Some("disk full".into()),
            ..StoreFail::default()
        }
    });
    let written = ["The saved lighting could not be written: disk full".to_string()];
    assert_eq!(job_toasts(&mut app, Job::SaveLighting), written);
    assert_eq!(
        app.model.saved.profiles.len(),
        1,
        "a failed save leaves no new profile"
    );
    assert_eq!(
        job_toasts(&mut app, Job::DeleteLighting(Saved::of("Profile 1"))),
        written
    );
    assert_eq!(
        app.model.saved.profiles.len(),
        1,
        "a failed save deletes nothing"
    );
    assert_eq!(job_toasts(&mut app, Job::SaveSwatch), written);
    assert!(
        app.model.saved.swatches.is_empty(),
        "a failed save adds no swatch"
    );
    STORE_FAIL.with(|f| *f.borrow_mut() = StoreFail::default());
}

/// A profile is saved from what the page shows: a colour still waiting for its read-back is the one saved.
#[test]
fn a_profile_is_saved_from_the_shown_lighting() {
    let (mut app, rx) = test_app();
    app.model = crate::sample::Sample::Busy.model();
    app.model.colour = Some([1, 2, 3]);
    app.model.effect = None;
    app.intent(Setting::Colour, intent::rgb_val([10, 20, 30]), Phase::Click);
    assert!(matches!(rx.try_recv(), Ok(Cmd::Write(_))));
    assert_eq!(app.model.colour, Some([1, 2, 3]), "no read-back yet");
    app.run_job(Job::SaveLighting);
    assert_eq!(app.model.saved.profiles[0].rgb, Some([10, 20, 30]));
}

/// An effect at its default speed is saved with that period, so applying the profile while the same effect runs at
/// another speed starts it again at the default.
#[test]
fn a_default_speed_effect_is_saved_with_its_period() {
    let (mut app, rx) = test_app();
    // Lit, with no colour known: the profile holds no colour write, which would stop the effect first.
    app.model.status.rgb_enabled = Some(true);
    app.model.colour = None;
    app.model.effect = Some(Effect::Pulsate);
    app.model.effect_period = None;
    app.run_job(Job::SaveLighting);
    let saved = app.model.saved.profiles[0].clone();
    assert_eq!(saved.period, Some(Effect::Pulsate.default_period()));
    app.model.effect_period = Some(5.0);
    while rx.try_recv().is_ok() {}
    app.run_job(Job::ApplyLighting(Saved::of("Profile 1")));
    let runs: Vec<f64> = rx
        .try_iter()
        .filter_map(|c| match c {
            Cmd::Effect(r) => Some(r.period),
            _ => None,
        })
        .collect();
    assert_eq!(runs, [Effect::Pulsate.default_period()]);
}

/// A swatch is saved from the colour the page shows, one still waiting for its read-back included.
#[test]
fn a_swatch_is_saved_from_the_shown_colour() {
    let (mut app, rx) = test_app();
    app.model = crate::sample::Sample::Busy.model();
    app.model.colour = Some([1, 2, 3]);
    app.model.effect = None;
    app.intent(Setting::Colour, intent::rgb_val([10, 20, 30]), Phase::Click);
    assert!(matches!(rx.try_recv(), Ok(Cmd::Write(_))));
    app.run_job(Job::SaveSwatch);
    assert_eq!(app.model.saved.swatches, [[10, 20, 30]]);
    app.run_job(Job::RemoveSwatch);
    assert!(app.model.saved.swatches.is_empty());
}

/// Applying a profile starts its effect at the saved period, and the prefs remember that period.
#[test]
fn applying_a_profile_starts_its_effect_at_the_saved_period() {
    let (mut app, rx) = test_app();
    app.model.effect = None;
    app.model
        .saved
        .profiles
        .push(g6_device::lighting_store::LightingProfile {
            name: "Slow".into(),
            rgb: Some([1, 2, 3]),
            effect: Some("pulsate".into()),
            period: Some(5.0),
            ..Default::default()
        });
    while rx.try_recv().is_ok() {}
    app.run_job(Job::ApplyLighting(Saved::of("Slow")));
    let runs: Vec<f64> = rx
        .try_iter()
        .filter_map(|c| match c {
            Cmd::Effect(r) => Some(r.period),
            _ => None,
        })
        .collect();
    assert_eq!(runs, [5.0]);
    assert_eq!(app.model.effect_period, Some(5.0));
    assert_eq!(app.prefs.effect.map(|e| e.period), Some(5.0));
}

#[test]
fn a_speaker_test_press_while_it_plays_stops_it() {
    use std::sync::atomic::Ordering;
    let (mut app, _rx) = test_app();
    app.sounding = true;
    app.speaker_testing = true;
    app.run_job(Job::SpeakerTest(crate::kit::ALL_SPEAKERS));
    assert!(app.sound_stop.load(Ordering::SeqCst));
    // a voice test playing is not stopped by it
    app.speaker_testing = false;
    app.sound_stop = Default::default();
    app.run_job(Job::SpeakerTest(0));
    assert!(!app.sound_stop.load(Ordering::SeqCst));
}

/// One frame at 1100 x 720, so the hits (and the dialog's layout) are there to press.
fn draw_now(app: &mut App) {
    draw_scrolled(app, 0.0);
}

fn draw_scrolled(app: &mut App, scroll: f32) {
    draw_sized(app, scroll, (1100.0, 720.0), Bitmap::new(1100, 720));
}

/// A frame `size` large into `bmp` (which may be smaller, where only the hits matter), as the window draws it.
fn draw_sized(app: &mut App, scroll: f32, size: (f32, f32), mut bmp: Bitmap) -> Bitmap {
    let shown = app.desk.shown(&app.model);
    let pal = app.pal();
    let mut gfx = Gfx::new();
    let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
    let banner = crate::update::view::bar(&app.updates, app.installation.as_ref().err().copied());
    let input = FrameIn {
        update: banner.as_ref(),
        gear: app.gear,
        model: &shown,
        pal,
        page: app.page,
        size,
        scroll,
        maximized: false,
        hover: None,
        pointer: None,
        now: Instant::now(),
        pressed: None,
        dragging: None,
        focus: app.ringed(),
        back: app.from_stage.is_some(),
        frosted: false,
        meters: &app.meters,
    };
    let out = draw_frame(&mut p, &input, app.dialog.as_mut(), &mut app.fx);
    app.hits = out.hits;
    app.max_scroll = out.max_scroll;
    app.view = out.view;
    app.hits_fresh = true;
    app.settle_focus();
    bmp
}

fn update_offer() -> mdshared_app::updater::Offer {
    use mdshared_app::update::{Download, Version, sha256_hex};
    mdshared_app::updater::Offer {
        version: Version::parse("9999.0.0").unwrap(),
        app: Download::new("https://example.com/payload", sha256_hex(b"payload")),
        notes: None,
        engine: None,
        extras: vec![],
    }
}

#[test]
fn tab_reaches_the_banner_and_enter_defers_the_offer() {
    use crate::update::Action;
    let (mut app, _) = test_app();
    app.updates
        .checked(Ok(Some(update_offer())), Instant::now(), true);
    draw_now(&mut app);
    let releases = Focus::Run(Job::Update(Action::Releases));
    assert_eq!(
        app.hits.focused(releases).unwrap().zone,
        crate::kit::Zone::Banner
    );
    for _ in 0..app.hits.tab_order(None).len() {
        assert!(app.focus_next(false));
        if app.focus == Some(releases) {
            break;
        }
    }
    assert_eq!(app.focus, Some(releases));
    assert!(app.focus_next(false));
    let enter = app.focus_hit(app.focus.unwrap()).unwrap();
    assert_eq!(enter, Hit::Run(Job::Update(Action::Later)));
    app.key_down(Some(&keys::KeyName::Enter), None, false);
    assert!(app.updates.visible_offer().is_none());
    draw_now(&mut app);
    assert!(app.focus_next(false));
    assert!(!matches!(app.focus, Some(Focus::Run(Job::Update(_)))));
}

#[test]
fn settings_offers_the_manual_download_even_when_it_covers_the_banner() {
    let (mut app, _) = test_app();
    app.dialog = Some(dialog::form_at(
        &app.prefs,
        &app.model,
        0,
        crate::update::UNCHECKED,
    ));
    app.updates
        .checked(Ok(Some(update_offer())), Instant::now(), true);
    app.sync_dialog();
    let id = crate::update::view::INSTALL;
    assert!(app.dialog.as_ref().unwrap().page_of(id).is_some());
    app.updates.begin_download().unwrap();
    app.sync_dialog();
    let pages = app.dialog.as_ref().unwrap().pages();
    assert!(pages.last().unwrap().items.iter().any(|item| {
        matches!(item.row(), mdshared_ui::settings::Row::Action { label, .. }
            if label == crate::update::DOWNLOADING)
    }));
    app.updates.failed("Test download cancelled.");
    app.update_action(crate::update::Action::Later);
    assert!(app.dialog.as_ref().unwrap().page_of(id).is_none());
}

#[test]
fn a_finished_download_applies_the_picker_before_draining() {
    let (mut app, rx) = picker_over_an_effect();
    let colour = [200, 10, 10];
    app.fx.pick = Some(ColourPick::open(
        Rect::new(10.0, 10.0, 100.0, 28.0),
        colour,
        app.model.colour.map(intent::rgb_val),
    ));
    app.write_colour(intent::rgb_val(colour), Phase::Drag);
    assert_eq!(
        app.fx.pick.as_ref().unwrap().sent,
        Some(intent::rgb_val(colour))
    );
    let payload = downloaded_fixture(&mut app);
    app.prepare_swap(payload);
    assert!(
        rx.try_iter()
            .any(|cmd| matches!(cmd, Cmd::Write(w) if w.val == intent::rgb_val(colour)))
    );
    assert!(app.fx.pick.is_none());
    assert!(app.prefs.effect.is_none());
    assert!(app.device_paused());
    assert!(!app.updates.blocks_quit());
}

#[test]
fn a_finished_download_keeps_a_colour_waiting_for_the_throttle() {
    let (mut app, rx) = picker_over_an_effect();
    let colour = [200, 10, 10];
    let original = app.model.colour.map(intent::rgb_val);
    app.fx.pick = Some(ColourPick::open(
        Rect::new(10.0, 10.0, 100.0, 28.0),
        colour,
        original,
    ));
    // Keep the throttle closed throughout preparation, regardless of redraw time.
    let now = Instant::now() + Duration::from_secs(60);
    let first = app.desk.intent(
        &app.model,
        Setting::Colour,
        intent::rgb_val([100, 10, 10]),
        Phase::Drag,
        now,
    );
    assert!(matches!(first, Ok(Some(Cmd::Write(_)))));
    let waiting = app.desk.intent(
        &app.model,
        Setting::Colour,
        intent::rgb_val(colour),
        Phase::Drag,
        now,
    );
    assert!(matches!(waiting, Ok(None)));
    let payload = downloaded_fixture(&mut app);
    app.prepare_swap(payload);
    assert!(rx.try_iter().any(|cmd| matches!(cmd, Cmd::Write(w) if w.setting == Setting::Colour && w.val == intent::rgb_val(colour))));
}

#[test]
fn a_finished_download_does_not_apply_an_untouched_picker_placeholder() {
    let (mut app, rx) = picker_over_an_effect();
    app.model.colour = None;
    app.fx.pick = Some(ColourPick::open(
        Rect::new(10.0, 10.0, 100.0, 28.0),
        pick::rgb_or_fallback(None),
        None,
    ));
    let effect = app.prefs.effect;
    let payload = downloaded_fixture(&mut app);
    app.prepare_swap(payload);
    assert!(rx.try_iter().next().is_none());
    assert_eq!(app.prefs.effect, effect);
    assert_eq!(app.model.effect, Some(Effect::Pulsate));
    assert!(app.fx.pick.is_none());
}

#[test]
fn a_timed_out_drain_discards_the_update_but_waits_for_the_same_worker() {
    let (mut app, _) = test_app();
    let (worker, _, finish) = Worker::idle_with_completion();
    app.worker = worker;
    app.updates
        .checked(Ok(Some(update_offer())), Instant::now(), true);
    let offer = app.updates.begin_download().unwrap();
    app.prepare_swap(
        crate::update::Payload::download(offer, &|_, _, _| Ok(b"payload".to_vec())).unwrap(),
    );
    let deadline = app.drain_deadline.unwrap();
    assert!(app.update_tick(deadline - Duration::from_secs(1)).is_some());
    assert!(app.downloaded_update.is_some());
    app.say_update_paused();
    assert!(app.update_pause_said);
    assert!(app.update_tick(deadline).is_some());
    assert!(app.downloaded_update.is_none());
    assert_eq!(app.updates.error, Some(crate::update::DRAIN_TIMEOUT));
    assert!(!app.updates.blocks_input());
    assert!(app.device_paused());
    assert!(!app.update_pause_said);
    app.update_action(crate::update::Action::Install);
    assert!(app.update_pause_said);
    finish.send(()).unwrap();
    let (replacement, reads) = Worker::idle();
    app.update_tick_with(deadline + Duration::from_secs(1), |app| {
        app.resume_with(|| replacement)
    });
    assert!(!app.device_paused());
    assert_eq!(app.updates.error, Some(crate::update::DRAIN_FINISHED));
    assert_eq!(reads.try_recv(), Ok(Cmd::Read { user: false }));
}

#[test]
fn preparation_sends_the_displaced_slider_value_before_disconnect() {
    let (mut app, rx) = test_app();
    app.model = crate::sample::Sample::Busy.model();
    let now = Instant::now();
    let a = Setting::EffectLevel(1);
    let b = Setting::EffectLevel(2);
    let _ = app
        .desk
        .intent(&app.model, a, Val::Int(10), Phase::Drag, now)
        .unwrap();
    assert!(
        app.desk
            .intent(&app.model, a, Val::Int(11), Phase::Drag, now)
            .unwrap()
            .is_none()
    );
    let _ = app
        .desk
        .intent(&app.model, b, Val::Int(10), Phase::Drag, now)
        .unwrap();
    app.updates.checked(Ok(Some(update_offer())), now, true);
    let offer = app.updates.begin_download().unwrap();
    app.prepare_swap(
        crate::update::Payload::download(offer, &|_, _, _| Ok(b"payload".to_vec())).unwrap(),
    );
    let writes: Vec<_> = rx.try_iter().collect();
    assert!(
        matches!(writes.as_slice(), [Cmd::Write(w)] if w.setting == a && w.val == Val::Int(11)),
        "{writes:?}"
    );
}

#[test]
fn swap_failure_recovers_with_a_new_read_and_the_saved_effect() {
    let (mut app, _) = app_remembering(true);
    app.resume = None;
    app.model.effect = Some(Effect::Pulsate);
    app.prefs.notifications = true;
    app.updates.phase = crate::update::Phase::Installing;
    let (worker, rx) = Worker::idle();
    app.update_failed_with(mdshared_app::updater::InstallError::Busy, |app| {
        app.resume_with(|| worker)
    });
    assert!(app.worker.mutes_switches());
    assert_eq!(
        app.worker.sends_notifications(),
        crate::os::Os::HERE.notifications
    );
    assert_eq!(rx.try_recv(), Ok(Cmd::Read { user: false }));
    app.read_done(first_read(Some(true)));
    assert!(matches!(rx.try_recv(), Ok(Cmd::Effect(_))));
    assert!(!app.updates.blocks_quit());
}

#[test]
fn swap_failure_does_not_start_an_inactive_saved_effect() {
    let (mut app, _) = app_remembering(true);
    app.resume = None;
    app.updates.phase = crate::update::Phase::Installing;
    let (worker, rx) = Worker::idle();
    app.update_failed_with(mdshared_app::updater::InstallError::Busy, |app| {
        app.resume_with(|| worker)
    });
    assert_eq!(rx.try_recv(), Ok(Cmd::Read { user: false }));
    app.read_done(first_read(Some(true)));
    assert!(rx.try_recv().is_err());
    assert!(app.prefs.effect.is_some());
    assert!(app.model.effect.is_none());
}

#[test]
fn restarted_tray_visibility_is_independent_of_the_sign_in_preference() {
    let prefs = Prefs {
        start_minimized: false,
        ..Prefs::default()
    };
    let argv = ["--restarted".into(), "--tray".into()];
    let Ok(crate::args::Mode::Run { tray, .. }) = crate::args::parse(&argv) else {
        panic!("restart arguments");
    };
    assert!(starts_hidden(
        &prefs,
        tray,
        mdshared_app::relaunch::is_restart(argv)
    ));
    assert!(!starts_hidden(&prefs, false, true));
    assert!(!starts_hidden(&prefs, true, false));
}

/// A press on an EQ handle never moves the band: not on the handle, not 13 px off it, and not when the preamp has
/// pushed the handle past the plot's end (the drawn handle is clamped there). Dragging then moves the band by the
/// pointer's travel.
#[test]
fn a_press_on_a_handle_keeps_the_band_where_it_was() {
    for pre in [0.0, 4.5, -4.5, 12.0, -12.0] {
        for band in [-12.0, -3.5, 0.0, 12.0] {
            for off in [0.0, 13.0, -13.0] {
                let (mut app, _rx) = test_app();
                app.page = Page::Equalizer;
                app.model.status.eq_preamp_db = Some(pre);
                app.model.status.eq_bands_db = Some([Some(band); 10]);
                draw_now(&mut app);
                let s = Setting::EqBand(4);
                let col = app.hits.whole_of(Hit::Handle(s)).expect("a handle");
                let at = crate::pages::handle_y(col, band + pre);
                app.grab_handle(s, at + off);
                let c = app.capture.as_ref().expect("taken");
                assert_eq!(
                    c.val(),
                    Val::Int((band * 10.0) as i64),
                    "pre {pre} band {band} off {off}"
                );
                // A move of the pointer by a few dB's worth of pixels moves the band by them.
                let per_db = (col.h - 8.0) / 24.0;
                let Some(c) = &mut app.capture else { panic!() };
                let before = c.value();
                if band < 12.0 {
                    c.drag(col.cx(), at + off - 2.0 * per_db, false);
                    assert!(c.value() >= before);
                }
            }
        }
    }
}

/// With the page scrolled so the curve is cut by the view, the region is cut but the handle's arithmetic still
/// uses the plot as drawn.
#[test]
fn a_handle_of_a_scrolled_curve_is_taken_by_the_plot_as_drawn() {
    let (mut app, _rx) = test_app();
    app.page = Page::Equalizer;
    draw_scrolled(&mut app, 0.0);
    let s = Setting::EqBand(4);
    let whole0 = app.hits.whole_of(Hit::Handle(s)).expect("a handle");
    // A whole number of pixels, as the frame scrolls.
    let scroll = (whole0.y + 40.0 - 60.0).round();
    draw_scrolled(&mut app, scroll);
    let whole = app.hits.whole_of(Hit::Handle(s)).expect("still a handle");
    let cut = app.hits.rect_of(Hit::Handle(s)).expect("a region");
    assert!(
        (whole.y - (whole0.y - scroll)).abs() < 0.01 && whole.h == whole0.h,
        "{whole0:?} {whole:?} {scroll}"
    );
    assert!(cut.y > whole.y, "the region is cut by the view");
    // Pressed on the drawn handle, the band stays.
    let v = s.current(&app.desk.shown(&app.model)).expect("read");
    let pre = app.model.status.eq_preamp_db.unwrap_or(0.0);
    let at = crate::pages::handle_y(whole, f64::from(s.unit_of(v)) + pre);
    assert!(at > cut.y && at < cut.bottom(), "{at} {cut:?}");
    app.grab_handle(s, at);
    let c = app.capture.as_ref().expect("taken");
    assert_eq!(c.val(), v);
}

/// A point of the drawn page that is a control which writes something other than what is set.
fn a_writing_control(app: &App) -> (f32, f32) {
    let shown = app.desk.shown(&app.model);
    (0..1100)
        .step_by(4)
        .flat_map(|x| (60..720).step_by(4).map(move |y| (x as f32, y as f32)))
        .find(|&(x, y)| {
            matches!(app.hits.at(x, y), Some(Hit::Set(s, v)) if s.current(&shown) != Some(v))
        })
        .expect("a control that writes")
}

/// A focused slider takes the arrow keys through the desk: the first write goes at once, the keys right after it
/// wait and only the newest goes when the throttle allows; keys with no focus, or with Ctrl, are not the slider's.
#[test]
fn arrow_keys_nudge_the_focused_slider_through_the_throttle() {
    use keys::KeyName as K;
    let (mut app, rx) = test_app();
    app.page = Page::Sbx;
    draw_now(&mut app);
    let (s, _) = app.hits.slides().next().expect("a live slider on SBX");
    let shown = app.desk.shown(&app.model);
    let Some(Val::Int(was)) = s.current(&shown) else {
        panic!("a read value");
    };
    assert!(!app.focus_key(Some(&K::Right), false), "no focus: not ours");
    app.focus = Some(Focus::Slide(s));
    app.mods.ctrl = true;
    assert!(!app.focus_key(Some(&K::Right), false), "Ctrl is not ours");
    app.mods.ctrl = false;
    assert!(app.focus_key(Some(&K::Left), false));
    let Ok(Cmd::Write(w)) = rx.try_recv() else {
        panic!("the first key writes");
    };
    assert_eq!((w.setting, w.val), (s, Val::Int(was - 1)));
    // Two more at once: they build on the value shown and wait for their time.
    assert!(app.focus_key(Some(&K::Left), false));
    assert!(app.focus_key(Some(&K::Left), false));
    assert!(rx.try_recv().is_err());
    assert_eq!(
        s.current(&app.desk.shown(&app.model)),
        Some(Val::Int(was - 3))
    );
    let later = app.now() + crate::desk::THROTTLE;
    let Some(Cmd::Write(w)) = app.desk.tick(&app.model, later) else {
        panic!("the newest value goes");
    };
    assert_eq!(w.val, Val::Int(was - 3));
    // Escape lets the slider go, and the keys are the page's again.
    assert!(app.focus_key(Some(&K::Escape), false));
    assert!(!app.focus_key(Some(&K::Left), false));
}

/// Bass and Treble are focused apart from their bands' upright sliders, and their keys move in whole dB (a page
/// in 2 dB), where the band's own slider moves in half a dB.
#[test]
fn bass_and_treble_have_their_own_focus_and_whole_db_keys() {
    use keys::KeyName as K;
    let (mut app, rx) = test_app();
    app.page = Page::Equalizer;
    draw_now(&mut app);
    let s = Setting::EqBand(1);
    let order = order(&app);
    assert!(order.contains(&Focus::Tone(s)) && order.contains(&Focus::Slide(s)));
    assert!(order.contains(&Focus::Tone(Setting::EqBand(8))));
    let cur = |app: &App| match s.current(&app.desk.shown(&app.model)) {
        Some(Val::Int(t)) => t,
        other => panic!("a read band, not {other:?}"),
    };
    let was = cur(&app);
    app.focus = Some(Focus::Tone(s));
    assert!(app.focus_key(Some(&K::Right), false));
    let Ok(Cmd::Write(w)) = rx.try_recv() else {
        panic!("the key writes");
    };
    assert_eq!(w.setting, s);
    assert_eq!(cur(&app), (was + 10).min(120));
    let before = cur(&app);
    assert!(app.focus_key(Some(&K::PageDown), false));
    assert_eq!(cur(&app), (before - 20).max(-120));
    app.drop_focus();
    let before = cur(&app);
    app.focus = Some(Focus::Slide(s));
    assert!(app.focus_key(Some(&K::Left), false));
    assert_eq!(cur(&app), (before - 5).max(-120));
}

/// The SBX levels are dials: a press takes the level where it is, a drag up raises it and down lowers it, and
/// the release sends the last value, through the same desk as a slider.
#[test]
fn an_sbx_dial_is_taken_where_it_stands_and_dragged_up_and_down() {
    let (mut app, rx) = test_app();
    app.page = Page::Sbx;
    draw_now(&mut app);
    let s = Setting::EffectLevel(0);
    assert!(app.hits.is_dial(s));
    let r = app.hits.rect_of(Hit::Slide(s)).expect("the dial is live");
    assert!((r.w - r.h).abs() < 0.01, "a dial is round: {r:?}");
    let Some(Val::Int(was)) = s.current(&app.desk.shown(&app.model)) else {
        panic!("a read value");
    };
    // The whole square is the dial's region: a press in its corner takes hold too.
    app.grab(s, r, r.x + 1.0, r.y + 1.0);
    assert!(
        app.capture.is_some(),
        "a corner of the square takes the dial"
    );
    app.let_go();
    while rx.try_recv().is_ok() {}
    let (x, y) = (r.cx(), r.cy());
    app.grab(s, r, x, y);
    let c = app.capture.as_ref().expect("taken");
    assert_eq!(c.val(), Val::Int(was), "no jump");
    assert!(rx.try_recv().is_err(), "the press writes nothing");
    // Up by a tenth of the travel: about ten more.
    let step = crate::dial::TRAVEL / 10.0;
    app.pointer_moved(x, y - step);
    let up = (was + 10).min(100);
    assert_eq!(s.current(&app.desk.shown(&app.model)), Some(Val::Int(up)));
    // Down past where it started: less than it was (the dial clamps at 0).
    app.pointer_moved(x, y + 2.0 * step);
    let down = (was - 20).max(0);
    assert_eq!(s.current(&app.desk.shown(&app.model)), Some(Val::Int(down)));
    app.let_go();
    assert!(app.capture.is_none());
    let mut last = None;
    while let Ok(Cmd::Write(w)) = rx.try_recv() {
        last = Some((w.setting, w.val));
    }
    assert_eq!(last, Some((s, Val::Int(down))));
}

/// A first read that finds the G6: what `read_done` gets back from the worker.
fn first_read(light: Option<bool>) -> ReadResult {
    let mut status = crate::sample::live_status();
    status.rgb_enabled = light;
    ReadResult {
        user: false,
        status: Ok(status),
        mixer: None,
        mixer_why: None,
        notice: None,
        writes: Vec::new(),
        effect_ended: None,
        more: false,
        mute_notice: None,
        outside: None,
        outside_mdmix: false,
        accepted_output: None,
        switch_attempted: None,
        presence: None,
    }
}

struct NoticeG6 {
    output: g6_proto::model::Output,
    listing: crate::worker::PresenceSample,
    late: bool,
    cli_target: Option<g6_proto::model::Output>,
}

impl crate::worker::Device for NoticeG6 {
    fn send(
        &mut self,
        w: &crate::worker::Write,
        _: &[g6_proto::wire::HidReport],
    ) -> Result<(), String> {
        if let intent::Target::Hid(g6_proto::plan::Action::SetOutput(to)) = &w.target
            && !self.late
        {
            self.output = *to;
        }
        Ok(())
    }
    fn os_write(&mut self, _: &crate::worker::Write, _: &intent::OsWrite) -> Result<(), String> {
        Ok(())
    }
    fn read(&mut self) -> Result<g6_proto::status::DeviceStatus, String> {
        if self.listing.state == crate::worker::Presence::Absent {
            return Err("not listed".into());
        }
        let mut status = crate::sample::live_status();
        status.output = Some(self.output.name().into());
        Ok(status)
    }
    fn read_presence(&self) -> Option<crate::worker::PresenceSample> {
        Some(self.listing)
    }
    fn output_now(&mut self) -> Option<g6_proto::model::Output> {
        Some(self.output)
    }
    fn found_on(&mut self, output: g6_proto::model::Output) -> bool {
        self.cli_target != Some(output)
    }
    fn mixer(&mut self) -> Option<crate::model::MixerView> {
        None
    }
    fn frame(&mut self, _: &[g6_proto::wire::HidReport]) -> Result<(), String> {
        Ok(())
    }
    fn end_frames(&mut self) {}
}

#[test]
fn worker_reads_drive_hidden_notices_only_for_external_output_changes() {
    use crate::notices::Notice;
    use crate::watch::Known;
    use crate::worker::{Presence, PresenceSample, Queue, Write, serve_parts_seen};
    use g6_proto::model::Output::{Headphones, Speakers};
    use g6_proto::plan::Action;

    for case in [
        "jack",
        "cli",
        "own",
        "late and replug",
        "confirmed before write",
    ] {
        let (mut app, _rx) = test_app();
        app.model.os = crate::os::Os::WINDOWS;
        app.prefs.notifications = true;
        app.hidden = true;
        let at = Instant::now();
        let mut g6 = NoticeG6 {
            output: Speakers,
            listing: PresenceSample {
                state: Presence::Listed,
                at,
            },
            late: case == "late and replug",
            cli_target: (case == "cli").then_some(Headphones),
        };
        let mut known = Known::default();
        let mut turn = |g6: &mut NoticeG6, known: &mut Known, cmd| {
            let now = g6.listing.at;
            known.test_time = Some(now);
            let mut q = Queue::default();
            q.add(cmd);
            let mut result = None;
            serve_parts_seen(g6, q, known, &mut |r| {
                result = Some((r.accepted_output, r.outside_mdmix));
                app.read_done_at(r, now);
            });
            result
        };
        let read = || Cmd::Read { user: false };
        turn(&mut g6, &mut known, read());
        if matches!(case, "own" | "late and replug") {
            turn(
                &mut g6,
                &mut known,
                Cmd::Write(Write {
                    setting: Setting::Output,
                    val: Val::Int(1),
                    target: intent::Target::Hid(Action::SetOutput(Headphones)),
                    on: None,
                }),
            );
        }
        if case == "late and replug" {
            g6.output = Headphones;
            // An unsettled answer cannot consume the attempted target.
            assert_eq!(turn(&mut g6, &mut known, read()), Some((None, false)));
            // The first accepted output confirms the write after more than ten seconds.
            g6.listing.at += Duration::from_secs(11);
            assert_eq!(
                turn(&mut g6, &mut known, read()),
                Some((Some(Headphones), true))
            );
            known.sent(g6.listing.at);
            g6.listing.state = Presence::Absent;
            turn(&mut g6, &mut known, read());
            g6.listing.state = Presence::Listed;
            g6.listing.at += crate::worker::PRESENCE_GAP;
        } else {
            g6.output = Headphones;
        }
        if case == "confirmed before write" {
            known.sent(at);
            turn(
                &mut g6,
                &mut known,
                Cmd::Write(Write {
                    setting: Setting::Eq,
                    val: Val::On(true),
                    target: intent::Target::Hid(Action::Eq(true)),
                    on: Some(Speakers),
                }),
            );
        }
        turn(&mut g6, &mut known, read());
        g6.listing.at += crate::worker::PRESENCE_GAP;
        turn(&mut g6, &mut known, read());
        let expected = if matches!(case, "jack" | "confirmed before write") {
            vec![Notice::Output(Headphones)]
        } else {
            Vec::new()
        };
        assert_eq!(app.notices_sent, expected, "{case}");
    }
}

fn remembered() -> prefs::SavedEffect {
    prefs::SavedEffect {
        effect: Effect::Pulsate,
        period: 0.5,
        colour: Some([12, 34, 56]),
        wheel: false,
    }
}

fn app_remembering(rx_after_new: bool) -> (App, Receiver<Cmd>) {
    let (worker, rx) = Worker::idle();
    let prefs = Prefs {
        effect: rx_after_new.then(remembered),
        ..Prefs::default()
    };
    let mut app = App::new(prefs, worker, LevelsHandle::idle(), None);
    app.model = Model::starting();
    app.fx = Fx::still();
    (app, rx)
}

#[test]
fn the_remembered_effect_starts_after_the_first_good_read_and_stays_out_of_the_cache() {
    let (mut app, rx) = app_remembering(true);
    // A failed read finds no G6: nothing starts, and the effect is still waiting.
    app.read_done(ReadResult {
        status: Err("No G6.".into()),
        ..first_read(None)
    });
    assert!(rx.try_recv().is_err());
    assert!(app.resume.is_some() && app.cached_out.is_none());
    // The light is on in the read: the effect starts, once.
    app.read_done(first_read(Some(true)));
    assert_eq!(
        rx.try_recv(),
        Ok(Cmd::Effect(EffectRun {
            effect: Effect::Pulsate,
            period: 0.5,
            rgb: Some((12, 34, 56)),
            restore: [12, 34, 56],
        }))
    );
    assert!(rx.try_recv().is_err());
    assert_eq!(app.model.effect, Some(Effect::Pulsate));
    assert_eq!(app.prefs.effect, Some(remembered()));
    assert_eq!(
        app.cached_out.as_ref().map(|c| c.status.rgb_enabled),
        Some(Some(true))
    );
    // A later read starts nothing more.
    app.read_done(first_read(Some(true)));
    assert!(rx.try_recv().is_err());
}

/// The light the effect turns on is not a reading: a read that says nothing about the light is cached as it
/// was, though the window then shows the light on.
#[test]
fn the_light_an_effect_turns_on_is_not_cached() {
    let (mut app, rx) = app_remembering(true);
    app.read_done(first_read(None));
    assert!(matches!(rx.try_recv(), Ok(Cmd::Effect(_))));
    assert_eq!(app.model.status.rgb_enabled, Some(true));
    assert_eq!(
        app.cached_out.as_ref().map(|c| c.status.rgb_enabled),
        Some(None)
    );
}

#[test]
fn a_g6_that_powers_up_dark_starts_nothing_and_keeps_the_effect_in_the_prefs() {
    let (mut app, rx) = app_remembering(true);
    app.read_done(first_read(Some(false)));
    assert!(rx.try_recv().is_err());
    assert_eq!(app.model.effect, None);
    assert_eq!(app.prefs.effect, Some(remembered()));
    // The cache has the light off, as read.
    assert_eq!(
        app.cached_out.as_ref().map(|c| c.status.rgb_enabled),
        Some(Some(false))
    );
    // It is not offered again by a later read either.
    app.read_done(first_read(Some(true)));
    assert!(rx.try_recv().is_err());
    // Nothing remembered: nothing starts.
    let (mut none, rx) = app_remembering(false);
    none.read_done(first_read(Some(true)));
    assert!(rx.try_recv().is_err());
}

#[test]
fn a_choice_made_before_the_first_read_drops_the_remembered_effect() {
    let (mut app, rx) = app_remembering(true);
    app.model = crate::sample::Sample::Live.model();
    app.intent(Setting::Colour, intent::rgb_val([1, 2, 3]), Phase::Click);
    assert_eq!(app.prefs.effect, None);
    assert!(app.resume.is_none());
    while rx.try_recv().is_ok() {}
    app.read_done(first_read(Some(true)));
    assert!(rx.try_recv().is_err(), "nothing resumes");
    assert_eq!(app.model.effect, None);
}

// ---- the keyboard's focus on buttons ----

fn chain_app() -> (App, Receiver<Cmd>) {
    let (mut app, rx) = test_app();
    app.page = Page::Chain;
    draw_now(&mut app);
    (app, rx)
}

/// What Tab goes through from nowhere.
fn order(app: &App) -> Vec<Focus> {
    app.hits.tab_order(None).iter().map(|s| s.focus).collect()
}

/// Tab goes through the sidebar, then the chain's stages, their switches and the Direct mode pill in drawing order,
/// each once, then the Settings button, and round again; Shift+Tab goes the other way.
#[test]
fn tab_goes_through_the_chain_in_drawing_order_and_back() {
    let (mut app, _rx) = chain_app();
    let order = order(&app);
    assert_eq!(order[0], Focus::Side(Side::Output), "{order:?}");
    let nav = order
        .iter()
        .position(|f| *f == Focus::Nav(Page::Chain))
        .unwrap();
    assert!(
        matches!(order[nav + 1], Focus::Stage(..)),
        "the page comes after the pages' list: {order:?}"
    );
    assert!(
        matches!(
            order[order.len() - 2..],
            [Focus::Stage(Page::Profiles, _), Focus::Settings]
        ),
        "{order:?}"
    );
    for want in [
        Focus::Switch(Setting::Sbx),
        Focus::Switch(Setting::Eq),
        Focus::Switch(Setting::DirectMode),
        Focus::Stage(Page::Sbx, 2),
    ] {
        assert!(order.contains(&want), "{want:?} in {order:?}");
    }
    // A stage's switch comes right after the stage.
    let sbx = order
        .iter()
        .position(|f| *f == Focus::Stage(Page::Sbx, 2))
        .unwrap();
    assert_eq!(order[sbx + 1], Focus::Switch(Setting::Sbx));
    let mut seen = Vec::new();
    for _ in 0..order.len() {
        assert!(app.focus_next(false));
        seen.push(app.focus.unwrap());
    }
    assert_eq!(seen, order);
    assert!(app.focus_next(false));
    assert_eq!(app.focus, Some(order[0]), "round again");
    assert!(app.focus_next(true));
    assert_eq!(app.focus, order.last().copied());
    assert!(app.focus_next(true));
    assert_eq!(app.focus, Some(order[order.len() - 2]));
    // The Tab key itself takes the same path.
    (app.focus, app.place) = (None, None);
    assert!(app.focus_key(Some(&keys::KeyName::Tab), false));
    assert_eq!(app.focus, Some(order[0]));
}

/// Enter and Space on a focused switch send what a click on it sends, through the same path (one write, the
/// desk's), and a second press flips it back as a second click would.
#[test]
fn enter_and_space_on_a_switch_write_what_a_click_writes() {
    use keys::KeyName as K;
    for key in [K::Enter, K::Space] {
        let (mut clicked, crx) = chain_app();
        let Stop { hit, rect: r, .. } = clicked
            .hits
            .focused(Focus::Switch(Setting::Sbx))
            .expect("the SBX switch");
        let (x, y) = (r.cx(), r.cy());
        assert_eq!(clicked.hits.at(x, y), Some(hit));
        clicked.pressed_at(x, y);
        assert!(!clicked.released_at(x, y));
        let Ok(Cmd::Write(by_click)) = crx.try_recv() else {
            panic!("a click writes");
        };

        let (mut keyed, krx) = chain_app();
        keyed.focus = Some(Focus::Switch(Setting::Sbx));
        assert!(keyed.focus_key(Some(&key), false));
        let Ok(Cmd::Write(by_key)) = krx.try_recv() else {
            panic!("{key:?} writes");
        };
        assert_eq!(
            (by_key.setting, by_key.val),
            (by_click.setting, by_click.val)
        );
        assert!(krx.try_recv().is_err(), "one write");
        assert_eq!(
            keyed.focus,
            Some(Focus::Switch(Setting::Sbx)),
            "the focus stays"
        );
        // Drawn again, the switch's hit asks for the other value, and the focus still names it.
        draw_now(&mut keyed);
        let again = keyed.hits.focused(Focus::Switch(Setting::Sbx)).unwrap();
        assert_ne!(again.hit, hit);
        assert_eq!(keyed.focus, Some(Focus::Switch(Setting::Sbx)));
    }
}

/// A stage opened with Enter shows the way back with the keyboard on it; the back button (Space) returns to the
/// chain with the keyboard on that stage.
#[test]
fn opening_a_page_from_a_stage_and_going_back_hand_the_focus_over() {
    use keys::KeyName as K;
    let (mut app, rx) = chain_app();
    let stage = Focus::Stage(Page::Sbx, 2);
    app.focus = Some(stage);
    assert!(app.focus_key(Some(&K::Enter), false));
    assert_eq!(app.page, Page::Sbx);
    assert_eq!(app.focus, Some(Focus::Back));
    draw_now(&mut app);
    let back = app.hits.focused(Focus::Back).expect("the back button");
    assert_eq!(back.hit, Hit::Back);
    assert!(
        order(&app)
            .windows(2)
            .any(|w| w == [Focus::Nav(Page::Sbx), Focus::Back]),
        "the page's first stop"
    );
    assert_eq!(app.focus, Some(Focus::Back));
    assert!(app.focus_key(Some(&K::Space), false));
    assert_eq!(app.page, Page::Chain);
    assert_eq!(app.focus, Some(stage));
    draw_now(&mut app);
    assert_eq!(app.focus, Some(stage), "the stage is drawn and keeps it");
    assert!(
        app.hits.focused(Focus::Back).is_none(),
        "no back button on the chain"
    );
    assert!(rx.try_recv().is_err(), "nothing written");

    // By the pointer the page opens with no focus (the click test below).
    let r = app.hits.focused(stage).unwrap().rect;
    let (x, y) = (r.x + 8.0, r.y + 8.0);
    app.pressed_at(x, y);
    app.released_at(x, y);
    assert_eq!((app.page, app.focus), (Page::Sbx, None));
    // A page reached from the sidebar has no back button, and the way back is forgotten.
    app.activate_hit(Hit::Nav(Page::Mixer));
    draw_now(&mut app);
    assert!(app.hits.focused(Focus::Back).is_none());
    assert_eq!(app.focus, None);
}

/// A switch that has the keyboard loses it when the G6 goes away (it is drawn inert) and Enter then does nothing;
/// the stages, which write nothing, keep theirs. A focused slider's own rules are unchanged.
#[test]
fn the_focus_leaves_a_gated_switch() {
    use keys::KeyName as K;
    let (mut app, rx) = chain_app();
    app.focus = Some(Focus::Switch(Setting::Eq));
    app.model.conn = Conn::Away("gone".into());
    draw_now(&mut app);
    assert_eq!(app.focus, None, "dropped by the frame that drew it inert");
    app.focus = Some(Focus::Switch(Setting::Eq));
    assert!(!app.focus_key(Some(&K::Enter), false), "gated: not pressed");
    assert_eq!(app.focus, None);
    assert!(app.hits.focused(Focus::Switch(Setting::Eq)).is_none());
    assert!(order(&app).iter().all(|f| !matches!(f, Focus::Switch(_))));
    app.focus = Some(Focus::Switch(Setting::Eq));
    draw_now(&mut app);
    assert_eq!(app.focus, None, "dropped after the frame too");
    app.focus = Some(Focus::Stage(Page::Sbx, 2));
    draw_now(&mut app);
    assert_eq!(app.focus, Some(Focus::Stage(Page::Sbx, 2)));
    assert!(rx.try_recv().is_err());
    // Escape lets a button go, as it lets a slider go.
    assert!(app.focus_key(Some(&K::Escape), false));
    assert_eq!(app.focus, None);
}

/// A held key's repeats press nothing: Space held on a switch writes once, Enter held on a stage opens it once
/// (no ping-pong back through the back button), and the repeats are still the focus's, not the page's.
#[test]
fn held_enter_or_space_presses_a_button_once() {
    use keys::KeyName as K;
    let (mut app, rx) = chain_app();
    app.focus = Some(Focus::Switch(Setting::Sbx));
    assert!(app.focus_key(Some(&K::Space), false));
    assert!(matches!(rx.try_recv(), Ok(Cmd::Write(_))));
    for _ in 0..5 {
        draw_now(&mut app);
        assert!(
            app.focus_key(Some(&K::Space), true),
            "the repeat is swallowed"
        );
    }
    assert!(rx.try_recv().is_err(), "one write for one press");

    let (mut app, _rx) = chain_app();
    app.focus = Some(Focus::Stage(Page::Sbx, 2));
    assert!(app.focus_key(Some(&K::Enter), false));
    for _ in 0..5 {
        draw_now(&mut app);
        assert!(app.focus_key(Some(&K::Enter), true));
    }
    assert_eq!((app.page, app.focus), (Page::Sbx, Some(Focus::Back)));
}

/// Keys before the next frame: the hand-over needs no frame (Enter on the back button right after a stage opened
/// goes back), Tab doesn't walk the old page's order, and a switch's focus isn't dropped on stale hits.
#[test]
fn keys_before_the_next_frame_keep_the_hand_over() {
    use keys::KeyName as K;
    let (mut app, rx) = chain_app();
    let stage = Focus::Stage(Page::Sbx, 2);
    app.focus = Some(stage);
    assert!(app.focus_key(Some(&K::Enter), false));
    assert_eq!(app.focus, Some(Focus::Back));
    assert!(
        app.focus_key(Some(&K::Tab), false),
        "Tab waits for the page"
    );
    assert_eq!(
        app.focus,
        Some(Focus::Back),
        "not walked through the chain's order"
    );
    assert!(app.focus_key(Some(&K::Enter), false));
    assert_eq!((app.page, app.focus), (Page::Chain, Some(stage)));
    // Stale hits: a switch focused now is neither pressed nor dropped; the frame then makes it live.
    app.focus = Some(Focus::Switch(Setting::Sbx));
    assert!(app.focus_key(Some(&K::Space), false));
    assert!(rx.try_recv().is_err());
    assert_eq!(app.focus, Some(Focus::Switch(Setting::Sbx)));
    draw_now(&mut app);
    assert!(app.focus_key(Some(&K::Space), false));
    assert!(matches!(rx.try_recv(), Ok(Cmd::Write(_))));
}

/// Enter or Space on a switch writes the opposite of the value shown at that moment (a pending one included),
/// not what the last frame's hit asked for.
#[test]
fn a_keyed_switch_writes_the_opposite_of_what_is_shown_now() {
    use keys::KeyName as K;
    let (mut app, rx) = chain_app();
    app.focus = Some(Focus::Switch(Setting::Eq));
    let Some(Val::On(was)) = Setting::Eq.current(&app.desk.shown(&app.model)) else {
        panic!("read");
    };
    assert!(app.focus_key(Some(&K::Enter), false));
    let Ok(Cmd::Write(w)) = rx.try_recv() else {
        panic!("a write")
    };
    assert_eq!((w.setting, w.val), (Setting::Eq, Val::On(!was)));
    // No frame in between: the second press flips what is shown now (the pending value), back to `was`.
    assert!(app.focus_key(Some(&K::Enter), false));
    assert_eq!(
        Setting::Eq.current(&app.desk.shown(&app.model)),
        Some(Val::On(was))
    );
}

/// A page opened by a click on a stage has no focus, and the first Tab lands on the back button; one opened by
/// the keyboard has the focus on its back button. A click on the back button leaves no focus either.
#[test]
fn a_click_opens_a_stage_without_focus_and_tab_starts_at_the_back_button() {
    use keys::KeyName as K;
    let (mut app, _rx) = chain_app();
    let stage = Focus::Stage(Page::Sbx, 2);
    let r = app.hits.focused(stage).unwrap().rect;
    app.pressed_at(r.x + 8.0, r.y + 8.0);
    app.released_at(r.x + 8.0, r.y + 8.0);
    assert_eq!((app.page, app.focus), (Page::Sbx, None));
    assert!(
        !app.focus_key(Some(&K::Space), false),
        "no hidden focus to press"
    );
    assert_eq!(app.page, Page::Sbx);
    draw_now(&mut app);
    assert!(app.focus_key(Some(&K::Tab), false));
    assert_eq!(app.focus, Some(Focus::Back));
    // By the pointer, back leaves no focus.
    let b = app.hits.focused(Focus::Back).unwrap().rect;
    app.pressed_at(b.cx(), b.cy());
    app.released_at(b.cx(), b.cy());
    assert_eq!((app.page, app.focus), (Page::Chain, None));
    // By the keyboard, the page opens with the focus on the back button.
    draw_now(&mut app);
    app.focus = Some(stage);
    assert!(app.focus_key(Some(&K::Enter), false));
    assert_eq!((app.page, app.focus), (Page::Sbx, Some(Focus::Back)));
}

#[test]
fn a_press_the_window_lost_does_not_act_on_a_later_release() {
    let (mut app, rx) = test_app();
    draw_now(&mut app);
    let (x, y) = a_writing_control(&app);
    // The control, clicked whole, writes.
    app.pressed_at(x, y);
    assert!(!app.released_at(x, y));
    assert!(rx.try_recv().is_ok(), "a whole click writes");
    while rx.try_recv().is_ok() {}
    // The press, the focus lost, then a release over the same control: nothing.
    app.pressed_at(x, y);
    app.focus_lost();
    assert!(app.pressed.is_none());
    assert!(!app.released_at(x, y));
    assert!(rx.try_recv().is_err(), "the lost press must not write");
}

#[test]
fn a_press_in_the_dialog_the_window_lost_does_not_act_on_a_later_release() {
    // Where a whole click in the dialog changes something.
    let hot = {
        let (mut app, _) = test_app();
        app.dialog = Some(dialog::form_at(
            &app.prefs,
            &app.model,
            0,
            crate::update::UNCHECKED,
        ));
        draw_now(&mut app);
        let f = app.dialog.as_mut().unwrap();
        (0..1100)
            .step_by(3)
            .flat_map(|x| (0..720).step_by(3).map(move |y| (x as f32, y as f32)))
            .find(|&(x, y)| {
                f.press(x, y, Mods::default(), 1);
                matches!(f.release(x, y), Out::Changed { .. } | Out::Closed)
            })
            .expect("a control in the dialog")
    };
    let (mut app, _) = test_app();
    app.dialog = Some(dialog::form_at(
        &app.prefs,
        &app.model,
        0,
        crate::update::UNCHECKED,
    ));
    draw_now(&mut app);
    app.pressed_at(hot.0, hot.1);
    app.focus_lost();
    let out = app.dialog.as_mut().unwrap().release(hot.0, hot.1);
    assert!(
        matches!(out, Out::None | Out::Unused | Out::Redraw),
        "the lost press acted: {out:?}"
    );
}

#[test]
fn a_click_before_the_focus_was_lost_is_not_half_of_a_double_click() {
    let (mut app, _) = test_app();
    assert_eq!(app.clicks(30.0, 30.0), 1);
    assert_eq!(app.clicks(30.0, 30.0), 2);
    app.focus_lost();
    assert_eq!(app.clicks(30.0, 30.0), 1);
}

#[test]
fn a_dropdown_chooses_only_for_a_press_that_began_on_its_list() {
    let (mut app, rx) = test_app();
    let items = vec![
        MenuItem::new(Hit::Set(Setting::DirectMode, Val::On(false)), "Off"),
        MenuItem::new(Hit::Set(Setting::DirectMode, Val::On(true)), "On"),
    ];
    let model = app.model.clone();
    let open = |app: &mut App| {
        app.model = model.clone();
        app.fx.menu = Some(Menu::new(items.clone(), 200.0, 200.0, false));
        draw_now(app);
    };
    open(&mut app);
    let m = app.fx.menu.as_mut().unwrap();
    let (x, y) = (0..720)
        .flat_map(|x| (0..720).map(move |y| (x as f32, y as f32)))
        .find(|&(x, y)| {
            m.pointer(x, y);
            m.contains(x, y) && m.chosen().is_some()
        })
        .expect("a point on the list");
    // A release with no press of its own picks nothing and leaves the list open.
    app.released_at(x, y);
    assert!(app.fx.menu.is_some());
    assert!(rx.try_recv().is_err());
    // A press and a release on the list choose, and close it.
    app.pressed_at(x, y);
    app.released_at(x, y);
    assert!(app.fx.menu.is_none());
    // A press the window lost, then a release: nothing again.
    open(&mut app);
    app.desk.pending.clear();
    while rx.try_recv().is_ok() {}
    app.pressed_at(x, y);
    app.focus_lost();
    app.released_at(x, y);
    assert!(app.fx.menu.is_some());
    assert!(rx.try_recv().is_err() && app.desk.pending.is_empty());
}

/// A dropdown's list is frosted when the window's backdrop is really there, and follows the setting at the next
/// opening: not with the backdrop off, not where the system can't show one or refuses it.
#[test]
fn a_dropdown_list_is_frosted_only_with_a_backdrop_in_effect() {
    struct Sys {
        available: bool,
        takes: bool,
    }
    impl frost::System for Sys {
        fn available(&mut self) -> bool {
            self.available
        }
        fn set(&mut self, _: Backdrop) -> bool {
            self.takes
        }
    }
    let (mut app, _rx) = test_app();
    app.model = crate::sample::Sample::Busy.model();
    app.page = Page::Equalizer;
    draw_now(&mut app);
    let s = Setting::EqPreset;
    assert!(app.hits.rect_of(Hit::Open(s)).is_some());
    let mut opened = |want, available, takes| {
        app.frost = Frost::default();
        let pal = app.pal();
        app.frost
            .sync(want, true, &pal, &mut Sys { available, takes });
        app.open_menu(s);
        app.fx.menu.take().expect("a list").look().glass
    };
    for want in [Backdrop::Mica, Backdrop::Acrylic] {
        let glass = opened(want, true, true).expect("frosted");
        assert!(glass != mdshared_ui::menu::Glass::DEFAULT, "fill only");
        assert!(opened(want, false, true).is_none(), "no such system");
        assert!(opened(want, true, false).is_none(), "refused");
    }
    assert!(opened(Backdrop::Off, true, true).is_none());
}

/// What a read brings is blurred anew under an open frosted list; a frame without news is not.
#[test]
fn a_read_renews_the_blur_under_an_open_list() {
    let (mut app, _rx) = test_app();
    app.fx.menu = Some(crate::fx::choices(
        Setting::DacFilter,
        &app.model,
        Rect::new(300.0, 200.0, 200.0, 28.0),
        true,
    ));
    let taken = |app: &App| app.fx.menu.as_ref().expect("a list").glass_taken();
    draw_now(&mut app);
    draw_now(&mut app);
    assert_eq!(taken(&app), 1);
    app.read_done(first_read(Some(true)));
    draw_now(&mut app);
    assert_eq!(taken(&app), 2);
}

/// Quitting in good time is heard by whoever waits: nothing was asked for, so nothing is started again, and the window's
/// worker is told to leave. Once: a second ending changes nothing.
#[test]
fn quitting_with_nobody_waiting_starts_nothing() {
    let (mut app, rx) = test_app();
    app.tear_down();
    assert_eq!(app.start_again, None);
    assert!(matches!(
        rx.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Disconnected)
    ));
    assert!(app.device_idle);
    app.asked.fetch_add(1, SeqCst);
    app.tear_down();
    assert_eq!(app.start_again, None);
}

/// A start that ended because this copy was there, and whose window this copy never came to show, is made up for: the
/// app is started again as this one ends. One whose window was shown is not.
#[test]
fn a_start_accepted_just_before_quitting_is_started_again() {
    let (mut app, _rx) = test_app();
    app.asked.fetch_add(1, SeqCst);
    app.tear_down();
    assert_eq!(app.start_again, Some(false));
    let (mut app, _rx) = test_app();
    app.asked.fetch_add(1, SeqCst);
    app.answered += 1;
    app.tear_down();
    assert_eq!(app.start_again, None);
}

/// A window that could not be made again ends the loop, and the worker is stopped all the same: a running effect's
/// colour is put back.
#[test]
fn a_failed_window_still_stops_the_worker() {
    let (mut app, rx) = test_app();
    app.failed = true;
    app.loop_ended();
    assert!(matches!(
        rx.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Disconnected)
    ));
}

/// Each loss of the icon has the whole grace period, also one just after the icon came: the wake set for the start finds
/// time left and is set again.
#[test]
fn every_loss_of_the_icon_has_the_whole_grace_period() {
    use mdshared_ui::tray::Presence;
    let (mut app, _rx) = test_app();
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    app.start_grace(start);
    app.icon_seen(Presence::Shown, true, at(500));
    app.icon_seen(Presence::Hidden, true, at(4800));
    assert!(
        !app.grace_over(at(5000), true, false),
        "0.2 s after it went"
    );
    assert!(app.tray_grace, "and another wake is set");
    app.icon_seen(Presence::Hidden, true, at(6000));
    assert!(app.grace_over(at(9800), true, false), "still gone");
    // One never taken shows the window at the end of the first; one that is there doesn't.
    app.start_grace(at(20_000));
    assert!(app.grace_over(at(25_000), true, false));
    app.start_grace(at(30_000));
    app.icon_seen(Presence::Shown, true, at(31_000));
    assert!(!app.grace_over(at(35_000), true, true));
    // A window on screen has no use for it.
    app.icon_seen(Presence::Hidden, false, at(40_000));
    assert!(app.grace_until.is_none());
}

/// The start at sign-in row follows the last click: an answer that was asked for before it changes nothing, whenever it
/// comes, except that a failure is said.
#[test]
fn a_late_answer_does_not_undo_a_fresh_click() {
    use crate::autostart::{Answer, State};
    let (mut app, _rx) = test_app();
    app.model.os = crate::os::Os::WINDOWS;
    app.open_dialog(3);
    let before = app.autostart_clicks;
    app.apply_setting(dialog::AUTOSTART, &Value::Choice(1));
    assert_eq!(app.model.autostart, State::Ours);
    assert!(app.prefs.tray, "the icon goes on with it");
    app.autostart_answer(
        before,
        Answer {
            set: None,
            state: State::Off,
        },
    );
    assert_eq!(
        app.model.autostart,
        State::Ours,
        "asked for before the click"
    );
    // The click's own answer counts, also when the system refused.
    app.autostart_answer(
        app.autostart_clicks,
        Answer {
            set: Some((true, Err("refused".into()))),
            state: State::Disabled,
        },
    );
    assert_eq!(app.model.autostart, State::Disabled);
    assert!(app.fx.toasts.current().any(|(_, t)| t.text == "refused"));
}

/// The entry is asked for when Settings opens, and only where its row is.
#[test]
fn settings_asks_for_the_sign_in_entry_only_where_it_shows_it() {
    use crate::autostart::State;
    for (row, after) in [(true, State::Off), (false, State::Disabled)] {
        let (mut app, _rx) = test_app();
        app.model.os.autostart = row;
        app.model.autostart = State::Disabled;
        app.open_dialog(0);
        assert_eq!(app.model.autostart, after);
    }
}

/// Quitting right after clicks on the start at sign-in row waits for the thread that makes them (macOS), and only once
/// the device worker was told to stop.
#[test]
fn quitting_makes_the_last_clicks_on_start_at_sign_in() {
    use std::sync::mpsc::RecvTimeoutError;
    let (mut app, worker) = test_app();
    let (tx, made) = std::sync::mpsc::channel();
    let asks = crate::autostart::Asks::start(move |_, set| {
        // The worker's commands end when it is stopped. Given up on before quitting gives up on this thread.
        let end = loop {
            match worker.recv_timeout(Duration::from_secs(2)) {
                Ok(_) => {}
                Err(e) => break e,
            }
        };
        std::thread::sleep(Duration::from_millis(50));
        let _ = tx.send((set, end));
    });
    asks.ask(1, Some(true));
    asks.ask(2, Some(false));
    app.autostart_asks = Some(asks);
    app.tear_down();
    let stopped = RecvTimeoutError::Disconnected;
    assert_eq!(
        made.try_iter().collect::<Vec<_>>(),
        [(Some(true), stopped), (Some(false), stopped)]
    );
}

/// A start asks for longer than the copy before it can take to quit: the worker's wait while playback is still to be
/// unmuted, then the icon's thread, and on macOS the changes to Open at login, with a good second over for the rest.
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
#[test]
fn a_start_outwaits_the_longest_quit() {
    let mut quit = crate::worker::STOP_MUTED + g6_osaudio::desktop::TRAY_STOP;
    if cfg!(target_os = "macos") {
        quit += crate::autostart::QUIT_WAIT;
    }
    assert!(CLAIM_WAIT >= quit + Duration::from_millis(1500));
}

/// Windows: a start made while the first copy quits, which shows and publishes no window any more, waits for it and is
/// then the first; one that never goes is given up on.
#[cfg(windows)]
#[test]
fn a_start_waits_for_a_copy_that_quits() {
    use mdshared_app::single_mutex::{Instance, acquire};
    let id = format!("g6-gui-test-{}", std::process::id());
    let Instance::First(first) = acquire(&id) else {
        panic!("a name of this test's own");
    };
    assert!(claim_with(&id, Duration::from_millis(300), false).is_none());
    let quits = std::thread::spawn(move || {
        // Longer than the worker's wait, its own bound on quitting.
        std::thread::sleep(Duration::from_millis(1500));
        drop(first);
    });
    assert!(claim_with(&id, CLAIM_WAIT, false).is_some());
    quits.join().expect("quit");
}

/// Hidden into the tray, a window is not on screen and the meter stops polling, unless the Music effect follows the
/// level; shown again, it is back on screen.
#[test]
fn a_window_hidden_in_the_tray_polls_no_level_unless_music_runs() {
    let (mut app, _rx) = test_app();
    app.page = Page::Mixer;
    app.drawn_once = true;
    assert!(app.on_screen());
    app.hide_window();
    assert!(!app.on_screen());
    assert!(!app.meter_seen());
    assert!(!app.levels.running());
    // Music follows the level wherever the window is, hidden too
    app.model.effect = Some(Effect::Music);
    app.sync_meter();
    assert!(app.levels.running());
    app.model.effect = None;
    app.sync_meter();
    assert!(!app.levels.running());
    app.show_window();
    assert!(app.on_screen());
}

/// Without an icon (Linux has no tray icon in this app yet; a panel may have no StatusNotifierItem host) every tray
/// option is on, and still the window can't be lost: a `--tray` start shows it, and closing or minimising never
/// hides it.
#[test]
fn without_an_icon_the_window_never_hides() {
    let (mut app, _rx) = test_app();
    app.prefs.tray = true;
    app.prefs.close_to_tray = true;
    app.prefs.minimize_to_tray = true;
    app.prefs.start_minimized = true;
    assert!(app.tray.is_none());
    assert!(!app.icon_shown());
    #[cfg(target_os = "macos")]
    {
        app.bundled = true;
    }
    app.start_hidden = app.prefs.starts_hidden(true) && app.may_hide();
    assert!(app.start_hidden, "a --tray start asks to stay hidden");
    app.without_icon();
    assert!(
        !app.start_hidden && !app.hidden,
        "shown, since nothing could bring it back"
    );
    assert!(
        !app.prefs.close_hides(app.icon_shown()),
        "closing ends the app instead"
    );
    assert!(
        !app.prefs.minimize_hides(app.icon_shown()),
        "minimising keeps it on the taskbar"
    );
    // and the grace period at a hidden start shows it too
    assert!(super::tray::grace_shows(true, app.icon_shown()));
}

/// A folder of one test's own for the locks, and the id used in it.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn lock_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("g6-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// A start as `run` makes it, with its locks in `dir` (the old versions' in `dir/data`).
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn start_in(
    dir: &std::path::Path,
    tray: bool,
    args: &[&str],
    wait: std::time::Duration,
) -> Result<OneCopy, ()> {
    let args: Vec<std::ffi::OsString> = args.iter().map(Into::into).collect();
    claim_with(
        || mdshared_app::single_local::acquire_in(dir, "g6-test"),
        || match old_lock(&dir.join("data")) {
            Ok(f) => Ok(Some(f)),
            Err(None) => Err(()),
            Err(Some(_)) => Ok(None),
        },
        tray,
        &args,
        false,
        wait,
    )
}

/// macOS and Linux: a second start hands what it has to the first copy and ends, one with `--tray` says only that it
/// is one in the background, and the lock is free again when the first copy is gone.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_second_start_asks_the_first_for_its_window_and_ends() {
    use std::time::Duration;
    let dir = lock_dir("single");
    let wait = Duration::from_secs(5);
    let mut first = start_in(&dir, false, &[], wait).expect("runs");
    let (woken, wakes) = std::sync::mpsc::channel();
    let handovers = first
        .guard
        .as_mut()
        .expect("a lock")
        .listen(move || {
            let _ = woken.send(());
        })
        .expect("listens");
    assert!(
        start_in(&dir, true, &["--x=1"], wait).is_err(),
        "at sign-in"
    );
    assert!(wakes.recv_timeout(wait).is_ok());
    assert_eq!(handovers.try_iter().last(), Some(vec![BACKGROUND.into()]));
    assert!(start_in(&dir, false, &["--x=1"], wait).is_err());
    assert!(wakes.recv_timeout(wait).is_ok(), "the first is asked");
    assert_eq!(handovers.try_iter().last(), Some(vec!["--x=1".into()]));
    first.let_go(true);
    assert!(start_in(&dir, true, &[], wait).is_ok_and(|c| c.guard.is_some() && c._old.is_some()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A start made while the first copy is on its way out (it answers nobody any more) waits for its lock and runs, one in
/// the background too.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_start_while_the_first_copy_quits_runs_after_it() {
    use std::time::Duration;
    let wait = Duration::from_secs(5);
    for tray in [false, true] {
        let dir = lock_dir(if tray { "quitting-tray" } else { "quitting" });
        let mut first = start_in(&dir, false, &[], wait).expect("runs");
        // As `tear_down` does: the receiver goes first, the lock when the device worker is done.
        drop(first.guard.as_mut().expect("a lock").listen(|| {}));
        let quits = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(700));
            first.let_go(true);
        });
        assert!(start_in(&dir, tray, &[], wait).is_ok_and(|c| c.guard.is_some()));
        quits.join().expect("quit");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// What second starts handed over, at the window: one that isn't in the background shows it, and quitting takes the ones
/// nobody came to: the app is started again for them, hidden if all were in the background.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn second_starts_are_answered_or_made_up_for() {
    let app_with = |starts: &[&[&str]]| {
        let (mut app, _) = test_app();
        app.hidden = true;
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        for args in starts {
            let args: Vec<std::ffi::OsString> = args.iter().map(Into::into).collect();
            tx.send(args).expect("room");
            app.asked.fetch_add(1, SeqCst);
        }
        app.handovers = Some(rx);
        (app, tx)
    };
    let (mut app, tx) = app_with(&[&[BACKGROUND]]);
    app.second_starts();
    assert!(app.hidden, "in the background: nothing shows");
    tx.send(vec![]).expect("room");
    app.asked.fetch_add(1, SeqCst);
    app.second_starts();
    assert!(!app.hidden);
    app.tear_down();
    assert_eq!(app.start_again, None, "all answered");
    assert!(tx.send(vec![]).is_err(), "and refused from then on");
    for (starts, again) in [
        (&[&[BACKGROUND][..]][..], Some(true)),
        (&[&[BACKGROUND][..], &[][..]][..], Some(false)),
        (&[&["--activation-token=t"][..]][..], Some(false)),
    ] {
        let (mut app, _tx) = app_with(starts);
        app.tear_down();
        assert_eq!(app.start_again, again, "{starts:?}");
        assert!(app.handovers.is_none() && app.device_idle);
    }
}

/// Linux: between Quit and the app's ending, while a Wayland window leaves the screen, a second start isn't answered:
/// the app is started again for it.
#[cfg(target_os = "linux")]
#[test]
fn a_start_while_the_window_leaves_is_made_up_for() {
    let (mut app, _rx) = test_app();
    let (tx, rx) = std::sync::mpsc::sync_channel(8);
    app.handovers = Some(rx);
    app.quitting = true;
    app.let_window_go();
    tx.send(vec![]).expect("room");
    app.asked.fetch_add(1, SeqCst);
    app.second_starts();
    assert_eq!(app.answered, 0);
    app.tear_down();
    assert_eq!(app.start_again, Some(false));
}

/// Linux: a window that was let go had the focus taken with it, though winit doesn't say so, and a token that no window
/// was made with is not kept for a later one.
#[cfg(target_os = "linux")]
#[test]
fn nothing_of_a_window_let_go_is_kept_for_the_next() {
    let (mut app, _rx) = test_app();
    assert!(app.focused);
    app.let_window_go();
    assert!(!app.focused);
    app.activation = Some("kwin-1".into());
    app.window_shown();
    assert_eq!(app.activation, None);
}

/// A first copy that never answers, or whose device worker never ended: the start gives up after its wait.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_start_gives_up_on_a_first_copy_that_does_not_answer() {
    use std::time::Duration;
    let dir = lock_dir("hung");
    let first = start_in(&dir, false, &[], Duration::from_secs(5)).expect("runs");
    // It never listens.
    let asked = std::time::Instant::now();
    assert!(start_in(&dir, false, &[], Duration::from_millis(600)).is_err());
    let took = asked.elapsed();
    assert!(took >= Duration::from_millis(600) && took < Duration::from_secs(4));
    first.let_go(false);
    assert!(
        start_in(&dir, true, &[], Duration::ZERO).is_err(),
        "a lock not let go stays with the process"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A copy of 0.7.0 holds only its lock file: a start beside it ends, and takes that file too once it is free, so an
/// old copy started later ends.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn an_older_copy_and_this_one_do_not_run_side_by_side() {
    use std::time::Duration;
    let dir = lock_dir("older");
    let wait = Duration::from_millis(200);
    let old = old_lock(&dir.join("data")).expect("0.7.0 runs");
    assert!(start_in(&dir, false, &[], wait).is_err());
    assert!(start_in(&dir, true, &[], wait).is_err());
    // One that quits just then is waited for.
    let quits = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        drop(old);
    });
    let _this = start_in(&dir, false, &[], Duration::from_secs(5)).expect("runs");
    quits.join().expect("quit");
    assert!(
        matches!(old_lock(&dir.join("data")), Err(None)),
        "0.7.0 would end"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Locks that can't be made (a file where their folder should be) are not "another copy": the start runs.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn locks_that_cannot_be_made_let_the_start_run() {
    let file = std::env::temp_dir().join(format!("g6-single-file-{}", std::process::id()));
    std::fs::write(&file, b"").expect("a file");
    let got = start_in(&file, false, &[], std::time::Duration::ZERO);
    assert!(matches!(old_lock(&file), Err(Some(why)) if !why.is_empty()));
    let _ = std::fs::remove_file(&file);
    assert!(got.is_ok_and(|c| c.guard.is_none() && c._old.is_none()));
}

/// Linux: the launcher's activation token comes out of what a second start hands over; anything else is left.
#[cfg(target_os = "linux")]
#[test]
fn a_second_starts_activation_token_is_read() {
    let read = |a: &[&str]| activation_token(&a.iter().map(Into::into).collect::<Vec<_>>());
    assert_eq!(read(&["--activation-token=kwin-1"]), Some("kwin-1".into()));
    for none in [
        &[][..],
        &["--activation-token="],
        &["--activation-token=a\nb"],
        &["kwin-1"],
    ] {
        assert_eq!(read(none), None, "{none:?}");
    }
}

// ---- the colour picker's writes ----

/// The app with a Pulsate running and remembered, and the colour picker open on the colour shown.
fn picker_over_an_effect() -> (App, Receiver<Cmd>) {
    let (mut app, rx) = test_app();
    app.page = Page::Lighting;
    app.model.colour = Some([12, 34, 56]);
    app.model.status.rgb_enabled = Some(true);
    app.model.effect = Some(Effect::Pulsate);
    app.prefs.effect = Some(remembered());
    let original = Setting::Colour.current(&app.desk.shown(&app.model));
    app.fx.pick = Some(pick::ColourPick::open(
        Rect::new(40.0, 80.0, 120.0, 28.0),
        [12, 34, 56],
        original,
    ));
    app.model.effect_period = Some(0.5);
    let before = app.effect_before();
    if let Some(pk) = &mut app.fx.pick {
        pk.effect_before = before;
    }
    while rx.try_recv().is_ok() {}
    (app, rx)
}

/// A colour picked stops the running effect before its write and the prefs forget the effect, as the Colour row's
/// own choice does; the picker still records what it sent.
#[test]
fn a_picked_colour_stops_the_running_effect_and_forgets_it() {
    let (mut app, rx) = picker_over_an_effect();
    let v = intent::rgb_val([200, 10, 10]);
    app.write_colour(v, Phase::Drag);
    let sent: Vec<Cmd> = rx.try_iter().collect();
    assert!(
        matches!(
            sent.as_slice(),
            [Cmd::StopEffect { restore: false }, Cmd::Write(w)] if w.setting == Setting::Colour && w.val == v
        ),
        "{sent:?}"
    );
    assert_eq!(app.model.effect, None);
    assert_eq!(app.prefs.effect, None);
    assert_eq!(app.fx.pick.as_ref().and_then(|pk| pk.sent), Some(v));
}

/// A colour the desk's tick releases while the picker is open counts as sent. A drag that went out on another colour,
/// then on the colour from before the open, then held a third colour back for the throttle that the tick sent: a
/// cancel puts the colour from before the open back (it went out last as the picker knew it, but not as the G6 has it).
#[test]
fn a_cancel_puts_back_a_colour_the_tick_sent() {
    let (mut app, rx) = picker_over_an_effect();
    let original = intent::rgb_val([12, 34, 56]);
    let a = intent::rgb_val([1, 1, 1]);
    let b = intent::rgb_val([200, 10, 10]);
    let sent = |app: &App| app.fx.pick.as_ref().and_then(|pk| pk.sent);
    app.write_colour(a, Phase::Drag);
    assert_eq!(sent(&app), Some(a));
    app.test_now += crate::desk::THROTTLE;
    app.write_colour(original, Phase::Drag);
    assert_eq!(sent(&app), Some(original));
    app.write_colour(b, Phase::Drag);
    assert_eq!(sent(&app), Some(original), "b waits for the throttle");
    while rx.try_recv().is_ok() {}
    let later = app.now() + crate::desk::THROTTLE;
    let cmd = app
        .desk
        .tick(&app.model, later)
        .expect("the waiting colour");
    app.send_ticked(cmd);
    assert!(matches!(rx.try_recv(), Ok(Cmd::Write(w)) if w.val == b));
    assert_eq!(sent(&app), Some(b));
    app.close_picker(false);
    let back: Vec<Cmd> = rx.try_iter().collect();
    assert!(
        matches!(
            back.as_slice(),
            [Cmd::Write(w), Cmd::Effect(_)] if w.setting == Setting::Colour && w.val == original
        ),
        "{back:?}"
    );
}

/// The G6 goes away in the turn that wrote a picked colour: the picker closes, and the colour picked after it, which
/// was still waiting, isn't sent any more.
#[test]
fn a_picker_closed_by_the_g6_going_away_sends_nothing_more() {
    use crate::worker::{Presence, PresenceReading, PresenceSample};

    let (mut app, _) = picker_over_an_effect();
    let at = Instant::now();
    let a = intent::rgb_val([1, 1, 1]);
    let b = intent::rgb_val([200, 10, 10]);
    let mut drag = |v| {
        app.desk
            .intent(&app.model, Setting::Colour, v, Phase::Drag, at)
    };
    assert!(matches!(drag(a).unwrap(), Some(Cmd::Write(w)) if w.val == a));
    assert!(drag(b).unwrap().is_none());
    app.read_done_at(
        ReadResult {
            writes: vec![crate::worker::WriteOutcome {
                setting: Setting::Colour,
                val: a,
                result: Ok(()),
                follow_up: None,
                recheck: false,
            }],
            status: Err("gone".into()),
            presence: Some(PresenceReading::WithStatus(PresenceSample {
                state: Presence::Absent,
                at,
            })),
            ..first_read(None)
        },
        at,
    );
    assert!(app.fx.pick.is_none());
    assert_eq!(app.desk.dragging(), None);
    let later = at + crate::desk::THROTTLE * 2;
    assert!(app.desk.tick(&app.model, later).is_none());
}

#[test]
fn cancelling_a_released_picker_drag_cannot_undo_back_to_its_preview() {
    let (mut app, rx) = picker_over_an_effect();
    let s = Setting::Colour;
    let original = s.current(&app.model).unwrap();
    let preview = intent::rgb_val([128, 46, 99]);
    let now = app.now();
    let answer = |app: &mut App, val| {
        let mut read = first_read(Some(true));
        read.writes.push(crate::worker::WriteOutcome {
            setting: s,
            val,
            result: Ok(()),
            follow_up: None,
            recheck: false,
        });
        app.desk.reconcile(&mut app.model, read, now)
    };
    app.write_colour(preview, Phase::Drag);
    app.write_colour(preview, Phase::Release);
    assert!(
        rx.try_iter()
            .any(|c| matches!(c, Cmd::Write(w) if w.val == preview))
    );
    answer(&mut app, preview);
    assert!(
        app.desk
            .undo
            .is_some_and(|u| u.setting == s && u.after == preview)
    );

    app.close_picker(false);
    assert!(
        rx.try_iter()
            .any(|c| matches!(c, Cmd::Write(w) if w.val == original))
    );
    assert!(app.desk.undo.is_none());
    let said = answer(&mut app, original).expect("a toast").text;
    assert!(!said.contains("Ctrl+Z"), "{said}");
    assert!(app.desk.undo(&app.model, now).is_err(), "nothing to undo");
}

/// A drag that went out on another colour, then on the colour from before the open, and held a third back: a cancel
/// drops the held one from the pending values too, so the row shows what went last and nothing waits on the held one.
#[test]
fn a_cancel_drops_a_held_colour_from_pending() {
    let (mut app, rx) = picker_over_an_effect();
    let original = intent::rgb_val([12, 34, 56]);
    app.write_colour(intent::rgb_val([1, 1, 1]), Phase::Drag);
    app.test_now += crate::desk::THROTTLE;
    app.write_colour(original, Phase::Drag);
    app.write_colour(intent::rgb_val([200, 10, 10]), Phase::Drag);
    while rx.try_recv().is_ok() {}
    app.close_picker(false);
    assert_eq!(
        Setting::Colour.current(&app.desk.shown(&app.model)),
        Some(original)
    );
    assert_eq!(
        app.desk.pending.get(&Setting::Colour).map(|p| p.val),
        Some(original)
    );
    let back: Vec<Cmd> = rx.try_iter().collect();
    assert!(
        matches!(back.as_slice(), [Cmd::Effect(r)] if r.rgb == Some((12, 34, 56))),
        "{back:?}"
    );
}

/// A cancel restarts the effect in the colour it ran in when the picker opened, not the colour picked meanwhile: a
/// Pulsate with no colour known starts again with none (its red), not in the green that was picked.
#[test]
fn a_cancel_restarts_the_effect_in_its_own_colour() {
    let (mut app, rx) = picker_over_an_effect();
    app.model.colour = None;
    let before = app.effect_before();
    if let Some(pk) = &mut app.fx.pick {
        pk.effect_before = before;
        pk.original = None;
    }
    app.write_colour(intent::rgb_val([0, 200, 0]), Phase::Click);
    while rx.try_recv().is_ok() {}
    app.close_picker(false);
    let back: Vec<Cmd> = rx.try_iter().collect();
    let red = intent::rgb_val(intent::RESTORE_DEFAULT);
    assert!(
        matches!(
            back.as_slice(),
            [Cmd::Write(w), Cmd::Effect(r)]
                if w.setting == Setting::Colour && w.val == red
                    && r.rgb.is_none() && r.effect == Effect::Pulsate
        ),
        "{back:?}"
    );
    assert_eq!(
        Setting::Colour.current(&app.desk.shown(&app.model)),
        Some(red),
        "the row shows the red the effect runs in"
    );
}

/// An effect the prefs remember but that is not running (a resume still waiting) is not lost to a pick and a
/// cancel: the prefs' record and the resume come back, and nothing is started.
#[test]
fn a_cancel_keeps_a_remembered_effect_that_was_not_running() {
    let (mut app, rx) = picker_over_an_effect();
    app.model.effect = None;
    app.resume = Some(remembered());
    let before = app.effect_before();
    if let Some(pk) = &mut app.fx.pick {
        pk.effect_before = before;
    }
    app.write_colour(intent::rgb_val([0, 200, 0]), Phase::Click);
    assert_eq!(app.prefs.effect, None);
    assert_eq!(app.resume, None);
    while rx.try_recv().is_ok() {}
    app.close_picker(false);
    assert!(
        !rx.try_iter().any(|c| matches!(c, Cmd::Effect(_))),
        "nothing ran, so nothing starts"
    );
    assert_eq!(app.model.effect, None);
    assert_eq!(app.prefs.effect, Some(remembered()));
    assert_eq!(app.resume, Some(remembered()));
}

/// Accept, or a press on the marker where it stands, with the colour unchanged writes nothing, so the running effect
/// is left running and remembered: stopping it alone would freeze the light on an effect frame.
#[test]
fn an_unchanged_pick_leaves_the_effect_running() {
    let (mut app, rx) = picker_over_an_effect();
    let same = intent::rgb_val([12, 34, 56]);
    app.write_colour(same, Phase::Drag);
    app.write_colour(same, Phase::Release);
    app.close_picker(true);
    let sent: Vec<Cmd> = rx.try_iter().collect();
    assert!(sent.is_empty(), "{sent:?}");
    assert_eq!(app.model.effect, Some(Effect::Pulsate));
    assert_eq!(app.prefs.effect, Some(remembered()));
}

/// A colour the throttle held back leaves the effect running until the tick sends it; the stop then goes first.
#[test]
fn a_throttled_colour_stops_the_effect_when_it_goes() {
    let (mut app, rx) = picker_over_an_effect();
    let v = intent::rgb_val([200, 10, 10]);
    // A first drag goes at once and stops the effect; put the effect back to watch the next, throttled one.
    app.write_colour(intent::rgb_val([1, 1, 1]), Phase::Drag);
    while rx.try_recv().is_ok() {}
    app.model.effect = Some(Effect::Pulsate);
    app.prefs.effect = Some(remembered());
    app.write_colour(v, Phase::Drag);
    assert!(rx.try_recv().is_err(), "held back by the throttle");
    assert_eq!(app.model.effect, Some(Effect::Pulsate));
    let later = Instant::now() + crate::desk::THROTTLE * 2;
    let cmd = app
        .desk
        .tick(&app.model, later)
        .expect("the waiting colour");
    app.send_ticked(cmd);
    let sent: Vec<Cmd> = rx.try_iter().collect();
    assert!(
        matches!(sent.as_slice(), [Cmd::StopEffect { restore: false }, Cmd::Write(w)] if w.val == v),
        "{sent:?}"
    );
    assert_eq!(app.prefs.effect, None);
}

/// A cancel after a colour went restores the colour and starts the effect it stopped again, at its period, with the
/// prefs' record back.
#[test]
fn a_cancel_starts_again_the_effect_the_pick_stopped() {
    let (mut app, rx) = picker_over_an_effect();
    app.write_colour(intent::rgb_val([200, 10, 10]), Phase::Drag);
    app.write_colour(intent::rgb_val([200, 10, 10]), Phase::Release);
    assert_eq!(app.model.effect, None);
    while rx.try_recv().is_ok() {}
    app.close_picker(false);
    let sent: Vec<Cmd> = rx.try_iter().collect();
    assert!(
        matches!(
            sent.as_slice(),
            [Cmd::Write(w), Cmd::Effect(r)] if w.val == intent::rgb_val([12, 34, 56]) && r.period == 0.5
        ),
        "{sent:?}"
    );
    assert_eq!(app.model.effect, Some(Effect::Pulsate));
    assert_eq!(app.prefs.effect, Some(remembered()));
}

/// A profile deleted elsewhere since the window drew it is not "Deleted" again: the toast says it is gone.
#[test]
fn deleting_a_profile_gone_from_the_file_says_so() {
    let (mut app, _rx) = test_app();
    app.model
        .saved
        .profiles
        .push(g6_device::lighting_store::LightingProfile {
            name: "Old".into(),
            ..Default::default()
        });
    STORE_FAIL.with(|f| f.borrow_mut().file = Some(Default::default()));
    let toasts = job_toasts(&mut app, Job::DeleteLighting(Saved::of("Old")));
    STORE_FAIL.with(|f| *f.borrow_mut() = StoreFail::default());
    assert_eq!(toasts, ["Old is no longer saved."]);
    assert!(app.model.saved.profiles.is_empty());
}

/// A size is kept only when the window can have it; rounded.
#[test]
fn only_a_size_the_window_can_have_is_kept() {
    assert_eq!(super::kept_size(1180.4, 779.6), Some((1180, 780)));
    assert_eq!(super::kept_size(100.0, 100.0), None);
    assert_eq!(super::kept_size(0.0, 0.0), None);
}

/// Linux on Wayland: hiding in the tray lets the window go; the pointer goes with it, and what the next window is
/// made from (the prefs) is kept (here without a window: nothing changes).
#[cfg(target_os = "linux")]
#[test]
fn letting_the_window_go_forgets_the_pointer_and_keeps_the_geometry() {
    let (mut app, _rx) = test_app();
    app.pointer = Some((10.0, 20.0));
    app.prefs.size = Some((900, 700));
    app.prefs.maximized = true;
    app.let_window_go();
    assert_eq!(app.pointer, None);
    assert!(app.window.is_none() && app.let_go);
    assert_eq!(app.prefs.size, Some((900, 700)));
    assert!(app.prefs.maximized);
}

/// A G6 for the profile tests: each write's value goes into its status (as `Setting::put` shows a pending one), and
/// the reports it was sent are kept.
struct ProfileG6 {
    m: crate::model::Model,
    sent: Vec<(Setting, Val, Vec<g6_proto::wire::HidReport>)>,
    cascade: bool,
}

impl crate::worker::Device for ProfileG6 {
    fn send(
        &mut self,
        w: &crate::worker::Write,
        reports: &[g6_proto::wire::HidReport],
    ) -> Result<(), String> {
        self.sent.push((w.setting, w.val, reports.to_vec()));
        w.setting.put(w.val, &mut self.m);
        if self.cascade
            && matches!(w.setting, Setting::EffectOn(_))
            && self
                .m
                .status
                .sbx
                .is_some_and(|effects| effects.iter().all(|e| e.enabled != Some(true)))
        {
            Setting::Sbx.put(Val::On(false), &mut self.m);
            Setting::Eq.put(Val::On(false), &mut self.m);
        }
        Ok(())
    }
    fn os_write(&mut self, _w: &crate::worker::Write, _os: &intent::OsWrite) -> Result<(), String> {
        Ok(())
    }
    fn read(&mut self) -> Result<g6_proto::status::DeviceStatus, String> {
        Ok(self.m.status.clone())
    }
    fn mixer(&mut self) -> Option<crate::model::MixerView> {
        None
    }
    fn frame(&mut self, _reports: &[g6_proto::wire::HidReport]) -> Result<(), String> {
        Ok(())
    }
    fn end_frames(&mut self) {}
}

/// What the window sent goes to `g6` through the worker's own loop, and its read-backs come back to the window.
fn through(app: &mut App, rx: &Receiver<Cmd>, g6: &mut ProfileG6) {
    let (tx, worker_rx) = std::sync::mpsc::channel();
    for c in rx.try_iter() {
        tx.send(c).unwrap();
    }
    drop(tx);
    let mut results = Vec::new();
    crate::worker::run(g6, &worker_rx, &crate::worker::Peak::default(), &mut |r| {
        results.push(r)
    });
    for r in results {
        app.read_done(r);
    }
}

/// A file of the tests' own in the system's temporary folder, gone at the end.
struct TempFile(std::path::PathBuf);

impl TempFile {
    fn new(name: &str) -> TempFile {
        let p =
            std::env::temp_dir().join(format!("g6-gui-test-{}-{name}.json", std::process::id()));
        let _ = std::fs::remove_file(&p);
        TempFile(p)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn toasts(app: &App) -> Vec<String> {
    app.fx
        .toasts
        .current()
        .map(|(_, t)| t.text.clone())
        .collect()
}

/// Saved from the window, then loaded back onto a G6 whose settings changed since: exactly the profile's settings
/// that differ are sent, each with the command line's reports for it, the page takes them, and the profile is said
/// once. Saving again gives the same file.
#[test]
fn a_saved_profile_loads_back_exactly_its_settings() {
    let (mut app, rx) = test_app();
    app.model = crate::sample::Sample::Busy.model();
    app.model.effect = None;
    let first = TempFile::new("round-trip");
    let said = app.save_profile_to(&first.0);
    assert!(said.starts_with("Saved "), "{said}");
    let text = std::fs::read_to_string(&first.0).unwrap();
    assert!(text.contains("\"g6_profile\": 1"), "{text}");
    // The G6 changes five settings after the save.
    let changed = [
        (
            Setting::Sbx,
            Val::On(app.model.status.sbx_enabled != Some(true)),
        ),
        (Setting::EffectLevel(0), Val::Int(13)),
        (Setting::EqBand(3), Val::Int(-45)),
        (
            Setting::MicBoost,
            Val::Int(if app.model.status.mic_boost_db == Some(30) {
                0
            } else {
                30
            }),
        ),
        (
            Setting::VolumeRing,
            Val::On(app.model.status.ring_enabled != Some(true)),
        ),
    ];
    let mut g6 = ProfileG6 {
        m: app.model.clone(),
        sent: Vec::new(),
        cascade: false,
    };
    for (s, v) in changed {
        assert_ne!(s.current(&app.model), Some(v), "{s:?} changes");
        s.put(v, &mut app.model);
        s.put(v, &mut g6.m);
    }
    // What the command line would send for the file.
    let actions = g6_cli::profile::load_profile_actions(first.0.to_str().unwrap()).unwrap();
    let profile = intent::profile_intents(&actions, &app.model).unwrap();
    app.model.heard = app.model.status.clone();
    let mut want: Vec<Setting> = profile
        .iter()
        .filter_map(|&(s, v)| {
            (matches!(
                s,
                Setting::EffectOn(_) | Setting::Sbx | Setting::ScoutMode | Setting::Eq
            ) || s.confirmed(v, &app.model) != Some(true))
            .then_some(s)
        })
        .collect();
    let count = want.len();
    while rx.try_recv().is_ok() {}
    let said = app.load_profile_from(&first.0);
    assert!(said.starts_with("Loading "), "{said}");
    assert!(said.contains(&format!("{count} settings")), "{said}");
    through(&mut app, &rx, &mut g6);
    let sent: Vec<Setting> = g6.sent.iter().map(|(s, _, _)| *s).collect();
    let mut got = sent.clone();
    want.sort();
    got.sort();
    assert_eq!(got, want, "only changes and their linked switches are sent");
    for (s, v, reports) in &g6.sent {
        let i = profile.iter().position(|(ps, _)| ps == s).unwrap();
        assert_eq!(profile[i].1, *v, "{s:?} goes back to the profile's value");
        // Byte for byte what `g6 --profile-load` sends for it.
        let cli: Vec<g6_proto::wire::HidReport> = actions[i]
            .check()
            .map(|_| ())
            .and_then(|_| {
                struct Offline;
                impl g6_proto::plan::Host for Offline {
                    fn toggle_target(
                        &mut self,
                    ) -> Result<g6_proto::model::Output, g6_proto::wire::ProtoError>
                    {
                        Ok(g6_proto::model::Output::Speakers)
                    }
                    fn current_output(&mut self) -> g6_proto::model::Output {
                        g6_proto::model::Output::Headphones
                    }
                }
                actions[i].batches(&mut Offline)
            })
            .unwrap()
            .into_iter()
            .flat_map(|b| match b {
                g6_proto::wire::Batch::Hid(r) => r,
                g6_proto::wire::Batch::Usb(_) => panic!("{s:?}: not HID"),
            })
            .collect();
        assert_eq!(reports, &cli, "{s:?}");
    }
    assert!(app.desk.pending.is_empty(), "every value answered");
    assert_eq!(
        toasts(&app).last().map(String::as_str),
        Some(
            format!(
                "Loaded {}: {count} settings set.",
                first.0.file_name().unwrap().to_string_lossy()
            )
            .as_str()
        )
    );
    // A loaded profile leaves no Undo step.
    assert!(app.desk.undo.is_none());
    // The G6 is back where the file was saved.
    let second = TempFile::new("round-trip-again");
    assert!(app.save_profile_to(&second.0).starts_with("Saved "));
    assert_eq!(std::fs::read_to_string(&second.0).unwrap(), text);
}

#[test]
fn profile_switches_effects_without_losing_sbx_or_eq_and_restores_smart_volume() {
    use g6_proto::model::SbxControl;

    let (mut app, rx) = test_app();
    let surround = Setting::EffectOn(SbxControl::Surround.index() as u8);
    let bass = Setting::EffectOn(SbxControl::Bass.index() as u8);
    let smart_level = Setting::EffectLevel(SbxControl::SmartVolume.index() as u8);
    for (s, v) in [
        (Setting::DirectMode, Val::On(false)),
        (Setting::Sbx, Val::On(true)),
        (Setting::Eq, Val::On(true)),
        (Setting::SmartMode, Val::Int(2)),
        (smart_level, Val::Int(74)),
    ] {
        s.put(v, &mut app.model);
    }
    for i in 0..5 {
        let s = Setting::EffectOn(i);
        s.put(Val::On(s == surround), &mut app.model);
    }
    app.model.heard = app.model.status.clone();
    let mut g6 = ProfileG6 {
        m: app.model.clone(),
        sent: Vec::new(),
        cascade: true,
    };
    let values = [
        (surround, Val::On(false)),
        (bass, Val::On(true)),
        (Setting::SmartMode, Val::Int(0)),
        (smart_level, Val::Int(74)),
        (Setting::Sbx, Val::On(true)),
        (Setting::Eq, Val::On(true)),
    ];
    for cmd in app.desk.load_profile(&app.model, "Bass", &values).unwrap() {
        app.send(cmd);
    }
    through(&mut app, &rx, &mut g6);
    for (s, v) in values {
        assert_eq!(s.current(&g6.m), Some(v), "{s:?}");
    }
    assert_eq!(
        g6.sent.iter().map(|(s, _, _)| *s).collect::<Vec<_>>(),
        values.map(|(s, _)| s)
    );
}

#[test]
fn profile_load_sends_an_unanswered_value_even_when_it_matches_the_display() {
    let (mut app, _) = test_app();
    let setting = Setting::MicBoost;
    setting.put(Val::Int(10), &mut app.model);
    app.model.heard.mic_boost_db = None;
    let writes = app
        .desk
        .load_profile(&app.model, "Studio", &[(setting, Val::Int(10))])
        .unwrap();
    assert!(matches!(writes.as_slice(), [Cmd::Write(w)] if w.setting == setting));
}

#[test]
fn profile_save_appends_json_and_uses_only_the_values_the_g6_answered() {
    let (mut app, _) = test_app();
    app.model.stale = true;
    app.model.status.mic_boost_db = Some(20);
    app.model.heard.mic_boost_db = None;
    let studio = TempFile::new("Studio");
    std::fs::write(&studio.0, "keep this").unwrap();
    let said = app.save_profile_to(&studio.0.with_extension(""));
    assert!(said.ends_with("already exists. Choose it in the list to replace it."));
    assert_eq!(std::fs::read(&studio.0).unwrap(), b"keep this");
    let bass = TempFile::new("Bass 2.0");
    let said = app.save_profile_to(&bass.0.with_extension(""));
    assert!(said.starts_with("Saved "), "{said}");
    let profile = g6_cli::profile::load_profile_actions(bass.0.to_str().unwrap()).unwrap();
    assert!(
        !profile
            .iter()
            .any(|a| matches!(a, g6_proto::plan::Action::MicBoost(_)))
    );
}

#[test]
fn a_failed_read_discards_the_waiting_slider_value_and_stale_device_press() {
    let (mut app, _) = test_app();
    let at = Instant::now();
    let s = Setting::EqPreamp;
    let mut drag = |v| {
        app.desk
            .intent(&app.model, s, Val::Int(v), Phase::Drag, at)
            .unwrap()
    };
    assert!(drag(20).is_some());
    assert!(drag(30).is_none());
    app.pressed = Some(Hit::Set(Setting::Eq, Val::On(true)));
    app.read_done_at(
        ReadResult {
            status: Err("gone".into()),
            writes: vec![crate::worker::WriteOutcome {
                setting: s,
                val: Val::Int(20),
                result: Ok(()),
                follow_up: None,
                recheck: false,
            }],
            ..first_read(None)
        },
        at,
    );
    assert!(app.pressed.is_none());
    let due = at + crate::desk::THROTTLE * 2;
    assert!(app.desk.tick(&app.model, due).is_none());
    assert!(app.desk.end_gesture(&mut app.model, s, due).0.is_none());
    app.pressed = Some(Hit::Retry);
    app.read_done_at(
        ReadResult {
            status: Err("still gone".into()),
            ..first_read(None)
        },
        at,
    );
    assert_eq!(app.pressed, Some(Hit::Retry));
}

#[test]
fn profile_save_waits_for_output_settings_but_allows_direct_mode_without_decoder() {
    let (mut app, _) = test_app();
    let file = TempFile::new("profile-partial-output");
    app.model.status.direct_mode = Some(false);
    app.model.status.eq_enabled = Some(true);
    app.model.heard = app.model.status.clone();
    app.model.heard.eq_enabled = None;
    let retry = "The G6 left some settings out. Try again in a moment.";
    assert_eq!(app.save_profile_to(&file.0), retry);
    assert!(!file.0.exists());
    app.model.heard = app.model.status.clone();
    app.model.heard.output = None;
    assert_eq!(app.save_profile_to(&file.0), retry);
    assert!(!file.0.exists());
    app.model.status.direct_mode = Some(true);
    app.model.heard = app.model.status.clone();
    app.model.heard.decoder_mode = None;
    app.model.stale = true;
    assert!(app.save_profile_to(&file.0).starts_with("Saved "));
}

#[test]
fn a_change_of_output_clears_only_a_per_output_choice_press() {
    use g6_proto::model::Output::{Headphones, Speakers};

    for press in [
        Hit::Set(Setting::SmartMode, Val::Int(2)),
        Hit::Open(Setting::SmartMode),
        Hit::Set(Setting::Aec, Val::On(true)),
        Hit::Nav(Page::Mixer),
    ] {
        let (mut app, _) = test_app();
        app.model.status.output = Some(Speakers.name().into());
        app.pressed = Some(press);
        let mut read = first_read(None);
        read.status.as_mut().unwrap().output = Some(Headphones.name().into());
        read.outside = Some(Headphones);
        app.read_done(read);
        let kept = !matches!(press, Hit::Set(Setting::SmartMode, _));
        assert_eq!(app.pressed, kept.then_some(press));
    }
}

/// A file that is refused (not a profile, a setting a profile can't hold, a value out of range, nothing in it) writes
/// nothing and says why; so does a G6 that isn't there.
#[test]
fn an_invalid_profile_writes_nothing() {
    let (mut app, rx) = test_app();
    app.model = crate::sample::Sample::Busy.model();
    let file = TempFile::new("invalid");
    for (body, why) in [
        ("{ not json", "not valid JSON"),
        ("{\"g6_profile\": 2, \"settings\": {}}", "not a G6 profile"),
        (
            "{\"g6_profile\": 1, \"settings\": {\"set-output\": \"Speakers\"}}",
            "cannot hold: set-output",
        ),
        (
            "{\"g6_profile\": 1, \"settings\": {\"sbx\": \"Disabled\", \"sbx-surround-value\": 500}}",
            "500",
        ),
        (
            "{\"g6_profile\": 1, \"settings\": {\"sbx\": \"Disabled\", \"eq-band\": [[\"3k\", 2]]}}",
            "3k",
        ),
        ("{\"g6_profile\": 1, \"settings\": {}}", "holds no settings"),
    ] {
        std::fs::write(&file.0, body).unwrap();
        while rx.try_recv().is_ok() {}
        let said = app.load_profile_from(&file.0);
        assert!(
            said.contains("was not loaded, nothing was changed"),
            "{body}: {said}"
        );
        assert!(said.contains(why), "{body}: {said}");
        assert!(rx.try_recv().is_err(), "{body}: nothing is sent");
        assert!(app.desk.pending.is_empty(), "{body}: nothing is pending");
    }
    // A file that isn't there.
    let gone = TempFile::new("missing");
    assert!(app.load_profile_from(&gone.0).contains("was not loaded"));
    assert!(rx.try_recv().is_err());
    // A good file with the G6 away.
    std::fs::write(
        &file.0,
        "{\"g6_profile\": 1, \"settings\": {\"sbx\": \"Enabled\"}}",
    )
    .unwrap();
    app.model.conn = Conn::Away("No G6 could be found.".into());
    assert!(app.load_profile_from(&file.0).contains("not connected"));
    assert!(app.save_profile_to(&file.0).contains("not connected"));
    assert!(rx.try_recv().is_err());
}

/// The Profiles page's buttons are keyboard controls like the others, and a press with the G6 away says why at once
/// (before any file chooser).
#[test]
fn the_profile_buttons_are_reached_by_tab_and_refuse_without_the_g6() {
    let (mut app, _rx) = test_app();
    app.set_page(Page::Profiles);
    draw_now(&mut app);
    let order: Vec<Hit> = app
        .hits
        .tab_order(None)
        .into_iter()
        .map(|s| s.hit)
        .collect();
    for f in intent::ProfileFile::ALL {
        let hit = Hit::Run(Job::Profile(f));
        assert!(order.contains(&hit), "Tab reaches {f:?}: {order:?}");
    }
    // Tab to Save…, then Enter presses it: with the G6 there it asks for a file (no chooser in the tests, so it
    // says so), and nothing is written.
    app.focus = Some(Focus::Run(Job::Profile(intent::ProfileFile::Save)));
    app.fx = Fx::still();
    assert!(app.focus_key(Some(&keys::KeyName::Enter), false));
    assert!(!toasts(&app).is_empty(), "the press is answered");
    app.model.conn = Conn::Away("No G6 could be found.".into());
    app.fx = Fx::still();
    app.run_job(Job::Profile(intent::ProfileFile::Save));
    assert!(toasts(&app).iter().any(|t| t.contains("not connected")));
    assert!(app.choosing.is_none());
}

/// The G6 switched to the other output while an EQ slider was held: the slider is out of the hand, and neither the
/// pointer's next move nor its release writes the old output's value to the new one.
#[test]
fn a_switch_outside_the_window_takes_an_eq_slider_out_of_the_hand() {
    use g6_proto::model::Output;
    let switched = |app: &App| {
        let mut status = app.model.status.clone();
        let to = if status.output.as_deref() == Some("Speakers") {
            Output::Headphones
        } else {
            Output::Speakers
        };
        status.output = Some(to.name().into());
        ReadResult {
            status: Ok(status),
            outside: Some(to),
            ..first_read(None)
        }
    };
    for (s, page, let_go) in [
        (Setting::EqPreamp, Page::Equalizer, true),
        (Setting::MasterVolume, Page::Mixer, false),
    ] {
        let (mut app, rx) = test_app();
        app.model = crate::sample::Sample::Busy.model();
        app.page = page;
        draw_now(&mut app);
        let r = app.hits.rect_of(Hit::Slide(s)).expect("the slider");
        app.grab(s, r, r.cx(), r.cy());
        assert!(app.capture.is_some());
        while rx.try_recv().is_ok() {}
        let mut r2 = switched(&app);
        r2.mixer = app.model.mixer.clone();
        app.read_done(r2);
        assert_eq!(app.capture.is_none(), let_go, "{s:?}");
        app.pointer_moved(r.x + 1.0, r.y + 1.0);
        app.let_go();
        let wrote = rx.try_iter().any(|c| matches!(c, Cmd::Write(_)));
        assert_eq!(wrote, !let_go, "{s:?}");
    }
}

/// "Mute while switching output" is on from the start unless the settings file says otherwise, and a change reaches the
/// worker at once.
#[test]
fn muting_while_switching_follows_the_settings() {
    for on in [true, false] {
        let (worker, _rx) = Worker::idle();
        let prefs = Prefs {
            mute_switch: on,
            ..Prefs::default()
        };
        let mut app = App::new(prefs, worker, LevelsHandle::idle(), None);
        assert_eq!(app.worker.mutes_switches(), on);
        app.open_dialog(1);
        app.dialog_outcome(Out::Changed {
            id: dialog::MUTE_SWITCH,
            value: Value::Choice(usize::from(!on)),
        });
        assert_eq!(app.prefs.mute_switch, !on);
        assert_eq!(app.worker.mutes_switches(), !on);
    }
}

/// What a read that finds the G6 on the other output gives.
fn other_output(app: &App) -> ReadResult {
    use g6_proto::model::Output;
    let mut status = app.model.status.clone();
    let to = if status.output.as_deref() == Some("Speakers") {
        Output::Headphones
    } else {
        Output::Speakers
    };
    status.output = Some(to.name().into());
    ReadResult {
        status: Ok(status),
        mixer: app.model.mixer.clone(),
        outside: Some(to),
        ..first_read(None)
    }
}

fn busy_app(page: Page) -> (App, Receiver<Cmd>) {
    let (mut app, rx) = test_app();
    app.model = crate::sample::Sample::Busy.model();
    app.page = page;
    draw_now(&mut app);
    (app, rx)
}

/// Only a list of the output's own choices closes when the output changes, and only when it does.
#[test]
fn an_open_list_closes_only_for_the_output_it_belongs_to() {
    for (s, page, meant, open) in [
        (Setting::EqPreset, Page::Equalizer, false, false),
        (Setting::DacFilter, Page::Playback, false, true),
        // opened for the output a switch of ours is on its way to
        (Setting::EqPreset, Page::Equalizer, true, true),
    ] {
        let (mut app, _rx) = busy_app(page);
        let r = other_output(&app);
        if meant {
            let i = i64::from(r.outside == Some(g6_proto::model::Output::Headphones));
            app.intent(Setting::Output, Val::Int(i), Phase::Click);
        }
        app.open_menu(s);
        assert!(app.fx.menu.is_some(), "{s:?}");
        app.read_done(r);
        assert_eq!(app.fx.menu.is_some(), open, "{s:?}, meant {meant}");
    }
}

/// An arrow key held down while the output changes, by itself or from the tray, moves nothing on the new output until it
/// is pressed again. The focus stays on the slider.
#[test]
fn a_held_key_stops_at_the_output_s_change() {
    use keys::KeyName as K;
    for (s, page, stops, tray) in [
        (Setting::EqPreamp, Page::Equalizer, true, false),
        (Setting::EqPreamp, Page::Equalizer, true, true),
        (Setting::MasterVolume, Page::Mixer, false, false),
    ] {
        let case = format!("{s:?}, tray {tray}");
        let (mut app, rx) = busy_app(page);
        app.focus = Some(Focus::Slide(s));
        let wrote = || {
            rx.try_iter()
                .any(|c| matches!(c, Cmd::Write(w) if w.setting == s))
        };
        let val = |app: &App| s.current(&app.desk.shown(&app.model));
        let held = |app: &mut App| app.focus_key(Some(&K::Right), true);
        assert!(app.focus_key(Some(&K::Right), false));
        assert!(wrote(), "{case}: pressed");
        assert!(held(&mut app));
        if tray {
            let now = Setting::Output.current(&app.model);
            let other = if now == Some(Val::Int(0)) { 1 } else { 0 };
            app.intent(Setting::Output, Val::Int(other), Phase::Click);
            assert!(wrote(), "{case}: what was held goes ahead of the switch");
        } else {
            let r = other_output(&app);
            app.read_done(r);
        }
        assert_eq!(app.desk.dragging(), (!stops).then_some(s), "{case}");
        let before = val(&app);
        assert!(held(&mut app), "{case}: the key stays the slider's");
        assert_eq!(val(&app) == before, stops, "{case}");
        // neither the held key nor its coming up sends anything to the new output
        let due = app.desk.tick(&app.model, Instant::now() + LATER);
        assert_eq!(due.is_none(), stops, "{case}");
        app.release_keys();
        if stops {
            assert!(!wrote(), "{case}");
        }
        assert_eq!(app.focus, Some(Focus::Slide(s)), "{case}");
        assert!(!app.lost, "{case}");
        // pressed again it moves the new output's value, and goes on as it is held
        let before = val(&app);
        assert!(app.focus_key(Some(&K::Right), false));
        let one = val(&app);
        assert_ne!(one, before, "{case}");
        assert!(held(&mut app));
        assert_ne!(val(&app), one, "{case}");
    }
}

/// Past the throttle's wait.
const LATER: Duration = Duration::from_secs(1);

/// With the window in the tray, that playback is still muted waits to be said until it is back, unless it was unmuted.
#[test]
fn still_muted_is_said_once_the_window_is_seen() {
    let muted = "Playback is still muted: ...";
    for unmuted_meanwhile in [false, true] {
        let (mut app, _rx) = busy_app(Page::Playback);
        let notice = |app: &App, text: &str| ReadResult {
            mixer: app.model.mixer.clone(),
            mute_notice: Some(text.into()),
            ..first_read(None)
        };
        app.hidden = true;
        app.prefs.notifications = true;
        let r = notice(&app, muted);
        app.read_done(r);
        app.say_kept();
        assert!(toasts(&app).is_empty(), "nobody would see it");
        if unmuted_meanwhile {
            let r = notice(&app, crate::quiet::UNMUTED);
            app.read_done(r);
        }
        app.hidden = false;
        app.say_kept();
        let want: &[&str] = if unmuted_meanwhile { &[] } else { &[muted] };
        assert_eq!(toasts(&app), want);
        app.say_kept();
        assert_eq!(toasts(&app), want, "once");
        assert!(app.notices_sent.is_empty());
    }
    // in sight it is said at once
    let (mut app, _rx) = busy_app(Page::Playback);
    app.read_done(ReadResult {
        mute_notice: Some(muted.into()),
        ..first_read(None)
    });
    assert_eq!(toasts(&app), [muted]);
}

/// The output switched from the tray while an EQ slider is held: the slider is out of the hand.
#[test]
fn a_switch_from_the_tray_takes_an_eq_slider_out_of_the_hand() {
    for (s, page, let_go) in [
        (Setting::EqPreamp, Page::Equalizer, true),
        (Setting::MasterVolume, Page::Mixer, false),
    ] {
        let (mut app, _rx) = busy_app(page);
        let r = app.hits.rect_of(Hit::Slide(s)).expect("the slider");
        app.grab(s, r, r.cx(), r.cy());
        assert!(app.capture.is_some());
        let now = Setting::Output.current(&app.model);
        let other = if now == Some(Val::Int(0)) { 1 } else { 0 };
        app.intent(Setting::Output, Val::Int(other), Phase::Click);
        assert_eq!(app.capture.is_none(), let_go, "{s:?}");
    }
}

#[test]
fn a_key_pressed_during_the_swap_does_not_nudge_after_failure() {
    use keys::KeyName as K;
    let (mut app, rx) = keyboard::full(Page::Playback);
    app.focus = Some(Focus::Slide(Setting::MasterVolume));
    draw_now(&mut app);
    app.updates.phase = crate::update::Phase::Installing;
    app.key_down(Some(&K::Right), None, false);
    assert!(app.held_over.contains(&K::Right));
    app.updates.failed("test failure");
    app.key_down(Some(&K::Right), None, true);
    assert!(rx.try_recv().is_err());
    app.key_up(Some(&K::Right));
    app.key_down(Some(&K::Right), None, false);
    assert!(matches!(rx.try_recv(), Ok(Cmd::Write(_))));
}

#[test]
fn an_update_restart_satisfies_a_start_received_while_quitting() {
    let (mut app, _) = test_app();
    app.asked.store(1, SeqCst);
    app.restart = Some((std::path::PathBuf::from("mdmix"), true));
    app.tear_down();
    assert_eq!(app.start_again, None);
    assert!(!app.restart.unwrap().1);
}

pub(super) fn downloaded_fixture(app: &mut App) -> crate::update::Payload {
    app.updates
        .checked(Ok(Some(update_offer())), Instant::now(), true);
    let offer = app.updates.begin_download().unwrap();
    crate::update::Payload::download(offer, &|_, _, _| Ok(b"payload".to_vec())).unwrap()
}

#[test]
fn quitting_ignores_a_download_already_queued() {
    let (mut app, _) = test_app();
    let payload = downloaded_fixture(&mut app);
    app.tear_down();
    assert!(!app.update_event(updates::Event::Downloaded(Ok(payload))));
    assert_eq!(app.updates.phase, crate::update::Phase::Downloading);
    assert!(app.downloaded_update.is_none());
    assert_eq!(app.update_tick(Instant::now()), None);
}

#[test]
fn quitting_cancels_preparing_and_timed_out_updates_without_recovery() {
    for timed_out in [false, true] {
        let (mut app, _) = test_app();
        let (worker, _, finish) = Worker::idle_with_completion();
        app.worker = worker;
        let payload = downloaded_fixture(&mut app);
        app.prepare_swap(payload);
        let deadline = app.drain_deadline.unwrap();
        if timed_out {
            app.update_tick(deadline);
        }
        finish.send(()).unwrap();
        app.tear_down();
        assert!(app.downloaded_update.is_none());
        assert!(app.drain_deadline.is_none());
        assert_eq!(
            app.update_tick_with(deadline, |_| panic!("replaced a worker after Quit")),
            None
        );
        assert_ne!(app.updates.phase, crate::update::Phase::Installing);
        assert!(app.update_swap.is_none());
    }
}

#[test]
fn a_finished_download_waits_for_a_sound_test() {
    let (mut app, _) = test_app();
    let (worker, _, _finish) = Worker::idle_with_completion();
    app.worker = worker;
    let payload = downloaded_fixture(&mut app);
    app.sounding = true;
    assert!(!app.update_event(updates::Event::Downloaded(Ok(payload))));
    assert_eq!(app.updates.phase, crate::update::Phase::Downloading);
    assert!(app.downloaded_update.is_some());
    app.sounding = false;
    app.update_tick(Instant::now());
    assert_eq!(app.updates.phase, crate::update::Phase::Preparing);
}

#[test]
fn the_long_update_error_leaves_the_whole_sidebar_at_minimum_size() {
    let (mut app, _) = keyboard::full(Page::Mixer);
    let size = (760.0, 600.0);
    draw_sized(&mut app, 0.0, size, Bitmap::new(760, 600));
    let plain = Page::ALL.map(|page| app.hits.rect_of(Hit::Nav(page)).unwrap());
    let now = Instant::now();
    app.updates.checked(Ok(Some(update_offer())), now, true);
    app.updates.failed(crate::update::DRAIN_TIMEOUT);
    draw_sized(&mut app, 0.0, size, Bitmap::new(760, 600));
    let banner = app
        .hits
        .focused(Focus::Run(Job::Update(crate::update::Action::Later)))
        .unwrap();
    assert!(banner.rect.right() <= size.0 && banner.rect.bottom() <= app.view.y);
    for (page, plain) in Page::ALL.into_iter().zip(plain) {
        let hit = Hit::Nav(page);
        let rect = app.hits.rect_of(hit).expect("whole sidebar");
        assert_eq!((rect.w, rect.h), (plain.w, plain.h));
        assert!(rect.y >= banner.rect.bottom() && rect.bottom() <= size.1);
    }
}

#[test]
fn an_output_switch_started_during_the_drain_stays_quiet_after_failure() {
    use g6_proto::model::Output;
    let (mut app, _) = test_app();
    app.prefs.notifications = true;
    app.model.os = crate::os::Os::WINDOWS;
    app.hidden = true;
    let now = Instant::now();
    let mut first = first_read(None);
    first.accepted_output = Some(Output::Speakers);
    app.read_done_at(first, now);
    app.updates.phase = crate::update::Phase::Preparing;
    let mut attempt = first_read(None);
    attempt.switch_attempted = Some(Output::Headphones);
    app.read_done_at(attempt, now);
    app.updates.failed("test failure");
    let mut result = first_read(None);
    result.accepted_output = Some(Output::Headphones);
    result.outside = Some(Output::Headphones);
    result.outside_mdmix = true;
    app.read_done_at(result, now);
    assert!(app.notices_sent.is_empty());
}
