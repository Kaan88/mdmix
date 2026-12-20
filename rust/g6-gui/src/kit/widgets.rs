//! The controls of the pages, each the toolkit's own widget drawn from this frame's state: `toggle`, `segments`,
//! `slider`, `dropdown`, `controls::button`, `controls::icon_button` and `controls::display`. A function here turns
//! what the frame knows about a control (its [`Hit`], the pointer, the keyboard's focus, the slider in hand) into
//! the widget's `Look`, names it for the animator, and draws it. None of them records a region: the caller does,
//! since it knows whether Tab reaches the control.
//!
//! Deliberately not here: any drawing of a control's pixels. What the toolkit has no widget for lives in a module
//! of its own (`crate::dial`, `crate::pages::speakers`).

use mdshared_ui::controls::button::{self, Kind};
use mdshared_ui::controls::display::{self, Axis, Badge};
use mdshared_ui::controls::icon_button;
use mdshared_ui::dropdown::{self, Dropdown};
use mdshared_ui::focus::draw_ring;
use mdshared_ui::gfx::{Face, Painter, Rect, Rgb, mix};
use mdshared_ui::segments;
use mdshared_ui::slider::{self, Slider};
use mdshared_ui::theme::Palette;
use mdshared_ui::toggle::{self, Toggle};

use super::env::Env;
use super::hit::Hit;
use super::metrics::*;

/// The palette of a control that is out of use but still works (its effect is bypassed, its card's switch is off):
/// text, accent and edges drawn part of the way to the ground they sit on. The toolkit's `disabled` look is for a
/// control that cannot be changed, which these can.
pub fn dimmed(pal: &Palette, ground: Rgb) -> Palette {
    let f = |c: Rgb, t: f32| mix(c, ground, t);
    Palette {
        text: f(pal.text, 0.50),
        muted: f(pal.muted, 0.50),
        accent: f(pal.accent, 0.55),
        on_accent: f(pal.on_accent, 0.30),
        field: f(pal.field, 0.30),
        line: f(pal.line, 0.25),
        popup_line: f(pal.popup_line, 0.25),
        hover: pal.field,
        ..*pal
    }
}

/// The chrome's palette. Over a backdrop the chrome's ground is no longer one known colour, so its secondary text is
/// written in the full text colour.
pub fn chrome_pal(pal: &Palette, frosted: bool) -> Palette {
    if frosted {
        Palette {
            muted: pal.text,
            ..*pal
        }
    } else {
        *pal
    }
}

/// A switch in `r` whose click is `hit`: the toolkit's toggle, its knob sliding when the value turns over. `None`
/// is a state not read: a dash, since a switch has no third position.
pub fn switch(p: &mut Painter, env: &mut Env, pal: &Palette, r: Rect, on: Option<bool>, hit: Hit) {
    let id = env.id_of(hit);
    let Some(on) = on else {
        p.text_center(Face::Ui, SIZE_BODY, r, "—", pal.muted);
        return;
    };
    let look = toggle::Look {
        hovered: env.over(hit, r),
        pressed: env.is_pressed(hit) && env.over(hit, r),
        focused: env.focused(hit),
        disabled: !hit.acts(),
    };
    toggle::draw_toggle_animated(p, pal, env.anim, id, r, &Toggle::new(on), look);
    full_ring(p, env, pal, hit, r, r.h / 2.0);
}

/// Whether the control whose click is `hit` has the keyboard and is drawn in a palette that is dimmed: the toolkit
/// then draws its ring faint too, and the ring of a control that works is to be seen like any other.
fn faint_ring(env: &Env, pal: &Palette, hit: Hit) -> bool {
    env.focused(hit) && pal.accent != env.pal.accent
}

/// Draws the ring of a dimmed control again, where the toolkit's is, in the full accent.
fn full_ring(p: &mut Painter, env: &Env, pal: &Palette, hit: Hit, r: Rect, radius: f32) {
    if faint_ring(env, pal, hit) {
        draw_ring(p, &env.pal, r, radius);
    }
}

/// The width a segmented choice of these labels wants.
pub fn segments_w(p: &mut Painter, labels: &[&str]) -> f32 {
    segments::bar_width(p, labels).ceil()
}

