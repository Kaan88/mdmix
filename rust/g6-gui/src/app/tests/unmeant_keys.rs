//! Tests that no key writes to the G6 what a person didn't mean: a key held since before its control had the keyboard,
//! one with another modifier, one pressed on a list that changed, one pressed after the G6 went away; and that the
//! keyboard is where it is expected after the window was left or a dialog closed.

use super::super::keyboard::word_key;
use super::keyboard::*;
use super::*;
use crate::sample::Sample;
use keys::KeyName as K;

/// Something done to the window in one of a test's variants.
type Step = fn(&mut App);

/// A choice that is at none of its segments (Direct mode on: the G6 reports no decoder mode) has nothing beside it for
/// the arrows, which write nothing; Enter picks the first.
#[test]
fn the_arrows_write_nothing_on_a_choice_with_nothing_chosen() {
    let f = Focus::Choice(Setting::DecoderMode);
    for key in [K::Enter, K::Space] {
        let (mut app, rx) = app_on(Page::Playback, Sample::Live);
        app.model.status.direct_mode = Some(true);
        app.model.status.decoder_mode = None;
        draw_all(&mut app);
        app.focus = Some(f);
        for arrow in [K::Left, K::Right] {
            press(&mut app, arrow.clone());
            hold(&mut app, arrow);
        }
        assert!(written(&rx).is_empty());
        press(&mut app, key.clone());
        hold(&mut app, key);
        assert_eq!(written(&rx), [(Setting::DecoderMode, Val::Int(0))]);
        // Now there is one shown, and a segment beside it.
        press(&mut app, K::Right);
        assert_eq!(written(&rx), [(Setting::DecoderMode, Val::Int(1))]);
    }
}

/// A key held to scroll the page never moves a slider: not one that has the keyboard again when the G6 is back, nor one
/// whose Windows volume is read late. A new press of the key does, and its repeats go on with that.
#[test]
fn a_key_held_on_the_page_never_moves_a_slider_that_comes_back() {
    let f = Focus::Slide(Setting::MasterVolume);
    let gone: [Step; 2] = [
        |app| app.model.conn = Conn::Away("gone".into()),
        |app| app.model.mixer = None,
    ];
    for key in [K::Down, K::PageUp, K::End] {
        for take in gone {
            let (mut app, rx) = app_on(Page::Playback, Sample::Busy);
            app.focus = Some(f);
            draw_all(&mut app);
            let was = app.model.clone();
            take(&mut app);
            draw_all(&mut app);
            press(&mut app, key.clone());
            hold(&mut app, key.clone());
            app.model = was;
            draw_all(&mut app);
            assert_eq!(app.focus, None, "the key is the page's now");
            hold(&mut app, key.clone());
            assert!(written(&rx).is_empty(), "{key:?}");
            assert!(app.desk.pending.is_empty());
            app.key_up(Some(&key));
            app.focus = Some(Focus::Gear(0));
            app.mods.shift = true;
            press(&mut app, K::Tab);
            app.mods.shift = false;
            assert_eq!(app.focus, Some(f));
            press(&mut app, key.clone());
            assert_eq!(written(&rx).len(), 1, "{key:?}");
        }
    }
}

/// The rule on its own: a slider that got the keyboard under a key that was held, however that came, isn't moved by
/// the key's repeats. A gesture a press began goes on with them.
#[test]
fn a_repeat_never_starts_to_move_a_slider() {
    let s = Setting::MasterVolume;
    let (mut app, rx) = app_on(Page::Playback, Sample::Busy);
    app.focus = Some(Focus::Slide(s));
    for key in [K::Down, K::PageUp, K::End] {
        hold(&mut app, key);
    }
    assert!(written(&rx).is_empty() && app.desk.pending.is_empty());
    let now = |app: &App| s.current(&app.desk.shown(&app.model));
    let Some(Val::Int(was)) = now(&app) else {
        panic!("a volume");
    };
    press(&mut app, K::Down);
    hold(&mut app, K::Down);
    assert_eq!(now(&app), Some(Val::Int(was - 11)), "a held key goes on");
}

