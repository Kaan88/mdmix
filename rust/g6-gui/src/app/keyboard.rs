//! The keyboard: Tab through the controls, the arrow keys on the slider that has the focus, Enter and Space on a
//! button, the page's scroll, and the window's shortcuts.

use super::*;

impl App {
    /// The wheel and the keys: the target moves, the page glides to it.
    pub(super) fn scroll_by(&mut self, dy: f32) {
        let (content, view) = (self.max_scroll + self.view.h, self.view.h);
        if self.scroll.scroll_by(-dy, content, view) {
            self.redraw();
        }
    }

    /// A key for the slider that has the keyboard: Left/Down and Right/Up a step, PageDown/PageUp a page, Home and End
    /// the ends. Each goes through the same write path as a dragged slider (`Phase::Drag`: throttled, the newest
    /// value last, read back, undone in one step). Tab and Shift+Tab move the focus to the next slider on the page and
    /// Escape lets it go. True when the key was used. Nothing is used with Ctrl or Alt held, or while a slider is
    /// held by the pointer.
    pub(super) fn slider_key(&mut self, name: Option<&keys::KeyName>, repeat: bool) -> bool {
        use keys::KeyName as K;
        let Some(name) = name else { return false };
        // A slider held by the pointer keeps the page still, as the wheel does.
        if self.capture.is_some() {
            return matches!(
                name,
                K::Left
                    | K::Right
                    | K::Up
                    | K::Down
                    | K::PageUp
                    | K::PageDown
                    | K::Home
                    | K::End
                    | K::Tab
            );
        }
        if self.mods.ctrl || self.mods.alt {
            return false;
        }
        if *name == K::Escape && self.focus.is_some() {
            self.drop_focus();
            self.redraw();
            return true;
        }
        if *name == K::Tab {
            return self.focus_next(self.mods.shift);
        }
        // A G6 that is away or being read has no slider to move: the keyboard leaves the slider.
        if self.model.conn != Conn::Connected && self.focus.and_then(Focus::slider).is_some() {
            self.focus = None;
        }
        // A button that has the keyboard: Enter and Space press it, as a click on it does, once per press (a held
        // key's repeats are swallowed, so a switch doesn't flip-flop and a stage doesn't ping-pong pages).
        if let Some(f) = self.focus.filter(|f| f.slider().is_none()) {
            if !matches!(name, K::Enter | K::Space) {
                return false;
            }
            if repeat {
                return true;
            }
            return match self.focus_hit(f) {
                Some(hit) => {
                    let stage = self.from_stage;
                    self.activate_hit(hit);
                    // Pressed by the keyboard, the focus is handed over: a stage's page has it on its back button,
                    // and back on the chain it is on that stage again. (A click leaves no focus; Tab then starts at
                    // the back button.)
                    match hit {
                        Hit::Stage(page, _) if self.page == page => {
                            self.focus = Some(Focus::Back);
                        }
                        Hit::Back => {
                            self.focus = stage.map(|(page, id)| Focus::Stage(page, id));
                        }
                        _ => {}
                    }
                    true
                }
                // Gone or gated on the drawn page: the focus goes with it. On stale hits it waits for the frame.
                None if self.hits_fresh => {
                    self.focus = None;
                    false
                }
                None => true,
            };
        }
        let Some(f) = self.focus.filter(|f| self.hits.has_slider(*f)) else {
            return false;
        };
        let Some(s) = f.slider() else { return false };
        // Bass and Treble move in whole dB, as they do under the pointer.
        let step = matches!(f, Focus::Tone(_)).then_some(TONE_STEP_DB);
        let by = match name {
            K::Left | K::Down => Nudge::Down,
            K::Right | K::Up => Nudge::Up,
            K::PageDown => Nudge::PageDown,
            K::PageUp => Nudge::PageUp,
            K::Home => Nudge::Min,
            K::End => Nudge::Max,
            _ => return false,
        };
        // From the value shown (a pending one included), so keys held down add up before the G6 answers.
        let shown = self.desk.shown(&self.model);
        if let Some(v) = s
            .current(&shown)
            .and_then(|c| s.nudged_by(&shown, c, by, step))
        {
            self.intent(s, v, Phase::Drag);
        }
        true
    }

    /// The keys' gesture ends: a slider the keys moved is sent as a release (its last value), so it is read back,
    /// settled and undoable like a drag that was let go. Nothing while the pointer holds a slider.
    pub(super) fn release_keys(&mut self) {
        if self.capture.is_some() {
            return;
        }
        let Some(s) = self.focus.and_then(Focus::slider) else {
            return;
        };
        if self.desk.dragging() != Some(s) {
            return;
        }
        let (cmd, toast) = self.desk.end_gesture(&mut self.model, s, Instant::now());
        if let Some(c) = cmd {
            self.send(c);
        }
        if let Some(t) = toast {
            self.say(t);
        }
        self.redraw();
    }

    /// The keyboard leaves what it had, after a slider's key gesture is ended.
    pub(super) fn drop_focus(&mut self) {
        self.release_keys();
        self.focus = None;
    }

