//! The page's scrollbar under the pointer: the thumb is dragged, a press on the track beside it moves a page and
//! repeats while held. The toolkit's `scroll::BarPointer` (kept in [`Fx::bar`]) is the model; here it is given the bar
//! as the last frame drew it and the page's [`SmoothScroll`].

use mdshared_ui::scroll::{self, Bars};
use mdshared_ui::viewport::Viewport;

use super::*;

/// The strip at the window's right edge that still resizes the window beside the bar, in logical px: the room the
/// toolkit leaves between a bar and the edge, so all of the bar that is drawn can be taken.
pub(super) const RESIZE_STRIP: f32 = 3.0;

impl App {
    /// The page's bar with the page scrolled to `offset`; none when the page fits.
    fn bars_for(&self, offset: f32) -> Bars {
        let view = self.view.h;
        let bar = scroll::scrollbar(self.view, self.max_scroll + view, view, offset);
        (bar, None)
    }

    /// The page's bar as drawn, a glide under way included.
    pub(super) fn bars(&self) -> Bars {
        self.bars_for(self.scroll.current(&self.fx.anim, "scroll"))
    }

    /// The page as the bar scrolls it: from where the scroll is going, so a second page starts where the first ends.
    fn bar_viewport(&self) -> Viewport {
        let view = f64::from(self.view.h);
        let mut vp = Viewport::new((0.0, f64::from(self.max_scroll) + view), (0.0, view));
        vp.offset.1 = self.scroll.target_f64();
        vp
    }

    /// Whether the bar is what a press at (`x`, `y`) takes: the point is on it and doesn't resize the window.
    fn on_bar(&self, x: f32, y: f32) -> bool {
        scroll::bar_at(self.bars(), x, y).is_some() && self.edge(x, y).is_none()
    }

    /// Scrolls the page to where the bar put it: at once under a dragged thumb, gliding for a page.
    fn bar_scrolled(&mut self, vp: &Viewport) {
        let (content, view) = (self.max_scroll + self.view.h, self.view.h);
        if self.fx.bar.dragging().is_some() {
            self.scroll.jump_to(vp.offset.1, content, view);
        } else {
            self.scroll.scroll_to(vp.offset.1, content, view);
        }
        self.redraw();
    }

    /// A press on the page: true when the bar took it.
    pub(super) fn bar_press(&mut self, x: f32, y: f32) -> bool {
        if !self.on_bar(x, y) {
            return false;
        }
        let (bars, mut vp, now) = (self.bars(), self.bar_viewport(), self.now());
        let out = self.fx.bar.press(&mut vp, bars, x, y, now);
        if out.scrolled {
            self.bar_scrolled(&vp);
        }
        self.redraw();
        out.taken()
    }

    /// The pointer moved: a held bar follows it wherever it is (true: the move is the bar's alone), and with nothing
    /// held the bar widens while the pointer is on it.
    pub(super) fn bar_moved(&mut self, x: f32, y: f32) -> bool {
        let held = self.fx.bar.held().is_some();
        // Under a dialog, a list or the picker, and during another press, the bar isn't there to be pointed at.
        let free = self.dialog.is_none()
            && self.fx.leaving.is_none()
            && self.fx.menu.is_none()
            && self.fx.pick.is_none()
            && self.pressed.is_none();
        let (x, y) = if held || (free && self.on_bar(x, y)) {
            (x, y)
        } else {
            (f32::NAN, f32::NAN)
        };
        let (bars, mut vp) = (self.bars(), self.bar_viewport());
        let out = self.fx.bar.pointer_move(&mut vp, bars, x, y);
        if out.scrolled {
            self.bar_scrolled(&vp);
        } else if out.changed {
            self.redraw();
        }
        held
    }

    /// The button went up: true when the bar had the press.
    pub(super) fn bar_release(&mut self, x: f32, y: f32) -> bool {
        let bars = self.bars();
        if !self.fx.bar.release(bars, x, y).taken() {
            return false;
        }
        // Let go beside the bar or on the resize strip, it is thin again at once.
        self.bar_moved(x, y);
        self.update_cursor(x, y);
        self.redraw();
        true
    }

    /// A track held down pages again when its time has come. The thumb is reckoned where the glide will end, so the
    /// pages stop at the pointer and not past it.
    pub(super) fn bar_tick(&mut self, now: Instant) {
        if self.fx.bar.deadline().is_none() {
            return;
        }
        let (bars, mut vp) = (self.bars_for(self.scroll.target()), self.bar_viewport());
        if self.fx.bar.tick(&mut vp, bars, now).scrolled {
            self.bar_scrolled(&vp);
        }
    }
}