/// A key that was down when the window got the focus presses nothing until it is let go: its repeats, and on X11 the
/// first of them, which comes as a press.
#[test]
fn a_key_held_since_before_the_window_had_the_focus_presses_nothing() {
    let slider = Focus::Slide(Setting::MasterVolume);
    let switch = Focus::Switch(Setting::SpdifDirect);
    for (f, key) in [(slider, K::Down), (slider, K::End), (switch, K::Enter)] {
        let (mut app, rx) = app_on(Page::Playback, Sample::Busy);
        app.focus = Some(f);
        app.key_held_over(Some(key.clone()));
        // Windows: only repeats follow.
        hold(&mut app, key.clone());
        // X11: a press, then repeats.
        press(&mut app, key.clone());
        hold(&mut app, key.clone());
        assert!(written(&rx).is_empty(), "{f:?} {key:?}");
        app.key_up(Some(&key));
        press(&mut app, key.clone());
        assert_eq!(written(&rx).len(), 1, "{f:?} {key:?}");
        // The window left without the key's release: the key is like any other when it is back.
        app.key_held_over(Some(key));
        app.focus_lost();
        assert!(app.held_over.is_empty());
    }
    // Nor does it move the colour in the picker.
    let (mut app, rx) = app_on(Page::Lighting, Sample::Busy);
    app.open_picker();
    let colour = app.fx.pick.as_ref().unwrap().colour();
    app.key_held_over(Some(K::Down));
    press(&mut app, K::Down);
    hold(&mut app, K::Down);
    assert_eq!(app.fx.pick.as_ref().unwrap().colour(), colour);
    assert!(rx.try_recv().is_err());
    app.key_up(Some(&K::Down));
    press(&mut app, K::Down);
    assert_ne!(app.fx.pick.as_ref().unwrap().colour(), colour);
}

/// The keys' gesture on a slider ends, with its last value written, when the key comes up, when the settings dialog
/// opens over it, and when the slider goes out of use.
#[test]
fn a_sliders_key_gesture_ends_with_its_last_value_written() {
    let s = Setting::MasterVolume;
    let ends: [(&str, Step); 4] = [
        ("key up", |app| app.key_up(Some(&K::Left))),
        ("the dialog", |app| app.open_dialog(0)),
        ("drawn out of use", |app| {
            app.model.conn = Conn::Reading;
            draw_all(app);
        }),
        ("a key before that is drawn", |app| {
            app.model.conn = Conn::Reading;
            press(app, K::Down);
        }),
    ];
    for (what, end) in ends {
        let (mut app, rx) = app_on(Page::Playback, Sample::Busy);
        app.focus = Some(Focus::Slide(s));
        let Some(Val::Int(was)) = s.current(&app.model) else {
            panic!("a volume");
        };
        press(&mut app, K::Left);
        hold(&mut app, K::Left);
        assert_eq!(written(&rx), [(s, Val::Int(was - 1))], "the rest waits");
        assert_eq!(app.desk.dragging(), Some(s));
        end(&mut app);
        assert_eq!(app.desk.dragging(), None, "{what}");
        assert_eq!(written(&rx), [(s, Val::Int(was - 11))], "{what}");
    }
    // Another key's release doesn't end it.
    let (mut app, _rx) = app_on(Page::Playback, Sample::Busy);
    app.focus = Some(Focus::Slide(s));
    press(&mut app, K::Left);
    app.key_up(Some(&K::Enter));
    assert_eq!(app.desk.dragging(), Some(s));
}

/// Turning round on a slider: Left goes down before Right is up. Right coming up doesn't end Left's gesture, and Left
/// coming up does.
#[test]
fn the_gesture_is_the_last_keys_that_went_down() {
    let s = Setting::MasterVolume;
    let (mut app, _rx) = app_on(Page::Playback, Sample::Busy);
    app.focus = Some(Focus::Slide(s));
    let now = |app: &App| match s.current(&app.desk.shown(&app.model)) {
        Some(Val::Int(v)) => v,
        other => panic!("a volume, not {other:?}"),
    };
    let was = now(&app);
    press(&mut app, K::Right);
    hold(&mut app, K::Right);
    assert_eq!(now(&app), was + 11);
    press(&mut app, K::Left);
    app.key_up(Some(&K::Right));
    hold(&mut app, K::Left);
    assert_eq!(now(&app), was, "Left goes on");
    assert_eq!(app.desk.dragging(), Some(s));
    app.key_up(Some(&K::Left));
    assert_eq!(app.desk.dragging(), None);
}

