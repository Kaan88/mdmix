//! What a page is drawn with: the colours, the device state, the pointer, the keyboard's focus and the animator
//! that moves what changes. It also answers the questions every control asks: may it write now ([`Env::gate`]),
//! what does a click on it do ([`Env::toggle_hit`], [`Env::slide_hit`]), and is the pointer or the keyboard on it.

use std::hash::Hash;

use mdshared_ui::anim::{Animator, Id, fluent};
use mdshared_ui::gfx::Rect;
use mdshared_ui::theme::Palette;

use super::hit::{Bind, Focus, Hit, Hits, Why};
use crate::intent::{Setting, Val};
use crate::model::{Conn, Model};

/// Everything a page needs to draw.
pub struct Env<'a> {
    pub pal: Palette,
    pub model: &'a Model,
    pub hits: Hits,
    pub hover: Option<Hit>,
    /// Where the pointer is. Two controls can share a hit (the output switch in the sidebar and on Playback): the
    /// hover is drawn only on the one under the pointer.
    pub pointer: Option<(f32, f32)>,
    pub pressed: Option<Hit>,
    /// The window's animated values. Every widget that moves asks it for its current value while it draws.
    pub anim: &'a mut Animator,
    /// The slider in hand: it follows the pointer without gliding.
    pub dragging: Option<Setting>,
    /// What the keyboard has: ringed; a slider is what the arrow keys move.
    pub focus: Option<Focus>,
    /// What the page's widgets are named under, so a switch of page never moves one page's knob into the next's.
    scope: Id,
    /// How many widgets of the page asked for a name so far this frame: the order they are drawn in is their name.
    seq: u32,
}