/// A segmented choice in `r`: the toolkit's selector bar, the chosen fill sliding to a new choice. `hits` are the
/// clicks of its options, for the hover; the rectangles of the options come back for the caller to record.
pub fn segmented(
    p: &mut Painter,
    env: &mut Env,
    pal: &Palette,
    r: Rect,
    labels: &[&str],
    sel: Option<usize>,
    hits: &[Hit],
) -> Vec<Rect> {
    // Named by its first option: the options of one choice write one setting.
    let id = env.id_of(hits.first().copied().unwrap_or(Hit::Label));
    let hovered = env.seg_hover(hits, r);
    // The toolkit's bar has no focused look of its own: its ring goes round the whole bar, as round its dropdown.
    if hits.iter().any(|h| env.focused(*h)) {
        draw_ring(p, &env.pal, r, FIELD_RADIUS);
    }
    segments::draw_selector_animated(p, pal, env.anim, id, r, labels, sel, hovered)
}

/// The corner radius of the toolkit's selector bar and dropdown field, which it does not export.
const FIELD_RADIUS: f32 = 6.0;

/// The ring on a part of something drawn already (one segment of a bar, an entry of the sidebar's list), inside `r`,
/// so it covers no neighbour.
pub fn ring_inside(p: &mut Painter, env: &Env, r: Rect) {
    draw_ring(p, &env.pal, r.inset(RING_OUT), 3.0);
}

/// How far the toolkit's ring reaches out of the rectangle it marks.
const RING_OUT: f32 = 1.0 + mdshared_ui::focus::RING;

/// How a slider lies and where its fill starts.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SliderKind {
    /// Upright: the low end at the bottom (a fader, an EQ band).
    pub vertical: bool,
    /// The fill runs from the middle of the track to the thumb (a balance, a gain round 0 dB).
    pub bipolar: bool,
}

impl SliderKind {
    pub const FLAT: SliderKind = SliderKind {
        vertical: false,
        bipolar: false,
    };
    pub const UPRIGHT: SliderKind = SliderKind {
        vertical: true,
        bipolar: false,
    };
    pub fn bipolar(mut self) -> SliderKind {
        self.bipolar = true;
        self
    }
}

/// The toolkit's slider for a fraction of the track.
fn unit_slider(frac: f32, vertical: bool) -> Slider {
    let s = Slider::new(0.0, 1.0, frac.clamp(0.0, 1.0));
    if vertical { s.vertical() } else { s }
}

/// A slider in `r` whose region is `hit`: the toolkit's slider, the thumb gliding to a new reading and under the
/// pointer at once while it is in hand. `frac` is 0 to 1; `None` (a value not read) draws the track alone, since a
/// slider has no place for "not known". `r` is the rectangle the window gives the toolkit's slider for the drag, so
/// the thumb is where the pointer took it.
pub fn slide(
    p: &mut Painter,
    env: &mut Env,
    pal: &Palette,
    r: Rect,
    frac: Option<f32>,
    kind: SliderKind,
    hit: Hit,
) {
    let id = env.id_of(hit);
    let Some(frac) = frac else {
        slider::draw_track(p, pal, r, &unit_slider(0.0, kind.vertical));
        return;
    };
    let s = unit_slider(frac, kind.vertical);
    let look = slider::Look {
        hot: env.over(hit, r),
        pressed: env.held(hit),
        focused: env.focused(hit),
        disabled: !hit.acts(),
        buffered: None,
    };
    if kind.bipolar {
        slider::draw_bipolar_animated(p, pal, env.anim, id, r, &s, look);
        if faint_ring(env, pal, hit) {
            // Round the thumb where it was just drawn: on its way while it glides, as the toolkit keeps it by this name.
            let mut drawn = s;
            drawn.set(env.anim.get(id.with("at")).unwrap_or(s.fraction()));
            let (x, y) = drawn.thumb_center(r);
            p.ring(x, y, slider::THUMB / 2.0 + 2.5, 1.5, env.pal.accent, 1.0);
        }
    } else {
        slider::draw_animated(p, pal, env.anim, id, r, &s, look);
    }
}

/// The width of a slider's reading ("34", "+2.5 dB"): at least 34 wide, so readings of a card line up.
pub fn reading_w(p: &mut Painter, reading: &str) -> f32 {
    p.measure(Face::Ui, SIZE_VALUE, reading).ceil().max(34.0)
}