/// Deleting a saved profile doesn't leave the keyboard on the next one's Delete, before or after the list is drawn
/// again, and a list that changed under the keyboard doesn't make Apply another profile's.
#[test]
fn enter_twice_on_delete_deletes_one_profile() {
    let names = |app: &App| -> Vec<String> {
        let all = app.model.saved.profiles.iter();
        all.map(|p| p.name.clone()).collect()
    };
    for drawn in [false, true] {
        let (mut app, rx) = full(Page::Lighting);
        app.focus = Some(Focus::Run(Job::DeleteLighting(Saved::of("One"))));
        draw_all(&mut app);
        press(&mut app, K::Enter);
        if drawn {
            draw_all(&mut app);
            assert_eq!(app.focus, None);
        }
        press(&mut app, K::Enter);
        assert_eq!(names(&app), ["Two"]);
        draw_all(&mut app);
        press(&mut app, K::Tab);
        let next = Focus::Run(Job::ApplyLighting(Saved::of("Two")));
        assert_eq!(app.focus, Some(next), "Tab goes to what came after it");
        assert!(written(&rx).is_empty());
    }
    let (mut app, rx) = full(Page::Lighting);
    app.focus = Some(Focus::Run(Job::ApplyLighting(Saved::of("Two"))));
    app.model.saved.profiles.remove(0);
    draw_all(&mut app);
    press(&mut app, K::Enter);
    let two = (Setting::Colour, intent::rgb_val([2, 2, 3]));
    assert_eq!(written(&rx), [two]);
}

/// With Ctrl, Alt or the Windows key held, the keys are the system's: they pick nothing from an open list, change
/// nothing in the picker or the dialog, and Alt with an arrow doesn't scroll the page.
#[test]
fn keys_with_another_modifier_pick_and_scroll_nothing() {
    let mods: [Step; 4] = [
        |app| app.mods.ctrl = true,
        |app| app.mods.alt = true,
        |app| app.mods.control = true,
        |app| app.logo = true,
    ];
    for (i, hold_mod) in mods.into_iter().enumerate() {
        let (mut app, rx) = app_on(Page::Playback, Sample::Busy);
        app.focus = Some(Focus::Open(Setting::DacFilter));
        press(&mut app, K::Enter);
        press(&mut app, K::Down);
        hold_mod(&mut app);
        for key in [K::Space, K::Enter, K::Down, K::Tab, K::Escape] {
            press(&mut app, key);
        }
        assert!(app.fx.menu.is_some(), "{i}");
        assert!(written(&rx).is_empty(), "{i}");
        app.fx.menu = None;
        app.focus = Some(Focus::Slide(Setting::MasterVolume));
        for key in [K::Left, K::Up] {
            assert!(!app.focus_key(Some(&key), false), "{i}");
        }
        // Ctrl is the shortcuts' and the hex field's.
        if i == 0 {
            continue;
        }
        app.focus = None;
        draw_scrolled(&mut app, 0.0);
        assert!(app.max_scroll > 0.0);
        for key in [K::Down, K::End, K::PageDown] {
            press(&mut app, key);
        }
        assert_eq!(app.scroll.target(), 0.0, "{i}");
        app.page = Page::Lighting;
        draw_all(&mut app);
        app.open_picker();
        let colour = app.fx.pick.as_ref().unwrap().colour();
        for key in [K::Down, K::Left, K::Enter, K::Space] {
            press(&mut app, key);
        }
        let pk = app.fx.pick.as_ref().expect("still open");
        assert_eq!(pk.colour(), colour, "{i}");
        app.close_picker(false);
        app.open_dialog(0);
        app.dialog.as_mut().unwrap().focus_row(dialog::THEME);
        let theme = app.prefs.theme;
        for key in [K::Space, K::Right, K::Escape] {
            press(&mut app, key);
        }
        assert_eq!(app.prefs.theme, theme, "{i}");
        assert!(app.dialog.is_some(), "{i}");
        assert!(rx.try_recv().is_err(), "{i}");
    }
}

/// Option moves and deletes by the word in a Mac's text fields, so those four keys are the hex field's there, and
/// nowhere else: not on the square, nor on another system, where Alt is the system's.
#[test]
fn option_edits_by_the_word_in_the_hex_field_on_a_mac() {
    let words = [K::Left, K::Right, K::Backspace, K::Delete];
    let alt = Mods {
        alt: true,
        ..Mods::default()
    };
    for key in &words {
        assert!(word_key(true, alt, Some(key)));
        assert!(!word_key(false, alt, Some(key)));
        assert!(!word_key(true, Mods::default(), Some(key)));
        let control = Mods {
            control: true,
            ..alt
        };
        assert!(!word_key(true, control, Some(key)));
    }
    for key in [K::Enter, K::Space, K::Up, K::Tab, K::Escape] {
        assert!(!word_key(true, alt, Some(&key)));
    }
    let (mut app, _rx) = app_on(Page::Lighting, Sample::Busy);
    app.open_picker();
    let pressed = |app: &mut App, key: K| {
        let before = app.redraws.get();
        app.mods.alt = true;
        press(app, key);
        app.mods.alt = false;
        app.redraws.get() > before
    };
    assert!(!pressed(&mut app, K::Left), "the square's");
    while !app.fx.pick.as_ref().unwrap().in_hex() {
        press(&mut app, K::Tab);
    }
    press(&mut app, K::End);
    for key in [K::Left, K::Right, K::Backspace] {
        assert_eq!(pressed(&mut app, key), keys::MAC);
    }
}

