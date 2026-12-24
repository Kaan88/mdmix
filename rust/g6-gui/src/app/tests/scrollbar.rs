//! The page's scrollbar under the pointer.

use super::*;
use crate::app::scrollbar::RESIZE_STRIP;
use mdshared_ui::scroll::REPEAT_DELAY;

const SIZE: (u32, u32) = (800, 400);

/// The Recording page in a maximised window (so no edge resizes) more than two pages too low for it, and its bar
/// (track and thumb).
fn low_window() -> (App, Rect, Rect) {
    let (mut app, _rx) = test_app();
    app.size = SIZE;
    app.maximized = true;
    app.page = Page::Microphone;
    redraw(&mut app);
    assert!(
        app.max_scroll > app.view.h,
        "a page down has to leave more to scroll: {} of {}",
        app.max_scroll,
        app.view.h
    );
    let (track, thumb) = app.bars().0.expect("a bar");
    (app, track, thumb)
}

fn redraw(app: &mut App) {
    let scroll = app.scroll.target();
    let size = (SIZE.0 as f32, SIZE.1 as f32);
    draw_sized(app, scroll, size, Bitmap::new(8, 8));
}

#[test]
fn the_thumb_is_dragged_to_the_end_and_back_and_lets_go() {
    let (mut app, track, thumb) = low_window();
    let (x, y) = (thumb.cx(), thumb.cy());
    app.pointer_moved(x, y);
    assert!(app.fx.bar.active().0, "it widens under the pointer");
    app.pressed_at(x, y);
    assert_eq!(app.scroll.target(), 0.0, "taking hold moves nothing");
    // Off the bar and past the window: the thumb still has the pointer, and nothing on the page is pressed.
    app.pointer_moved(300.0, track.bottom() + 400.0);
    assert_eq!(app.scroll.target(), app.max_scroll);
    app.pointer_moved(300.0, y);
    assert!(app.scroll.target() < 1.0, "{}", app.scroll.target());
    assert!(!app.released_at(300.0, y));
    assert!(app.fx.bar.held().is_none() && !app.fx.bar.active().0);
    app.pointer_moved(x, track.bottom());
    assert!(app.scroll.target() < 1.0, "nothing is held any more");
}

#[test]
fn a_press_on_the_track_moves_a_page_and_repeats_up_to_the_pointer() {
    let (mut app, track, _) = low_window();
    let (x, y) = (track.cx(), track.bottom() - 2.0);
    app.pressed_at(x, y);
    let first = app.scroll.target();
    assert!(first > app.view.h / 2.0 && first <= app.view.h, "{first}");
    assert!(first < app.max_scroll);
    // Held long enough it reaches the end and then asks for no more wake-ups.
    for _ in 0..50 {
        let Some(due) = app.fx.bar.deadline() else {
            break;
        };
        app.bar_tick(due);
    }
    assert!(app.fx.bar.deadline().is_none());
    // The end, or as near it as the thumb has to be to reach the pointer, 2 px above the end of the track.
    let left = app.max_scroll - app.scroll.target();
    assert!((0.0..16.0).contains(&left), "{left}");
    app.released_at(x, y);
    // Before its time a held track does nothing more.
    let now = app.now();
    app.scroll = SmoothScroll::new();
    redraw(&mut app);
    app.pressed_at(x, y);
    let after = app.scroll.target();
    app.bar_tick(now + REPEAT_DELAY / 2);
    assert_eq!(app.scroll.target(), after);
}

#[test]
fn a_held_track_stops_when_the_thumb_is_under_the_pointer() {
    let (mut app, track, thumb) = low_window();
    app.pressed_at(track.cx(), thumb.bottom() + thumb.h * 0.4);
    let first = app.scroll.target();
    for _ in 0..50 {
        let Some(due) = app.fx.bar.deadline() else {
            break;
        };
        app.bar_tick(due);
    }
    assert!(app.fx.bar.deadline().is_none());
    assert_eq!(app.scroll.target(), first, "not past the pointer");
    assert!(app.fx.bar.held().is_some());
}