/// The width a dropdown wants for `text`: the toolkit's field keeps 10 px before the text and 26 after it for the
/// arrow, and has no measure of its own.
pub fn dropdown_w(p: &mut Painter, text: &str) -> f32 {
    (p.measure(Face::Ui, SIZE_BODY, text) + 38.0).ceil()
}

/// A dropdown as it looks closed, showing `text`: the toolkit's field. Its menu is the window's (`Fx::menu`).
pub fn dropdown(p: &mut Painter, env: &mut Env, pal: &Palette, r: Rect, text: &str, hit: Hit) {
    let id = env.id_of(hit);
    let model = Dropdown::new([((), text)], 0);
    let look = dropdown::Look {
        hovered: env.over(hit, r),
        focused: env.focused(hit),
        disabled: !hit.acts(),
    };
    dropdown::draw_dropdown_animated(p, pal, env.anim, id, r, &model, look);
    full_ring(p, env, pal, hit, r, FIELD_RADIUS);
}

/// The width a push button with `label` wants.
pub fn button_w(p: &mut Painter, label: &str) -> f32 {
    button::width(p, label, Kind::Secondary)
}

fn button_look(env: &Env, r: Rect, hit: Hit) -> button::Look {
    button::Look {
        hovered: env.over(hit, r),
        pressed: env.is_pressed(hit) && env.over(hit, r),
        focused: env.focused(hit),
        disabled: !hit.acts(),
        ..button::Look::default()
    }
}

/// A push button of `kind` in `r` whose click is `hit`: the toolkit's.
pub fn button(
    p: &mut Painter,
    env: &Env,
    pal: &Palette,
    r: Rect,
    label: &str,
    kind: Kind,
    hit: Hit,
) {
    button::draw(p, pal, r, label, kind, button_look(env, r, hit));
}

/// An icon button in `r` whose click is `hit`: the toolkit's. `open` is for one whose panel is showing.
pub fn icon_button(
    p: &mut Painter,
    env: &Env,
    pal: &Palette,
    r: Rect,
    icon: &str,
    open: bool,
    hit: Hit,
) {
    let look = button::Look {
        open,
        ..button_look(env, r, hit)
    };
    // A read-only icon keeps its glyph in the quiet colour without the disabled frame: it still shows a state.
    if hit.acts() {
        icon_button::draw(p, pal, r, icon, look);
    } else {
        p.icon(icon, icon_button::ICON, r.cx(), r.cy(), pal.faint);
    }
}

/// How a badge speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// A quiet label: "In use", "Reading…".
    Quiet,
    /// A state that is on: "SBX", "DIRECT".
    Lit,
    /// Something is wrong: "Not connected".
    Warn,
}

/// The width of a badge with `text`.
pub fn badge_w(p: &mut Painter, text: &str) -> f32 {
    display::badge_width(p, Badge::Label(text)).ceil()
}

/// A badge at `x`, centred on `cy`: the toolkit's pill. Returns its width. The toolkit's badge is quiet or
/// emphasized; a warning is the emphasized one in the palette's warning colour.
pub fn badge(p: &mut Painter, pal: &Palette, x: f32, cy: f32, text: &str, tone: Tone) -> f32 {
    let w = badge_w(p, text);
    let r = Rect::new(x, cy - display::BADGE_H / 2.0, w, display::BADGE_H);
    let warn = Palette {
        accent: pal.warn,
        on_accent: pal.popup,
        ..*pal
    };
    match tone {
        Tone::Quiet => display::draw_badge(p, pal, r, Badge::Label(text), false),
        Tone::Lit => display::draw_badge(p, pal, r, Badge::Label(text), true),
        Tone::Warn => display::draw_badge(p, &warn, r, Badge::Label(text), true),
    }
    w
}

/// A line across `w` at `y`, one device pixel thick: the toolkit's divider.
pub fn hline(p: &mut Painter, pal: &Palette, x: f32, y: f32, w: f32) {
    display::draw_divider(p, pal, Rect::new(x, y - 0.5, w, 1.0), Axis::Horizontal);
}

/// A line down `h` at `x`.
pub fn vline(p: &mut Painter, pal: &Palette, x: f32, y: f32, h: f32) {
    display::draw_divider(p, pal, Rect::new(x - 0.5, y, 1.0, h), Axis::Vertical);
}

