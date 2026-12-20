//! The keyboard: Tab through every control of the window, the arrow keys on the slider, the choice or the list that
//! has the focus, Enter and Space on a button, the page's scroll, and the window's shortcuts.
//!
//! What can have the focus is recorded while a frame is drawn (`kit::Hits`), so it is what the pointer can press. The
//! toolkit's `focus::Focus` is not used: it hands the focus of a control that is gone to its neighbour, and here that
//! neighbour may write to the G6 on the next Enter. A control that is out of use while the G6 is read or away gets
//! the focus back instead ([`App::settle_focus`]), and Tab goes on from its place.

use super::*;
use keys::KeyName as K;
use mdshared_ui::segments;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyOrigin {
    Page,
    Settings { in_list: bool },
    Picker,
}

impl App {
    #[cfg(not(test))]
    pub(super) fn now(&self) -> Instant {
        self.clock.now()
    }

    #[cfg(test)]
    pub(super) fn now(&self) -> Instant {
        self.test_now
    }

    pub(super) fn wheel_beside_menu(&mut self, dy: f32) {
        self.fx.menu = None;
        self.menu_down = false;
        self.scroll_by(dy);
        self.redraw();
    }

    /// The wheel and the keys: the target moves, the page glides to it.
    pub(super) fn scroll_by(&mut self, dy: f32) {
        let (content, view) = (self.max_scroll + self.view.h, self.view.h);
        if self.scroll.scroll_by(-dy, content, view) {
            self.redraw();
        }
    }

    /// A key for what has the keyboard. Tab and Shift+Tab move the focus to the next or previous control and Escape
    /// lets it go; Enter and Space press a button. On a slider, Left/Down and Right/Up are a step, PageDown/PageUp a
    /// page, Home and End the ends, each through the same write path as a dragged slider (`Phase::Drag`: throttled,
    /// the newest value last, read back, undone in one step). On a segmented choice Left and Right change it; in a
    /// list or a row of swatches the arrows move the focus. True when the key was used. Nothing is used with Ctrl or
    /// Alt held, or while a slider is held by the pointer.
    pub(super) fn focus_key(&mut self, name: Option<&K>, repeat: bool) -> bool {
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
        if self.mods.ctrl || self.other_mods() {
            return false;
        }
        if *name == K::Escape && self.focus.is_some() {
            // Not for a held key's repeats: the Escape that closed a menu keeps the focus on its dropdown.
            if !repeat {
                self.drop_focus();
                self.redraw();
            }
            return true;
        }
        if *name == K::Tab {
            return self.focus_next(self.mods.shift);
        }
        // A G6 that is away or being read has no slider to move: the keyboard leaves the slider, until it is back.
        if self.model.conn != Conn::Connected && self.focus.and_then(Focus::slider).is_some() {
            self.lose_focus();
        }
        let Some(f) = self.focus else { return false };
        if f.slider().is_some() {
            return self.slider_key(f, name, repeat);
        }
        if matches!(name, K::Enter | K::Space) {
            // Once per press: a held key's repeats are swallowed, so a switch doesn't flip-flop and a stage doesn't
            // ping-pong pages.
            return repeat || self.press_focus(f);
        }
        if f.choice().is_some() {
            return self.choice_key(f, name, repeat);
        }
        self.group_key(f, name)
    }

    /// Enter or Space on what has the keyboard: what a click on it does. False when there is nothing to press.
    fn press_focus(&mut self, f: Focus) -> bool {
        self.use_focus(f);
        // The arrows change a choice, and the segment Enter would press is the one it is at. At none (the decoder mode
        // isn't reported in Direct mode), it is the first.
        if f.choice().is_some() {
            if self.hits_fresh
                && self.segment_shown(f).is_none()
                && let Some(hit) = self.first_segment(f)
            {
                self.activate_hit(hit);
            }
            return true;
        }
        let Some(hit) = self.focus_hit(f) else {
            // Gone or gated on the drawn page: the focus goes with it. On stale hits it waits for the frame.
            if self.hits_fresh {
                self.lose_focus();
                return false;
            }
            return true;
        };
        let stage = self.from_stage;
        self.activate_hit(hit);
        // Pressed by the keyboard, the focus is handed over where the page changes: a stage's page has it on its back
        // button, back on the chain it is on that stage again, and the sidebar's list keeps it. (A click leaves no
        // focus; Tab then starts at the page's first control.)
        match hit {
            Hit::Stage(page, _) if self.page == page => self.focus = Some(Focus::Back),
            Hit::Back => self.focus = stage.map(|(page, id)| Focus::Stage(page, id)),
            Hit::Nav(page) => self.focus = Some(Focus::Nav(page)),
            // The list opens on the choice that is set, and the picker shows which part of it has the keys.
            Hit::Open(_) => self.focus_open_popup(false),
            _ => {}
        }
        true
    }

