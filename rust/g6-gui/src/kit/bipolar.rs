//! A slider whose fill runs from the middle of its track to the thumb, for a value that goes both ways from a
//! centre: a left/right balance, an equalizer band's gain round 0 dB. Also the bare track of a slider whose value
//! is not known.
//!
//! The toolkit's `slider` fills from the low end only (its `knob` has `bipolar`, its slider does not), so this is
//! here until it does: a candidate for the toolkit (`doc/gui-audit.md`). It is the toolkit's slider in every other
//! way: the model is `mdshared_ui::slider::Slider`, the geometry is asked of it ([`Slider::thumb_center`]), the
//! sizes are its `THUMB` and `TRACK`, and the colours are the ones its own drawing mixes, so the two kinds side by
//! side differ only in where the fill starts.

use mdshared_ui::anim::{Animator, AsId, Id, fluent};
use mdshared_ui::gfx::{Painter, Rect, mix};
use mdshared_ui::slider::{Look, Slider, THUMB, TRACK};
use mdshared_ui::theme::Palette;

/// The point on the track of `s` in `r` for the fraction `at` of its travel.
fn point(s: &Slider, r: Rect, at: f32) -> (f32, f32) {
    let (x0, y0) = spot(s, r, 0.0);
    let (x1, y1) = spot(s, r, 1.0);
    (x0 + (x1 - x0) * at, y0 + (y1 - y0) * at)
}

/// Where the toolkit puts the thumb for a fraction: asked of a copy of the slider set to it.
fn spot(s: &Slider, r: Rect, at: f32) -> (f32, f32) {
    let mut probe = *s;
    probe.set(s.value_of(at));
    probe.thumb_center(r)
}

/// A piece of the track between two points, in the track's own thickness, with round ends.
fn piece(p: &mut Painter, a: (f32, f32), b: (f32, f32), c: mdshared_ui::gfx::Rgb) {
    let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
    let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
    p.rbox(
        Rect::new(
            x0 - TRACK / 2.0,
            y0 - TRACK / 2.0,
            x1 - x0 + TRACK,
            y1 - y0 + TRACK,
        ),
        TRACK / 2.0,
        c,
    );
}

/// The track alone: a slider with no value to show.
pub fn track(p: &mut Painter, pal: &Palette, r: Rect, s: &Slider) {
    let quiet = mix(pal.line, pal.text, 0.18);
    piece(p, spot(s, r, 0.0), spot(s, r, 1.0), quiet);
}

/// Returns where the thumb is.
fn paint(
    p: &mut Painter,
    pal: &Palette,
    r: Rect,
    s: &Slider,
    look: &Look,
    at: f32,
    dot: f32,
) -> (f32, f32) {
    let ink = if look.disabled { pal.faint } else { pal.accent };
    track(p, pal, r, s);
    let (mid, here) = (point(s, r, 0.5), point(s, r, at));
    if (at - 0.5).abs() > 0.004 {
        piece(p, mid, here, ink);
    }
    let (cx, cy) = here;
    if look.focused && !look.disabled {
        p.ring(cx, cy, THUMB / 2.0 + 2.5, 1.5, pal.accent, 1.0);
    }
    let thumb = Rect::new(cx - THUMB / 2.0, cy - THUMB / 2.0, THUMB, THUMB);
    p.frame(thumb, THUMB / 2.0, pal.popup, mix(pal.line, pal.text, 0.25));
    p.ring(cx, cy, dot / 2.0, dot, ink, 1.0);
    here
}

/// The radius of the thumb's dot at rest, under the pointer and in hand: the toolkit's.
fn dot_for(look: &Look) -> f32 {
    if look.disabled {
        5.0
    } else if look.pressed {
        4.0
    } else if look.hot {
        6.5
    } else {
        5.0
    }
}

/// Draws the slider in `r` with its fill from the middle.
#[cfg(test)]
pub fn draw(p: &mut Painter, pal: &Palette, r: Rect, s: &Slider, look: Look) {
    paint(p, pal, r, s, &look, s.fraction(), dot_for(&look));
}

/// [`draw`] with the toolkit's motion: the thumb glides to a new value and is under the pointer at once while in
/// hand; its dot grows and shrinks over a few frames. At rest it is [`draw`]. Returns where the thumb is drawn.
pub fn draw_animated(
    p: &mut Painter,
    pal: &Palette,
    anim: &mut Animator,
    id: impl AsId,
    r: Rect,
    s: &Slider,
    look: Look,
) -> (f32, f32) {
    let id = Id::new(id);
    let place = id.with("at");
    if look.pressed {
        anim.set(place, s.fraction());
    }
    let at = anim.value(place, s.fraction(), fluent::MOVE);
    let dot = anim.value(id.with("dot"), dot_for(&look), fluent::FADE);
    paint(p, pal, r, s, &look, at, dot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdshared_text::Bitmap;
    use mdshared_ui::gfx::Gfx;
    use mdshared_ui::slider;
    use mdshared_ui::theme::DARK;

    fn pixels(f: impl Fn(&mut Painter)) -> Vec<u8> {
        let mut bmp = Bitmap::new(240, 40);
        let mut gfx = Gfx::new();
        {
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            p.fill(Rect::new(0.0, 0.0, 240.0, 40.0), DARK.popup);
            f(&mut p);
        }
        bmp.pixels.clone()
    }

    /// The thumb is the toolkit's: at the low end, where a fill from the low end is nothing, the toolkit's slider
    /// and this one differ only by the fill from the middle, which is left of the middle and nowhere else.
    #[test]
    fn the_thumb_and_the_track_are_the_toolkits_and_only_the_fill_differs() {
        let r = Rect::new(10.0, 10.0, 220.0, 20.0);
        let s = Slider::new(0.0, 1.0, 0.0);
        let ours = pixels(|p| draw(p, &DARK, r, &s, Look::default()));
        let theirs = pixels(|p| slider::draw(p, &DARK, r, &s, Look::default()));
        let mut differ = Vec::new();
        for (i, (a, b)) in ours.chunks(4).zip(theirs.chunks(4)).enumerate() {
            if a != b {
                differ.push((i % 240, i / 240));
            }
        }
        assert!(!differ.is_empty(), "the fill from the middle is drawn");
        assert!(
            differ
                .iter()
                .all(|&(x, y)| x < 122 && (17..=23).contains(&y)),
            "only the track left of the middle differs"
        );
    }

    #[test]
    fn at_the_middle_there_is_no_fill_and_a_value_not_known_is_the_track_alone() {
        let r = Rect::new(10.0, 10.0, 220.0, 20.0);
        let mid = Slider::new(-100.0, 100.0, 0.0);
        let accent = DARK.accent;
        let has_accent = |px: &[u8]| {
            px.chunks(4).enumerate().any(|(i, c)| {
                (i / 240) == 20 && (i % 240) < 100 && c[..3] == [accent[2], accent[1], accent[0]]
            })
        };
        assert!(!has_accent(&pixels(|p| draw(
            p,
            &DARK,
            r,
            &mid,
            Look::default()
        ))));
        let left = Slider::new(-100.0, 100.0, -100.0);
        assert!(has_accent(&pixels(|p| draw(
            p,
            &DARK,
            r,
            &left,
            Look::default()
        ))));
        assert!(!has_accent(&pixels(|p| track(p, &DARK, r, &left))));
    }
}