/// A key that comes between the read that found the G6 gone and the next frame starts no effect, keeps none for the
/// next start, and applies no profile; an open list of choices closes with that read.
#[test]
fn nothing_is_sent_by_a_key_before_the_loss_of_the_g6_is_drawn() {
    let keys = [
        (Focus::Choice(Setting::Effect), K::Right),
        (Focus::Pick(Setting::EffectPeriod, 0, 1), K::Enter),
        (Focus::Run(Job::ApplyLighting(Saved::of("Fx"))), K::Enter),
    ];
    for (f, key) in keys {
        let (mut app, rx) = full(Page::Lighting);
        app.model.saved.profiles = vec![g6_device::lighting_store::LightingProfile {
            name: "Fx".into(),
            effect: Some("cycle".into()),
            ..Default::default()
        }];
        draw_all(&mut app);
        app.focus = Some(f);
        app.model.conn = Conn::Away("gone".into());
        let state = |app: &App| (app.model.effect, app.model.effect_period, app.prefs.effect);
        let was = state(&app);
        press(&mut app, key);
        assert!(rx.try_recv().is_err(), "{f:?}");
        assert_eq!(state(&app), was, "{f:?}");
        assert!(!toasts(&app).is_empty(), "and it is said");
    }
    let (mut app, _rx) = app_on(Page::Playback, Sample::Busy);
    app.focus = Some(Focus::Open(Setting::DacFilter));
    press(&mut app, K::Enter);
    assert!(app.fx.menu.is_some());
    app.read_done(ReadResult {
        status: Err("No G6.".into()),
        ..first_read(None)
    });
    assert!(app.fx.menu.is_none());
}

/// Ctrl+Z writes, so a held one undoes once, and one held since before the window had the focus not at all.
#[test]
fn a_repeat_of_ctrl_z_undoes_nothing() {
    let (mut app, _rx) = app_on(Page::Playback, Sample::Busy);
    app.mods.ctrl = true;
    hold(&mut app, K::Char('z'));
    assert!(toasts(&app).is_empty(), "not even \"Nothing to undo.\"");
    press(&mut app, K::Char('z'));
    assert!(!toasts(&app).is_empty());
}

/// A held Tab that closes a list stops there; a new press goes on.
#[test]
fn a_held_tab_closes_the_list_and_goes_no_further() {
    let (mut app, _rx) = app_on(Page::Playback, Sample::Busy);
    let f = Focus::Open(Setting::DacFilter);
    app.focus = Some(f);
    press(&mut app, K::Enter);
    press(&mut app, K::Tab);
    hold(&mut app, K::Tab);
    assert!(app.fx.menu.is_none());
    assert_eq!(app.focus, Some(f));
    press(&mut app, K::Tab);
    let next = app.focus;
    assert_ne!(next, Some(f));
    hold(&mut app, K::Tab);
    assert_ne!(app.focus, next, "held on the page, it walks");
}

/// A window that is left (another in front, or hidden in the tray) keeps the control Tab went to, and lets go of a
/// slider that was clicked: back to scroll the page, a person would move it.
#[test]
fn leaving_the_window_keeps_the_keyboards_focus_and_drops_a_clicked_sliders() {
    let f = Focus::Slide(Setting::NoiseReduction);
    let ways: [Step; 2] = [|app| app.focus_lost(), |app| app.hide_window()];
    for leave in ways {
        let (mut app, rx) = app_on(Page::Microphone, Sample::Busy);
        press(&mut app, K::Tab);
        while app.focus != Some(f) {
            press(&mut app, K::Tab);
        }
        leave(&mut app);
        assert_eq!(app.focus, Some(f));
        click(&mut app, f);
        while rx.try_recv().is_ok() {}
        assert_eq!(app.focus, Some(f));
        leave(&mut app);
        draw_all(&mut app);
        assert_eq!(app.focus, None);
        press(&mut app, K::End);
        assert!(written(&rx).is_empty(), "End scrolls");
        // Out of use when the window was left, it doesn't come back either.
        click(&mut app, f);
        app.model.conn = Conn::Reading;
        draw_all(&mut app);
        leave(&mut app);
        app.model.conn = Conn::Connected;
        draw_all(&mut app);
        assert_eq!(app.focus, None);
    }
}