    pub(super) fn focus_open_popup(&mut self, first_enabled: bool) {
        if let Some(menu) = &mut self.fx.menu
            && let Some(i) = menu
                .items
                .iter()
                .position(|item| item.checked && item.enabled)
                .or_else(|| {
                    first_enabled
                        .then(|| menu.items.iter().position(|item| item.enabled))
                        .flatten()
                })
        {
            menu.highlight(i);
        }
        if let Some(picker) = &mut self.fx.pick {
            picker.show_ring();
        }
    }

    /// Left and Right on a segmented choice: the next segment that can be chosen, from the one shown now (a pending
    /// one included), as a click on it. One per press: a held key's repeats do nothing, so it neither floods the G6
    /// with writes nor runs along the choices, and it doesn't go round at the ends, so the output can't flip back and
    /// forth. From no choice shown there is no beside, and they write nothing (Enter picks the first). The other keys
    /// are the page's: Down and End scroll, as a person who wants to see more expects.
    fn choice_key(&mut self, f: Focus, name: &K, repeat: bool) -> bool {
        if !matches!(name, K::Left | K::Right) {
            return false;
        }
        self.use_focus(f);
        if repeat || !self.hits_fresh {
            return true;
        }
        let (Some(hits), Some(at)) = (self.hits.choice(f), self.segment_shown(f)) else {
            return true;
        };
        // Past a segment that can't be chosen, to the next one or the end: never more steps than segments.
        let chosen = std::iter::successors(Some(at), |i| {
            segments::selector_key(Some(*i), hits.len(), name).filter(|to| to != i)
        })
        .skip(1)
        .take(hits.len())
        .map(|i| hits[i])
        .find(|h| h.acts());
        if let Some(hit) = chosen {
            self.activate_hit(hit);
        }
        true
    }

    /// Which segment of a choice is the value shown now (a pending one included), if it is one of them.
    fn segment_shown(&self, f: Focus) -> Option<usize> {
        let now = f.choice()?.current(&self.desk.shown(&self.model))?;
        let hits = self.hits.choice(f)?;
        hits.iter()
            .position(|h| matches!(h, Hit::Set(_, v) if *v == now))
    }

    /// The first segment of a choice that can be chosen.
    fn first_segment(&self, f: Focus) -> Option<Hit> {
        self.hits.choice(f)?.iter().copied().find(|h| h.acts())
    }

    /// The arrow keys in a group: up and down the sidebar's list, along a row of swatches. They move the focus and
    /// press nothing; Home and End go to the ends.
    fn group_key(&mut self, f: Focus, name: &K) -> bool {
        let (prev, next) = match f {
            Focus::Nav(_) => (K::Up, K::Down),
            Focus::Pick(..) => (K::Left, K::Right),
            _ => return false,
        };
        let ends = matches!(name, K::Home | K::End);
        if *name != prev && *name != next && !ends {
            return false;
        }
        let group = self.hits.group_of(f);
        let Some(i) = group.iter().position(|s| s.focus == f) else {
            return !self.hits_fresh;
        };
        let to = match name {
            K::Home => 0,
            K::End => group.len() - 1,
            k if *k == prev => i.saturating_sub(1),
            _ => (i + 1).min(group.len() - 1),
        };
        self.focus_on(group[to]);
        true
    }

    /// A repeat only goes on with a gesture the key began on this slider: a key held since before the slider had the
    /// keyboard (scrolling the page, or down when the window got the focus) never starts to move it. Nor does it go on
    /// once the gesture was ended under it: the output changed, and the slider stands for the other one's value now.
    fn slider_key(&mut self, f: Focus, name: &K, repeat: bool) -> bool {
        let Some(s) = f.slider().filter(|_| self.hits.has_slider(f)) else {
            return false;
        };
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
        if repeat && (self.desk.dragging() != Some(s) || self.nudging.as_ref() != Some(name)) {
            return true;
        }
        if !repeat {
            self.nudging = Some(name.clone());
        }
        self.use_focus(f);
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
        self.nudging = None;
        let Some(s) = self.focus.and_then(Focus::slider) else {
            return;
        };
        if self.desk.dragging() != Some(s) {
            return;
        }
        let now = self.now();
        let (cmd, toast) = self.desk.end_gesture(&mut self.model, s, now);
        if let Some(c) = cmd {
            self.send(c);
        }
        if let Some(t) = toast {
            self.say(t);
        }
        self.redraw();
    }