/// A card's ground: the toolkit's tile, on the popup colour its controls are drawn for (a disabled switch is
/// washed with it, a slider's thumb is filled with it).
pub fn card(p: &mut Painter, pal: &Palette, r: Rect) {
    let on_popup = Palette {
        pane: pal.popup,
        ..*pal
    };
    display::draw_card(p, &on_popup, r, false);
}

/// A status lamp.
pub fn led(p: &mut Painter, cx: f32, cy: f32, color: Rgb) {
    p.ring(cx, cy, 1.75, 3.5, color, 1.0);
}

/// The height of `text` wrapped to `w` as a note.
pub fn note_h(p: &mut Painter, text: &str, w: f32) -> f32 {
    p.paragraph_height(Face::Ui, SIZE_SMALL, w, text)
}

/// A note: small quiet text wrapped to `w` from `y` down (the painter's paragraph). Returns its height.
pub fn note(p: &mut Painter, pal: &Palette, x: f32, y: f32, w: f32, text: &str) -> f32 {
    p.paragraph(Face::Ui, SIZE_SMALL, x, y, w, text, pal.muted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intent::{Setting, Val};
    use crate::kit::hit::Why;
    use crate::sample::Sample;
    use mdshared_text::Bitmap;
    use mdshared_ui::anim::Animator;
    use mdshared_ui::gfx::Gfx;
    use mdshared_ui::theme::DARK;

    /// What `f` draws on the popup ground, with nothing hovered, pressed or focused.
    fn drawn(f: impl Fn(&mut Painter, &mut Env)) -> Vec<u8> {
        let m = Sample::Busy.model();
        let mut anim = Animator::new();
        let mut env = Env::new(DARK, &m, None, None, &mut anim);
        let (mut bmp, mut gfx) = (Bitmap::new(260, 48), Gfx::new());
        {
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            p.fill(Rect::new(0.0, 0.0, 260.0, 48.0), DARK.popup);
            f(&mut p, &mut env);
        }
        bmp.pixels.clone()
    }

    fn reference(f: impl Fn(&mut Painter)) -> Vec<u8> {
        let (mut bmp, mut gfx) = (Bitmap::new(260, 48), Gfx::new());
        {
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            p.fill(Rect::new(0.0, 0.0, 260.0, 48.0), DARK.popup);
            f(&mut p);
        }
        bmp.pixels.clone()
    }

    const R: Rect = Rect {
        x: 10.0,
        y: 10.0,
        w: 220.0,
        h: 28.0,
    };

    /// The kit adds no pixel of its own: each control at rest is the toolkit's drawing of it.
    #[test]
    fn the_controls_at_rest_are_the_toolkits_own_pixels() {
        let hit = Hit::Set(Setting::Sbx, Val::On(false));
        let sw = Rect::new(10.0, 10.0, TOGGLE_W, TOGGLE_H);
        assert_eq!(
            drawn(|p, env| switch(p, env, &DARK, sw, Some(true), hit)),
            reference(|p| toggle::draw_toggle(
                p,
                &DARK,
                sw,
                &Toggle::new(true),
                toggle::Look::default()
            ))
        );
        let labels = ["Normal", "Full", "Night"];
        assert_eq!(
            drawn(|p, env| {
                segmented(p, env, &DARK, R, &labels, Some(1), &[]);
            }),
            reference(|p| {
                segments::draw_selector(p, &DARK, R, &labels, Some(1), None);
            })
        );
        let slide_hit = Hit::Slide(Setting::MasterVolume);
        assert_eq!(
            drawn(|p, env| slide(p, env, &DARK, R, Some(0.4), SliderKind::FLAT, slide_hit)),
            reference(|p| slider::draw(
                p,
                &DARK,
                R,
                &Slider::new(0.0, 1.0, 0.4),
                slider::Look::default()
            ))
        );
        let open = Hit::Open(Setting::DacFilter);
        assert_eq!(
            drawn(|p, env| dropdown(p, env, &DARK, R, "Fast Roll-off", open)),
            reference(|p| {
                let d = Dropdown::new([((), "Fast Roll-off")], 0);
                dropdown::draw_dropdown(p, &DARK, R, &d, dropdown::Look::default());
            })
        );
        assert_eq!(
            drawn(|p, env| button(p, env, &DARK, R, "Retry", Kind::Secondary, Hit::Retry)),
            reference(|p| button::draw(
                p,
                &DARK,
                R,
                "Retry",
                Kind::Secondary,
                button::Look::default()
            ))
        );
    }

    #[test]
    fn a_control_that_cannot_write_has_the_toolkits_disabled_look() {
        let inert = Hit::Inert(Why::Away);
        let sw = Rect::new(10.0, 10.0, TOGGLE_W, TOGGLE_H);
        let off = toggle::Look {
            disabled: true,
            ..toggle::Look::default()
        };
        assert_eq!(
            drawn(|p, env| switch(p, env, &DARK, sw, Some(true), inert)),
            reference(|p| toggle::draw_toggle(p, &DARK, sw, &Toggle::new(true), off))
        );
        let quiet = slider::Look {
            disabled: true,
            ..slider::Look::default()
        };
        assert_eq!(
            drawn(|p, env| slide(p, env, &DARK, R, Some(0.4), SliderKind::FLAT, inert)),
            reference(|p| slider::draw(p, &DARK, R, &Slider::new(0.0, 1.0, 0.4), quiet))
        );
    }

    #[test]
    fn a_value_not_read_is_a_dash_for_a_switch_and_the_track_alone_for_a_slider() {
        let inert = Hit::Inert(Why::NotRead);
        let accent = [DARK.accent[2], DARK.accent[1], DARK.accent[0]];
        let has_accent = |px: Vec<u8>| px.chunks(4).any(|c| c[..3] == accent);
        let sw = Rect::new(10.0, 10.0, TOGGLE_W, TOGGLE_H);
        assert!(!has_accent(drawn(|p, env| switch(
            p, env, &DARK, sw, None, inert
        ))));
        let bare = drawn(|p, env| slide(p, env, &DARK, R, None, SliderKind::FLAT, inert));
        assert!(!has_accent(bare.clone()));
        assert_ne!(bare, reference(|_| {}), "the track is there");
    }

    /// A centre-filled slider on a dimmed card: its ring is in the full accent and round the thumb, at rest and while the
    /// thumb glides to a new value.
    #[test]
    fn the_ring_of_a_dimmed_centre_filled_slider_goes_with_the_thumb() {
        use mdshared_ui::anim::{Clock, ManualClock};
        let m = Sample::Busy.model();
        let s = Setting::Balance(0);
        let dim = dimmed(&DARK, DARK.popup);
        let (mut anim, clock) = (Animator::new(), ManualClock::new());
        let mut frame = |frac: f32, ms: u64| {
            clock.advance_ms(ms);
            anim.begin_frame(clock.now());
            let mut env = Env::new(DARK, &m, None, None, &mut anim);
            env.focus = Some(crate::kit::Focus::Slide(s));
            let (mut bmp, mut gfx) = (Bitmap::new(260, 48), Gfx::new());
            {
                let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
                p.fill(Rect::new(0.0, 0.0, 260.0, 48.0), DARK.page);
                let kind = SliderKind::FLAT.bipolar();
                slide(&mut p, &mut env, &dim, R, Some(frac), kind, Hit::Slide(s));
            }
            anim.end_frame();
            // The middle of the pixels in a colour: the thumb's fill, and the ring's full accent.
            let middle = |c: Rgb| {
                let xs: Vec<usize> = (0..260 * 48)
                    .filter(|i| bmp.pixels[i * 4..i * 4 + 3] == [c[2], c[1], c[0]])
                    .map(|i| i % 260)
                    .collect();
                let (a, b) = (xs.iter().min(), xs.iter().max());
                (*a.expect("drawn") + *b.expect("drawn")) as f32 / 2.0
            };
            let (thumb, ring) = (middle(dim.popup), middle(DARK.accent));
            assert!((thumb - ring).abs() <= 1.0, "{thumb} and {ring}");
            thumb
        };
        let from = frame(0.2, 0);
        frame(0.9, 16);
        let on_its_way = frame(0.9, 40);
        let to = (0..30).map(|_| frame(0.9, 40)).last().unwrap();
        assert!(from + 5.0 < on_its_way && on_its_way + 5.0 < to);
    }

    #[test]
    fn a_dimmed_palette_keeps_what_is_not_a_control_colour() {
        let d = dimmed(&DARK, DARK.popup);
        assert_eq!(d.popup, DARK.popup);
        assert_ne!(d.text, DARK.text);
        assert!(d.dark);
    }
}
