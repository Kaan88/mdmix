//! A round dial for a 0..100 level (the SBX page's effects): a 270° track open at the bottom, the arc up to the value
//! filled, the number in the middle. It is a slider underneath: the region is a `Hit::Slide`, marked as a dial
//! (`Hits::add_dial`), so the keys, the focus, the desk's throttled writes, read-back, spring-back and Undo are the
//! sliders'. Only the drag differs: a dial is dragged up and down (up is more) by `TRAVEL` pixels for the whole
//! range, from where it stands, so a press never makes it jump (`track`).

use mdshared_ui::gfx::{Face, Painter, Rect, Rgb, mix};
use mdshared_ui::slider::Slider;

use crate::kit::{self, Bind, Env, Hit, Why};

/// Where the track starts, in degrees clockwise from the right (screen y runs down): bottom left.
const START: f32 = 135.0;
/// How far round the track goes.
const SWEEP: f32 = 270.0;
/// How far the pointer moves, up or down, for the whole range.
pub const TRAVEL: f32 = 200.0;

/// The angle, in degrees, of a value's end of the arc.
pub fn angle_of(frac: f32) -> f32 {
    START + SWEEP * frac.clamp(0.0, 1.0)
}

/// The upright track the toolkit's slider gets for a drag that starts at height `y` on a dial in `r`: `TRAVEL`
/// high, placed so the thumb for the value now is at `y`. Dragging up from there is more, down is less.
pub fn track(slider: &Slider, r: Rect, y: f32) -> Rect {
    let t = Rect::new(r.x, 0.0, r.w, TRAVEL);
    let (_, cy) = slider.thumb_center(t);
    Rect::new(t.x, t.y + (y - cy), t.w, t.h)
}

/// An arc of width `thick` centred on radius `rad`, from `a0` to `a1` degrees, as small quads.
fn arc(p: &mut Painter, c: (f32, f32), rad: f32, thick: f32, a0: f32, a1: f32, col: Rgb) {
    if a1 <= a0 {
        return;
    }
    let (r0, r1) = (rad - thick / 2.0, rad + thick / 2.0);
    let n = ((a1 - a0) / 4.0).ceil().max(1.0) as usize;
    let at = |r: f32, a: f32| {
        let t = a.to_radians();
        (c.0 + r * t.cos(), c.1 + r * t.sin())
    };
    for i in 0..n {
        let s = a0 + (a1 - a0) * i as f32 / n as f32;
        // A hair of overlap so no seam shows between the quads.
        let e = (a0 + (a1 - a0) * (i + 1) as f32 / n as f32 + 0.4).min(a1);
        p.polygon(&[at(r0, s), at(r1, s), at(r1, e), at(r0, e)], col);
    }
    // Round ends.
    for a in [a0, a1] {
        let (x, y) = at(rad, a);
        let h = thick / 2.0;
        p.rbox(Rect::new(x - h, y - h, thick, thick), h, col);
    }
}

/// Draws a dial in the square `r` with the value `frac` (none: not read) and `reading` in the middle, and adds its
/// region. `lit` false (the effect or SBX off) draws the filled arc in a neutral colour.
pub fn draw(
    p: &mut Painter,
    env: &mut Env,
    r: Rect,
    frac: Option<f32>,
    reading: &str,
    lit: bool,
    bind: Bind,
) {
    let pal = env.pal;
    let held = env.held(bind);
    let frac = env.glide(frac, held);
    let c = (r.cx(), r.cy());
    let thick = (r.w * 0.09).clamp(5.0, 9.0);
    let rad = r.w / 2.0 - thick / 2.0 - 3.0;
    let ground = mix(pal.field, pal.muted, 0.25);
    arc(p, c, rad, thick, START, START + SWEEP, ground);
    if let Some(f) = frac {
        let fill = if lit {
            pal.accent
        } else {
            mix(pal.muted, pal.field, 0.2)
        };
        arc(p, c, rad, thick, START, angle_of(f), fill);
    }
    let focused = matches!(bind, Bind::Live(s) if env.focus == Some(kit::Focus::Slide(s)))
        && env.gate(bind).is_ok();
    if focused {
        arc(p, c, r.w / 2.0 - 0.5, 2.0, 0.0, 360.0, pal.accent);
    }
    let ink = if lit { pal.text } else { pal.muted };
    p.text_center(Face::Semibold, kit::SIZE_H2, r, reading, ink);
    let hit = match (env.gate(bind), frac) {
        (Ok(s), Some(_)) => Hit::Slide(s),
        (Ok(_), None) => Hit::Inert(Why::NotRead),
        (Err(why), _) => Hit::Inert(why),
    };
    if let Hit::Slide(s) = hit {
        env.hits.add_dial(s);
    }
    env.hits.add(hit, r);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arc_runs_from_bottom_left_round_the_top_to_bottom_right() {
        assert_eq!(angle_of(0.0), 135.0);
        assert_eq!(angle_of(0.5), 270.0); // straight up
        assert_eq!(angle_of(1.0), 405.0);
        assert_eq!(angle_of(2.0), 405.0);
    }

    #[test]
    fn a_drag_starts_where_the_dial_stands_and_up_is_more() {
        let r = Rect::new(10.0, 300.0, 88.0, 88.0);
        let mut sl = Slider::new(0.0, 100.0, 40.0).step(1.0).vertical();
        let t = track(&sl, r, 340.0);
        let (cx, cy) = sl.thumb_center(t);
        assert!((cy - 340.0).abs() < 0.01);
        assert!(sl.press(t, cx, cy));
        assert_eq!(sl.value(), 40.0, "a press does not jump");
        // Up by a tenth of the travel (less the toolkit's thumb) is about ten more.
        assert!(sl.drag(t, cx, cy - (t.h - 18.0) / 10.0));
        assert_eq!(sl.value(), 50.0);
        assert!(sl.drag(t, cx, cy + 1000.0));
        assert_eq!(sl.value(), 0.0);
        assert!(sl.drag(t, cx, cy - 1000.0));
        assert_eq!(sl.value(), 100.0);
    }
}
