//! A round dial for a 0..100 level (the SBX page's effects): the toolkit's `knob` with the number in its middle.
//!
//! The drawing is `knob::draw_knob` (a 270° track open at the bottom, the arc up to the value in the accent, a
//! pointer on the body) and the drag is `knob::Knob` (up is more, `KNOB_TRAVEL` px for the whole range, Shift ten
//! times finer, from where it stands, so a press never makes it jump). To the rest of the window it is a slider:
//! its region is a `Hit::Slide`, marked as a dial (`Hits::add_dial`) so the window takes it with a knob, and the
//! keys, the focus, the desk's throttled writes, read-back, spring-back and Undo are the sliders'.
//!
//! What is here and not in the toolkit: the reading in the middle of the knob, with the pointer kept clear of it. A candidate for the toolkit
//! (`doc/gui-audit.md`).

use mdshared_ui::anim::fluent;
use mdshared_ui::gfx::{Face, Painter, Rect, mix};
use mdshared_ui::knob::{self, Knob};
use mdshared_ui::slider::{self, Slider};

use crate::kit::{self, Bind, Env, Hit};

/// How far the pointer moves, up or down, for the whole range.
#[cfg(test)]
pub const TRAVEL: f32 = knob::KNOB_TRAVEL;

/// The toolkit's knob over a setting's slider, for the window to take hold of.
pub fn knob_for(slider: Slider) -> Knob {
    Knob::new(slider, slider.value())
}

/// Draws a dial in the square `r` with the value `frac` (none: not read) and `reading` in the middle, and adds its
/// region. `lit` false (the effect or SBX off) draws it faint: it still turns, so it is not the disabled look.
pub fn draw(
    p: &mut Painter,
    env: &mut Env,
    r: Rect,
    frac: Option<f32>,
    reading: &str,
    lit: bool,
    bind: Bind,
) {
    let live = env.pal;
    let pal = if lit {
        live
    } else {
        kit::dimmed(&live, live.popup)
    };
    let hit = env.slide_hit(bind, frac.is_some(), Hit::Slide);
    let held = env.held(hit);
    let id = env.id_of(hit);
    // The dial glides to a new reading, and is where the pointer put it while it is in hand.
    let shown = frac.map(|f| {
        if held {
            env.anim.set(id, f);
            f
        } else {
            env.anim.value(id, f, fluent::MOVE)
        }
    });
    let model = Knob::new(Slider::new(0.0, 1.0, shown.unwrap_or(0.0)), 0.0);
    let look = slider::Look {
        hot: env.over(hit, r),
        pressed: held,
        focused: env.focused(hit),
        disabled: !hit.acts(),
        buffered: None,
    };
    if shown.is_some() {
        knob::draw_knob(p, &pal, r, &model, look);
        // A faint dial works like any other, so its ring is drawn again, where the toolkit's is, in the full accent.
        if look.focused && !lit {
            let radius = r.w.min(r.h) / 2.0;
            p.ring(r.cx(), r.cy(), radius - 0.75, 1.5, live.accent, 1.0);
        }
        // The knob's pointer runs from near the centre to the body's edge, through where the number goes. The
        // middle of the body is painted over in the body's own fill (the three `draw_knob` uses), wide enough
        // for the number, so the pointer is a tick outside it.
        let body = r.w.min(r.h) / 2.0 - 1.0 - knob::KNOB_RING - knob::KNOB_GAP;
        let half_w = p.measure(Face::Semibold, kit::SIZE_CARD, reading) / 2.0;
        let clear = (half_w.hypot(kit::SIZE_CARD * 0.55) + 3.0).min(body - 6.0);
        if clear > 0.0 {
            let fill = if look.disabled {
                mix(pal.pane, pal.line, 0.5)
            } else if look.pressed {
                mix(pal.popup, pal.press, 0.55)
            } else {
                pal.popup
            };
            p.ring(r.cx(), r.cy(), clear / 2.0, clear, fill, 1.0);
        }
    } else {
        // Not read: the knob's track alone, where `draw_knob` puts it. A pointer would say "zero".
        let arc_r = r.w.min(r.h) / 2.0 - 1.0 - knob::KNOB_RING / 2.0;
        let quiet = mix(pal.line, pal.text, 0.18);
        p.arc(
            r.cx(),
            r.cy(),
            arc_r,
            knob::KNOB_RING,
            model.angle_of(0.0),
            model.angle_of(1.0),
            quiet,
            1.0,
        );
    }
    let ink = if lit && hit.acts() {
        pal.text
    } else {
        pal.muted
    };
    p.text_center(Face::Semibold, kit::SIZE_CARD, r, reading, ink);
    if let Hit::Slide(s) = hit {
        env.hits.add_dial(s);
    }
    env.hits.add(hit, r);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_starts_where_the_dial_stands_and_up_is_more() {
        let r = Rect::new(10.0, 300.0, 88.0, 88.0);
        let mut k = knob_for(Slider::new(0.0, 100.0, 40.0).step(1.0));
        assert!(k.press(r, r.cx(), 340.0));
        assert_eq!(k.value(), 40.0, "a press does not jump");
        // Up by a tenth of the travel is ten more.
        assert!(k.drag(r.cx(), 340.0 - TRAVEL / 10.0, false));
        assert_eq!(k.value(), 50.0);
        k.drag(r.cx(), 340.0 + 1000.0, false);
        assert_eq!(k.value(), 0.0);
        k.drag(r.cx(), 340.0 - 1000.0, false);
        assert_eq!(k.value(), 100.0);
    }

    #[test]
    fn a_press_outside_the_knobs_circle_does_not_take_it() {
        let r = Rect::new(0.0, 0.0, 88.0, 88.0);
        let mut k = knob_for(Slider::new(0.0, 100.0, 40.0));
        assert!(!k.press(r, 2.0, 2.0), "the square's corner is not the knob");
    }
}