impl<'a> Env<'a> {
    pub fn new(
        pal: Palette,
        model: &'a Model,
        hover: Option<Hit>,
        pressed: Option<Hit>,
        anim: &'a mut Animator,
    ) -> Env<'a> {
        Env {
            pal,
            model,
            hits: Hits::default(),
            hover,
            pointer: None,
            pressed,
            anim,
            dragging: None,
            focus: None,
            scope: Id::new("env"),
            seq: 0,
        }
    }

    /// Starts a page: its widgets are named from 1 again, under the page.
    pub fn begin_scope(&mut self, scope: impl Hash) {
        self.scope = Id::new(scope);
        self.seq = 0;
    }

    /// The name of the next widget of the page. A page draws its widgets in the same order every frame, so the
    /// order is a stable name; a layout that changes (a row that appears) only makes the ones after it start fresh,
    /// at rest, which is never wrong.
    pub fn next_id(&mut self) -> Id {
        self.seq += 1;
        self.scope.with(self.seq)
    }

    /// Whether a bound control may write now: the G6 must be there and read.
    pub fn gate(&self, bind: Bind) -> Result<Setting, Why> {
        match bind {
            Bind::Off(why) => Err(why),
            Bind::Live(_) if matches!(self.model.conn, Conn::Away(_)) => Err(Why::Away),
            // A read is running (or the last status is a cache): the values are there to look at, not to change.
            Bind::Live(_) if !matches!(self.model.conn, Conn::Connected) => Err(Why::Reading),
            Bind::Live(_) if !self.model.have_status => Err(Why::Reading),
            Bind::Live(s) => Ok(s),
        }
    }

    /// The region of a switch: a click asks for the other state.
    pub fn toggle_hit(&self, on: Option<bool>, bind: Bind) -> Hit {
        match (self.gate(bind), on) {
            (Err(why), _) => Hit::Inert(why),
            (Ok(_), None) => Hit::Inert(Why::NotRead),
            (Ok(s), Some(v)) => Hit::Set(s, Val::On(!v)),
        }
    }

    /// The region of a slider (`kind` is [`Hit::Slide`] or [`Hit::Tone`]): taken hold of when it may write and its
    /// value is `known`, otherwise inert with the reason.
    pub fn slide_hit(&self, bind: Bind, known: bool, kind: fn(Setting) -> Hit) -> Hit {
        match self.gate(bind) {
            Ok(s) if known => kind(s),
            Ok(_) => Hit::Inert(Why::NotRead),
            Err(why) => Hit::Inert(why),
        }
    }

    /// The region of something a click opens (a dropdown, the colour picker).
    pub fn open_hit(&self, bind: Bind) -> Hit {
        match self.gate(bind) {
            Ok(s) => Hit::Open(s),
            Err(why) => Hit::Inert(why),
        }
    }

    pub fn is_hover(&self, hit: Hit) -> bool {
        self.hover == Some(hit)
    }

    /// Whether the pointer is on the control drawn in `r` whose click is `hit`: the hovered hit, and the pointer
    /// over this control, not another one with the same hit. Without a pointer (a test, a shot) the hit decides.
    pub fn over(&self, hit: Hit, r: Rect) -> bool {
        hit.acts() && self.hover == Some(hit) && self.pointer.is_none_or(|(x, y)| r.contains(x, y))
    }

    /// Which of a segmented control's choices is hovered: the hovered hit, and the pointer over this control (`r`),
    /// not another control with the same hits.
    pub fn seg_hover(&self, hits: &[Hit], r: Rect) -> Option<usize> {
        let (x, y) = self.pointer?;
        if !r.contains(x, y) {
            return None;
        }
        hits.iter().position(|h| h.acts() && self.hover == Some(*h))
    }

    pub fn is_pressed(&self, hit: Hit) -> bool {
        self.pressed == Some(hit)
    }

    /// Whether the keyboard is on the control whose click is `hit`. An inert control never has it.
    pub fn focused(&self, hit: Hit) -> bool {
        hit.acts() && self.focus.is_some() && self.focus == Focus::of(hit)
    }

    /// Whether the slider whose region is `hit` is the one in hand.
    pub fn held(&self, hit: Hit) -> bool {
        matches!(hit, Hit::Slide(s) | Hit::Tone(s) | Hit::Handle(s) if self.dragging == Some(s))
    }

    /// A hover fade: 0 to 1 over 83 ms while `on`, back while not. A name first seen is where it is going.
    pub fn fade(&mut self, name: impl Hash, on: bool) -> f32 {
        self.anim.toggle(name, on, fluent::FADE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::Sample;
    use mdshared_ui::theme::DARK;

    #[test]
    fn two_controls_with_the_same_hit_hover_only_the_one_under_the_pointer() {
        let m = Sample::Busy.model();
        let mut anim = Animator::new();
        let hits = [
            Hit::Set(Setting::Output, Val::Int(0)),
            Hit::Set(Setting::Output, Val::Int(1)),
        ];
        let mut env = Env::new(DARK, &m, Some(hits[0]), None, &mut anim);
        let (side, page) = (
            Rect::new(0.0, 0.0, 200.0, 30.0),
            Rect::new(400.0, 300.0, 200.0, 30.0),
        );
        env.pointer = Some((50.0, 15.0));
        assert_eq!(env.seg_hover(&hits, side), Some(0));
        assert_eq!(env.seg_hover(&hits, page), None);
        assert!(env.over(hits[0], side) && !env.over(hits[0], page));
        assert!(!env.over(hits[1], side));
    }

    #[test]
    fn a_control_is_inert_with_the_reason_until_the_g6_is_there_and_read() {
        let mut anim = Animator::new();
        let live = Bind::Live(Setting::Sbx);
        let m = Sample::Busy.model();
        let env = Env::new(DARK, &m, None, None, &mut anim);
        assert_eq!(env.gate(live), Ok(Setting::Sbx));
        assert_eq!(
            env.toggle_hit(Some(true), live),
            Hit::Set(Setting::Sbx, Val::On(false))
        );
        assert_eq!(env.toggle_hit(None, live), Hit::Inert(Why::NotRead));
        assert_eq!(
            env.slide_hit(live, true, Hit::Slide),
            Hit::Slide(Setting::Sbx)
        );
        assert_eq!(
            env.slide_hit(live, false, Hit::Slide),
            Hit::Inert(Why::NotRead)
        );
        assert_eq!(
            env.open_hit(Bind::Off(Why::NoOutput)),
            Hit::Inert(Why::NoOutput)
        );
        let mut anim = Animator::new();
        let away = Sample::Away.model();
        let env = Env::new(DARK, &away, None, None, &mut anim);
        assert_eq!(env.gate(live), Err(Why::Away));
        // An inert control has neither the pointer's nor the keyboard's look.
        let inert = env.toggle_hit(Some(true), live);
        assert!(!env.over(inert, Rect::new(0.0, 0.0, 10.0, 10.0)) && !env.focused(inert));
    }

    #[test]
    fn the_keyboards_focus_is_on_the_control_whose_hit_it_names() {
        let m = Sample::Busy.model();
        let mut anim = Animator::new();
        let mut env = Env::new(DARK, &m, None, None, &mut anim);
        env.focus = Some(Focus::Slide(Setting::MasterVolume));
        assert!(env.focused(Hit::Slide(Setting::MasterVolume)));
        assert!(!env.focused(Hit::Slide(Setting::EffectLevel(0))));
        env.dragging = Some(Setting::EffectLevel(0));
        assert!(env.held(Hit::Slide(Setting::EffectLevel(0))));
        assert!(!env.held(Hit::Slide(Setting::MasterVolume)));
    }
}