    /// The keyboard leaves what it had, after a slider's key gesture is ended; Tab goes on from there.
    pub(super) fn drop_focus(&mut self) {
        self.release_keys();
        if let Some(f) = self.focus.take() {
            self.place = self.place_of(f);
        }
        self.lost = false;
    }

    /// What has the keyboard went out of use: it is let go of, after a slider's key gesture is ended, and has the
    /// keyboard again when it is live, unless a key is used for something else meanwhile.
    fn lose_focus(&mut self) {
        self.drop_focus();
        self.lost = true;
    }

    /// The window is left (another is in front, or it hides in the tray): the keys' gesture ends. A focus taken with
    /// the keyboard is kept for when the window is back; a slider that was clicked is let go, since a person coming
    /// back to scroll the page has forgotten it.
    pub(super) fn leave_keys(&mut self) {
        if self.by_pointer {
            self.drop_focus();
        } else {
            self.release_keys();
        }
    }

    /// A modifier is held that no key of the window goes with: Alt, the Windows key, a Mac's Control.
    fn other_mods(&self) -> bool {
        self.mods.alt || self.mods.control || self.logo
    }

    /// Where `f` is in the Tab order: in the frame drawn last, or where it was when it was last in one.
    fn place_of(&self, f: Focus) -> Option<Place> {
        self.hits
            .place(f)
            .or_else(|| self.place.clone().filter(|p| p.focus == f))
    }

    /// The focus as it is drawn: its ring shows in a window that is in front, and not under a dialog or the picker. A
    /// button pressed with the pointer has no focus and so no ring; a slider has both, since the arrow keys move it.
    pub(super) fn ringed(&self) -> Option<Focus> {
        self.focus
            .filter(|_| self.focused && self.dialog.is_none() && self.fx.pick.is_none())
    }

    /// A press of the pointer on a control, or on nothing: the keyboard is let go of, and Tab goes on from the
    /// control pressed. A slider keeps the keyboard, so the arrow keys move it.
    pub(super) fn focus_by_pointer(&mut self, at: Option<Focus>) {
        // The ring goes.
        if self.focus.is_some() {
            self.redraw();
        }
        self.drop_focus();
        if let Some(f) = at {
            self.place = self.hits.place(f);
        }
        self.by_pointer = true;
    }

    /// The keyboard goes back to the control a menu or the picker was opened from, closed with a key: where it still
    /// is, or, opened with the pointer, the control pressed.
    pub(super) fn focus_back(&mut self) {
        self.focus_back_to(self.place.as_ref().map(|p| p.focus));
    }

    pub(super) fn focus_back_to(&mut self, f: Option<Focus>) {
        if self.focus.is_none() {
            self.focus = f.filter(|f| self.hits.focused(*f).is_some());
            self.by_pointer = false;
        }
    }

    /// What Enter or Space on a focused button does now. A stage, the back button, a page's entry and the Settings
    /// button need no frame (they are never gated); anything else must be drawn live on the current page, and a switch
    /// writes the opposite of the value shown now.
    pub(super) fn focus_hit(&self, f: Focus) -> Option<Hit> {
        match f {
            Focus::Stage(page, id) => return Some(Hit::Stage(page, id)),
            Focus::Back => return self.from_stage.map(|_| Hit::Back),
            Focus::Nav(page) => return Some(Hit::Nav(page)),
            Focus::Settings => return Some(Hit::Settings),
            _ => {}
        }
        let stop = self.hits.focused(f).filter(|_| self.hits_fresh)?;
        match f.switch() {
            Some(s) => match s.current(&self.desk.shown(&self.model)) {
                Some(Val::On(v)) => Some(Hit::Set(s, Val::On(!v))),
                _ => None,
            },
            None => Some(stop.hit),
        }
    }

    /// After a frame: a button that has the keyboard and was not drawn as one that acts (gone, or gated while the G6
    /// is away or not read) loses it, so no key presses what isn't there. It gets it back when it is drawn live again
    /// and no key or press was used for anything else meanwhile: a read, or the G6 reconnecting after Direct mode,
    /// leaves the keyboard where it was, while a person who went on to scroll the page keeps scrolling it.
    pub(super) fn settle_focus(&mut self) {
        match self.focus {
            Some(f) => {
                if let Some(p) = self.hits.place(f) {
                    self.place = Some(p);
                } else {
                    self.lose_focus();
                }
            }
            None if self.lost => {
                if let Some(p) = &self.place
                    && self.hits.focused(p.focus).is_some()
                {
                    self.focus = Some(p.focus);
                    self.lost = false;
                    self.redraw();
                }
            }
            None => {}
        }
    }