/// Closed with a key, the settings dialog gives the keyboard back to what had it when it opened, also after a click in
/// it: its own button, pressed with the pointer, or the control Ctrl+comma was pressed on.
#[test]
fn the_settings_dialog_gives_the_keyboard_back_after_a_click_in_it() {
    let slider = Focus::Slide(Setting::NoiseReduction);
    for by_button in [true, false] {
        let (mut app, _rx) = app_on(Page::Microphone, Sample::Busy);
        let back = if by_button {
            click(&mut app, Focus::Settings);
            Focus::Settings
        } else {
            app.focus = Some(slider);
            app.mods.ctrl = true;
            press(&mut app, K::Char(','));
            app.mods.ctrl = false;
            slider
        };
        draw_all(&mut app);
        assert!(app.dialog.is_some());
        // The middle of the window is the dialog's own ground.
        app.pressed_at(590.0, 2000.0);
        app.released_at(590.0, 2000.0);
        assert!(app.dialog.is_some(), "still open");
        assert_eq!(app.focus, None);
        press(&mut app, K::Escape);
        assert!(app.dialog.is_none());
        assert_eq!(app.ringed(), Some(back));
    }
}

/// A small window at rest at the top of `page`, after which no time passes: every press comes before the page's glide
/// has moved it.
fn gliding(page: Page) -> App {
    let (mut app, _rx) = app_on(page, Sample::Busy);
    draw_small(&mut app, 0.0);
    app.fx = Fx::new();
    app.fx.anim.begin_frame(Instant::now());
    let (content, view) = (app.max_scroll + app.view.h, app.view.h);
    let at = app.scroll.offset(&mut app.fx.anim, "scroll", content, view);
    assert_eq!(at, 0.0);
    app
}

fn draw_small(app: &mut App, at: f32) {
    draw_sized(app, at, (760.0, 400.0), Bitmap::new(1, 1));
}

/// Tabs to `f`, which is under the fold, and gives where the page scrolls to for it.
fn tab_under_the_fold(app: &mut App, f: Focus) -> f32 {
    while app.focus != Some(f) {
        press(app, K::Tab);
    }
    let target = app.scroll.target().round();
    assert!(target > 0.0, "it is under the fold");
    target
}

/// Tab pressed while the page still glides to the control before: the scroll is reckoned from where the glide ends, so
/// the control is in view then.
#[test]
fn tab_during_a_glide_ends_with_the_control_in_view() {
    let mut app = gliding(Page::Playback);
    let r = Rect::new(300.0, 900.0, 50.0, 20.0);
    assert_eq!(app.landed(r), r);
    let f = Focus::Choice(Setting::DecoderMode);
    let target = tab_under_the_fold(&mut app, f);
    assert_eq!(app.landed(r).y, r.y - target);
    app.fx = Fx::still();
    draw_small(&mut app, target);
    let there = app.hits.focused(f).unwrap().rect;
    assert!(there.y >= app.view.y && there.bottom() <= app.view.bottom());
}

/// What a dropdown opens while the page still glides to it hangs from where the dropdown will stand, which is where it
/// hangs from when it is opened at rest there.
#[test]
fn a_list_opened_during_a_glide_hangs_from_where_its_dropdown_lands() {
    let s = Setting::DacFilter;
    let mut app = gliding(Page::Playback);
    let target = tab_under_the_fold(&mut app, Focus::Open(s));
    let gliding = app.open_anchor(s).expect("its place");
    press(&mut app, K::Enter);
    assert!(app.fx.menu.is_some(), "opened before it is in view");
    app.fx = Fx::still();
    app.scroll = SmoothScroll::new();
    draw_small(&mut app, target);
    let there = app.open_anchor(s).expect("its place");
    assert_eq!(app.hits.rect_of(Hit::Open(s)), Some(there), "in view");
    assert!((gliding.x, gliding.w) == (there.x, there.w));
    assert!(
        (gliding.y - there.y).abs() < 0.1,
        "{gliding:?}, not {there:?}"
    );
}