#[test]
fn a_bar_in_hand_keeps_the_arrow_over_edges() {
    let (mut app, _, thumb) = low_window();
    app.maximized = false;
    app.model.os = crate::os::Os::WINDOWS;
    let (w, h) = app.logical();
    assert_ne!(app.cursor_at(w - 1.0, h / 2.0), Cursor::Default);
    app.pressed_at(thumb.cx(), thumb.cy());
    assert!(app.fx.bar.held().is_some());
    for (x, y) in [(w - 1.0, h / 2.0), (w - 1.0, h - 1.0), (300.0, h - 1.0)] {
        assert_eq!(app.cursor_at(x, y), Cursor::Default, "{x}, {y}");
    }
    app.released_at(w - 1.0, h / 2.0);
    assert_ne!(app.cursor_at(w - 1.0, h / 2.0), Cursor::Default);
}

#[test]
fn the_bar_goes_before_the_resize_edge_but_for_a_strip_and_the_corner() {
    let (mut app, track, thumb) = low_window();
    app.maximized = false;
    app.model.os = crate::os::Os::WINDOWS;
    let (w, h) = app.logical();
    assert_eq!(track.right(), w);
    let y = thumb.cy();
    for x in [w - RESIZE_STRIP - 0.5, w - 7.0, track.x + 1.0] {
        assert_eq!(app.edge(x, y), None, "{x}");
    }
    let strip = w - RESIZE_STRIP + 0.5;
    assert_eq!(app.edge(strip, y), Some(ResizeDirection::East));
    assert_eq!(app.edge(w - 5.0, h - 12.0), None, "the end of the track");
    assert_eq!(app.edge(strip, h - 12.0), Some(ResizeDirection::SouthEast));
    assert_eq!(
        app.edge(w - 5.0, h - 4.0),
        Some(ResizeDirection::SouthEast),
        "the corner still resizes both ways"
    );
    app.pointer_moved(strip, y);
    assert!(!app.fx.bar.active().0, "no bar to take on the strip");
    // Maximised there is no edge: the bar goes to the end of the screen.
    app.maximized = true;
    app.pointer_moved(w - 0.5, y);
    assert!(app.fx.bar.active().0);
    // A page that fits has no bar, and all of its edge resizes.
    app.maximized = false;
    app.max_scroll = 0.0;
    assert_eq!(app.edge(w - 5.0, y), Some(ResizeDirection::East));
}

#[test]
fn a_bar_in_hand_is_dropped_when_the_window_loses_the_press() {
    for lose in [
        |app: &mut App| app.focus_lost(),
        |app: &mut App| app.release_without_position(),
        |app: &mut App| app.set_page(Page::Playback),
        |app: &mut App| app.open_dialog(0),
    ] {
        let (mut app, track, _) = low_window();
        app.pressed_at(track.cx(), track.bottom() - 2.0);
        assert!(app.fx.bar.held().is_some() && app.fx.bar.deadline().is_some());
        lose(&mut app);
        assert!(app.fx.bar.held().is_none() && app.fx.bar.deadline().is_none());
    }
}

#[test]
fn an_open_list_keeps_the_press_from_the_bar() {
    let (mut app, _, thumb) = low_window();
    app.model = crate::sample::Sample::Busy.model();
    redraw(&mut app);
    app.fx.menu = Some(crate::fx::choices(
        Setting::MicEqPreset,
        &app.model,
        Rect::new(300.0, 100.0, 100.0, 28.0),
        false,
    ));
    app.pointer_moved(thumb.cx(), thumb.cy());
    assert!(!app.fx.bar.active().0);
    app.pressed_at(thumb.cx(), thumb.cy());
    assert!(app.fx.menu.is_none(), "the press closes the list");
    assert!(app.fx.bar.held().is_none());
}