    /// Tab: the keyboard goes to the next (Shift: previous) control of the window, round at the ends: the sidebar's
    /// output, volume and pages, the banner, the page in drawing order, and the title row's Settings button. With
    /// nothing focused it goes on from where the keyboard was last or the pointer pressed. False when there is
    /// nothing to go to, so Tab does nothing else.
    pub(super) fn focus_next(&mut self, back: bool) -> bool {
        // The page just switched: its controls aren't drawn yet, and the old page's order is not this one's.
        if !self.hits_fresh {
            return true;
        }
        let from = match self.focus {
            Some(f) => self.place_of(f),
            None => self.place.clone(),
        };
        let Some(to) = self.hits.tab_to(from.as_ref(), back) else {
            return false;
        };
        self.focus_on(to);
        true
    }

    /// The keyboard goes to `to`, scrolled into view.
    pub(super) fn focus_on(&mut self, to: Stop) {
        self.release_keys();
        self.focus = Some(to.focus);
        self.place = self.hits.place(to.focus);
        self.lost = false;
        self.by_pointer = false;
        self.reveal(to);
        self.redraw();
    }

    /// The control `f` is used with a key: it is scrolled into view if the wheel took it out.
    fn use_focus(&mut self, f: Focus) {
        if self.hits_fresh
            && let Some(s) = self.hits.focused(f)
        {
            self.reveal(s);
        }
        self.redraw();
    }

    /// Scrolls a control into view. Only the page scrolls.
    pub(super) fn reveal(&mut self, to: Stop) {
        if to.zone == Zone::Page {
            let r = self.landed(to.rect);
            if r.y < self.view.y {
                self.scroll_by(self.view.y - r.y + 12.0);
            } else if r.bottom() > self.view.bottom() {
                self.scroll_by(self.view.bottom() - r.bottom() - 12.0);
            }
        }
    }

    /// Where a rectangle of the page as last drawn will be once the scroll under way has ended.
    pub(super) fn landed(&self, r: Rect) -> Rect {
        let to_go = self.scroll.target() - self.scroll.current(&self.fx.anim, "scroll");
        Rect::new(r.x, r.y - to_go.round(), r.w, r.h)
    }

    pub(super) fn key(
        &mut self,
        event_loop: &ActiveEventLoop,
        event: &winit::event::KeyEvent,
        synthetic: bool,
    ) {
        let name = keys::key_name(&event.logical_key);
        if event.state != ElementState::Pressed {
            self.key_up(name.as_ref());
        } else if synthetic {
            self.key_held_over(name);
        } else if self.key_down(name.as_ref(), event.text.as_deref(), event.repeat) {
            self.close_or_hide(event_loop);
        }
    }

    /// A key was down already when the window got the focus (the Enter that started it, a page scrolled in the window
    /// that was in front): winit reports a press that wasn't made here, and it presses nothing.
    pub(super) fn key_held_over(&mut self, name: Option<K>) {
        if let Some(name) = name.filter(|k| !self.held_over.contains(k)) {
            self.held_over.push(name);
        }
    }

    /// The key that moves the slider comes up: the keys' gesture ends, its last value sent as the release and read back.
    /// Another key coming up (Right, when Left was pressed before it was let go) ends nothing.
    pub(super) fn key_up(&mut self, name: Option<&K>) {
        self.held_over.retain(|k| Some(k) != name);
        self.key_origins.retain(|(k, _)| Some(k) != name);
        if self.spent.as_ref() == name {
            self.spent = None;
        }
        if name.is_some()
            && self.nudging.as_ref() == name
            && self.dialog.is_none()
            && self.fx.pick.is_none()
            && self.fx.menu.is_none()
        {
            self.release_keys();
        }
    }