    /// What Enter or Space on a focused button does now. A stage and the back button need no frame (they are never
    /// gated); a switch must be drawn live on the current page, and writes the opposite of the value shown now.
    pub(super) fn focus_hit(&self, f: Focus) -> Option<Hit> {
        match f {
            Focus::Stage(page, id) => Some(Hit::Stage(page, id)),
            Focus::Back => self.from_stage.map(|_| Hit::Back),
            Focus::Switch(s) => {
                if !self.hits_fresh {
                    return None;
                }
                self.hits.focused(f)?;
                match s.current(&self.desk.shown(&self.model)) {
                    Some(Val::On(v)) => Some(Hit::Set(s, Val::On(!v))),
                    _ => None,
                }
            }
            Focus::Run(j) => {
                if !self.hits_fresh {
                    return None;
                }
                self.hits.focused(f)?;
                Some(Hit::Run(j))
            }
            #[cfg(windows)]
            Focus::Accessible { node, .. } => self.access_focus_hit(node),
            Focus::Slide(_) | Focus::Tone(_) => None,
        }
    }

    /// After a frame: a button that has the keyboard and was not drawn as one that acts (gone, or gated while the G6
    /// is away or not read) loses it. A slider's focus is left to the keys, which keep its gesture's rules.
    pub(super) fn settle_focus(&mut self) {
        #[cfg(windows)]
        if matches!(self.focus, Some(Focus::Accessible { .. })) {
            return;
        }
        if let Some(f) = self.focus
            && f.slider().is_none()
            && self.hits.focused(f).is_none()
        {
            self.focus = None;
        }
    }

    /// Tab: the keyboard goes to the next (Shift: previous) control of the page in drawing order (a slider, a chain
    /// stage or switch, the back button; the sidebar's slider last), scrolling it into view. False when the page has
    /// none, so Tab does nothing else.
    pub(super) fn focus_next(&mut self, back: bool) -> bool {
        // The page just switched: its controls aren't drawn yet, and the old page's order is not this one's.
        if !self.hits_fresh {
            return true;
        }
        let order = self.hits.focus_order();
        if order.is_empty() {
            return false;
        }
        let at = self
            .focus
            .and_then(|f| order.iter().position(|(g, _, _)| *g == f));
        let n = order.len();
        let to = match (at, back) {
            (None, false) => 0,
            (None, true) => n - 1,
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
        };
        let (f, _, r) = order[to];
        self.release_keys();
        self.focus = Some(f);
        // The sidebar's slider is beside the page: nothing to scroll.
        if r.x >= self.view.x {
            if r.y < self.view.y {
                self.scroll_by(self.view.y - r.y + 12.0);
            } else if r.bottom() > self.view.bottom() {
                self.scroll_by(self.view.bottom() - r.bottom() - 12.0);
            }
        }
        self.redraw();
        true
    }

    pub(super) fn key(&mut self, event_loop: &ActiveEventLoop, event: &winit::event::KeyEvent) {
        if event.state != ElementState::Pressed {
            // A nudge key coming up ends the keys' gesture: the last value is sent as the release and read back.
            use keys::KeyName as K;
            let nudge_key = matches!(
                keys::key_name(&event.logical_key),
                Some(
                    K::Left
                        | K::Right
                        | K::Up
                        | K::Down
                        | K::PageUp
                        | K::PageDown
                        | K::Home
                        | K::End
                )
            );
            if nudge_key
                && self.dialog.is_none()
                && self.fx.pick.is_none()
                && self.fx.menu.is_none()
            {
                self.release_keys();
            }
            return;
        }
        let name = keys::key_name(&event.logical_key);
        if let Some(f) = &mut self.dialog {
            if let Some(name) = name {
                let out = f.key(&name, self.mods, event.text.as_deref());
                self.dialog_outcome(out);
            }
            return;
        }
        use keys::KeyName as K;
        if self.fx.pick.is_some() {
            if let Some(name) = name {
                self.picker_key(&name, event.text.as_deref());
            }
            return;
        }
        if let Some(m) = &mut self.fx.menu {
            match name {
                Some(K::Escape) => self.fx.menu = None,
                Some(K::Down) => m.step(true),
                Some(K::Up) => m.step(false),
                Some(K::Enter) => {
                    let chosen = m.chosen();
                    self.fx.menu = None;
                    if let Some(hit) = chosen {
                        self.activate(event_loop, hit);
                    }
                }
                _ => {}
            }
            self.redraw();
            return;
        }
        if self.slider_key(name.as_ref(), event.repeat) {
            return;
        }
        match (name, self.mods.ctrl) {
            (Some(K::Char('z')), true) => self.undo(),
            (Some(K::F(5)), _) | (Some(K::Char('r')), true) => self.ask_read(true),
            (Some(K::Char(',')), true) => self.open_dialog(0),
            (Some(K::Down), _) => self.scroll_by(-WHEEL_LINE / 2.0),
            (Some(K::Up), _) => self.scroll_by(WHEEL_LINE / 2.0),
            (Some(K::PageDown), _) => self.scroll_by(-self.view.h * 0.9),
            (Some(K::PageUp), _) => self.scroll_by(self.view.h * 0.9),
            (Some(K::Home), _) => self.scroll_by(f32::MAX),
            (Some(K::End), _) => self.scroll_by(f32::MIN),
            _ => {}
        }
    }
}