    /// A key pressed, or its repeat while it is held: the dialog's, the picker's or the open menu's, else the focused
    /// control's, else a shortcut or a scroll. True when it asked to close the window.
    pub(super) fn key_down(&mut self, name: Option<&K>, typed: Option<&str>, repeat: bool) -> bool {
        if self.updates.blocks_input() {
            self.say_update_paused();
            self.key_held_over(name.cloned());
            return false;
        }
        let held_over = name.is_some_and(|k| self.held_over.contains(k));
        let repeat = repeat || held_over;
        let origin = if let Some(form) = &self.dialog {
            KeyOrigin::Settings {
                in_list: form.focus_in_list(),
            }
        } else if self.fx.pick.is_some() {
            KeyOrigin::Picker
        } else {
            KeyOrigin::Page
        };
        if !repeat && let Some(key) = name {
            self.key_origins.retain(|(k, _)| k != key);
            self.key_origins.push((key.clone(), origin));
        }
        if repeat && origin != KeyOrigin::Page {
            let same_context = self.key_origins.iter().any(|(k, from)| {
                Some(k) == name
                    && match (*from, origin) {
                        (KeyOrigin::Picker, KeyOrigin::Picker) => true,
                        (KeyOrigin::Settings { in_list: was }, KeyOrigin::Settings { in_list }) => {
                            was == in_list || !matches!(name, Some(K::Left | K::Right))
                        }
                        _ => false,
                    }
            });
            if !same_context {
                return false;
            }
        }
        if !repeat {
            self.spent = None;
        } else if self.spent.is_some() && self.spent.as_ref() == name {
            return false;
        }
        // Enter held on what opened a menu, the picker or the dialog doesn't go on to press in it, and one key press
        // closes one thing.
        let once = repeat && matches!(name, Some(K::Enter | K::Space | K::Escape));
        // Alt+Space and the like are the system's, also where the toolkit doesn't look at them. (A letter may need
        // AltGr to be typed.)
        let others = self.other_mods() && !matches!(name, Some(K::Char(_)));
        let not_ours = once || others || held_over;
        if let Some(f) = &mut self.dialog {
            if let Some(name) = name.filter(|_| !not_ours) {
                let out = f.key(name, self.mods, typed);
                self.dialog_outcome(out);
                if self.dialog.is_none() {
                    self.focus_back_to(self.dialog_from);
                }
            }
            return false;
        }
        if self.fx.pick.is_some() {
            let in_hex = self.fx.pick.as_ref().is_some_and(ColourPick::in_hex);
            let word = in_hex && !self.logo && word_key(keys::MAC, self.mods, name);
            if let Some(name) = name.filter(|_| !not_ours || word && !held_over) {
                self.picker_key(name, typed);
                if self.fx.pick.is_none() {
                    self.focus_back();
                }
            }
            return false;
        }
        if self.fx.menu.is_some() {
            return !once && self.menu_key(name);
        }
        if self.focus_key(name, repeat) || once {
            return false;
        }
        // The key is for the page now, so what was lost doesn't come back under it: held on, it would move a slider.
        if name.is_some() {
            self.lost = false;
        }
        if self.other_mods() {
            return false;
        }
        match (name, self.mods.ctrl) {
            // Once per press: it writes.
            (Some(K::Char('z')), true) if !repeat => self.undo(),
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
        false
    }

    /// A key with a dropdown's list open: the arrows, Home and End move along it, Enter and Space pick, Escape and Tab
    /// close it, and the keyboard is back on the dropdown. Nothing with Ctrl, Alt or the Windows key held: Alt+Space is
    /// the window's menu, not a choice.
    fn menu_key(&mut self, name: Option<&K>) -> bool {
        if self.mods.ctrl || self.other_mods() {
            return false;
        }
        let Some(m) = &mut self.fx.menu else {
            return false;
        };
        let mut quit = false;
        match name {
            Some(K::Down) => m.step(true),
            Some(K::Up) => m.step(false),
            Some(K::Home) => {
                m.highlight(0);
            }
            Some(K::End) => {
                m.highlight(m.items.len().saturating_sub(1));
            }
            Some(K::Escape | K::Tab) => {
                self.fx.menu = None;
                self.focus_back();
                // Held, it doesn't go on to walk the page.
                self.spent = name.cloned();
            }
            Some(K::Enter | K::Space) => {
                let chosen = m.chosen();
                self.fx.menu = None;
                self.focus_back();
                if let Some(hit) = chosen {
                    quit = self.activate_hit(hit);
                }
            }
            _ => {}
        }
        self.redraw();
        quit
    }
}

/// Option with an arrow, Backspace or Delete, on a Mac: a text field moves and deletes by the word with it.
pub(super) fn word_key(mac: bool, mods: Mods, name: Option<&K>) -> bool {
    mac && mods.alt
        && !mods.control
        && matches!(name, Some(K::Left | K::Right | K::Backspace | K::Delete))
}
