//! The pointer: taking hold of a slider, a dial or an EQ handle and letting go, the dropdown's menu and the colour
//! picker, the pointer's shape, presses and releases, and what a click on a region does.

use super::*;

impl App {
    /// Takes hold of a slider at the press; the value jumps to the point unless the thumb was taken.
    pub(super) fn grab(&mut self, s: Setting, r: Rect, x: f32, y: f32) {
        let shown = self.desk.shown(&self.model);
        if self.hits.is_dial(s) {
            let Some(slider) = s
                .current(&shown)
                .and_then(|v| slider_for(s, v, &shown, false))
            else {
                return;
            };
            let mut knob = crate::dial::knob_for(slider);
            // The dial's region is its square; the knob takes a press inside its circle. The circle round the
            // square (its half-diagonal as radius) makes the corners take hold too, as the region promises.
            let grow = r.w.max(r.h) * (std::f32::consts::SQRT_2 - 1.0) / 2.0;
            if knob.press(r.inset(-grow), x, y) {
                let v = s.val_of(knob.value());
                self.capture = Some(Capture {
                    setting: s,
                    grip: Grip::Knob(knob),
                });
                self.intent(s, v, Phase::Drag);
            }
            return;
        }
        let vertical = vertical(s, r);
        let Some(slider) = s
            .current(&shown)
            .and_then(|v| slider_for(s, v, &shown, vertical))
        else {
            return;
        };
        // The kit drew the toolkit's slider in `r`, so `r` is the rectangle its thumb travels in.
        self.take(s, r, slider, x, y, 0.0);
    }

    /// The press of a Bass or Treble slider: flat, in whole dB (`pages::TONE_BANDS`).
    pub(super) fn grab_tone(&mut self, s: Setting, r: Rect, x: f32, y: f32) {
        let shown = self.desk.shown(&self.model);
        let Some(slider) = s.current(&shown).and_then(|v| tone_slider(s, v, &shown)) else {
            return;
        };
        self.take(s, r, slider, x, y, 0.0);
    }

    /// Takes hold of a band's handle on the EQ curve, when the press is within reach of it: the same capture, drag
    /// throttle and Undo as the band's slider, with the pointer's height mapped through the preamp's offset. The
    /// handle is taken where the toolkit's thumb stands, so a press never moves the band, wherever on the handle it
    /// lands and even when the preamp has pushed the handle past the plot's end (drawn clamped there); the drag then
    /// moves the band by what the pointer moved. `column` is the plot as drawn, not as the scrolled view cut it.
    pub(super) fn grab_handle(&mut self, s: Setting, y: f32) {
        let Some(column) = self.hits.whole_of(Hit::Handle(s)) else {
            return;
        };
        let shown = self.desk.shown(&self.model);
        let pre = shown.status.eq_preamp_db.unwrap_or(0.0);
        let Some(v) = s.current(&shown) else { return };
        let Some(slider) = slider_for(s, v, &shown, true) else {
            return;
        };
        let at = crate::pages::handle_y(column, f64::from(s.unit_of(v)) + pre);
        if (y - at).abs() > HANDLE_REACH {
            return;
        }
        let track = crate::pages::handle_track(column, pre);
        let (cx, cy) = slider.thumb_center(track);
        self.take(s, track, slider, cx, cy, y - cy);
    }

    /// The press of a slider in `track`: it takes the pointer, and the value it lands on is sent.
    pub(super) fn take(
        &mut self,
        s: Setting,
        track: Rect,
        mut slider: Slider,
        x: f32,
        y: f32,
        dy: f32,
    ) {
        if !slider.press(track, x, y) {
            return;
        }
        let v = s.val_of(slider.value());
        self.capture = Some(Capture {
            setting: s,
            grip: Grip::Slider { track, slider, dy },
        });
        self.intent(s, v, Phase::Drag);
    }

    /// Lets go of the slider in hand: its last value is sent.
    /// The page's scrollbar is dropped where it is.
    pub(super) fn let_go(&mut self) {
        self.fx.bar.cancel();
        if let Some(mut c) = self.capture.take() {
            c.release();
            self.intent(c.setting, c.val(), Phase::Release);
        }
    }

    /// Opens a dropdown's choices under it, the one the G6 has ticked.
    pub(super) fn open_menu(&mut self, s: Setting) {
        let Some(r) = self.open_anchor(s) else {
            return;
        };
        let shown = self.desk.shown(&self.model);
        self.fx.menu = Some(crate::fx::choices(s, &shown, r, self.frosted()));
        self.menu_down = false;
        self.redraw();
    }

    /// Where what `s` opens hangs from: its control, where it stands once a scroll under way has ended (Tab may have
    /// just brought it into view).
    pub(super) fn open_anchor(&self, s: Setting) -> Option<Rect> {
        let hit = Hit::Open(s);
        let whole = self.hits.focused(Focus::Open(s))?.rect;
        let landed = self.landed(whole);
        if landed == whole {
            self.hits.rect_of(hit).or(Some(whole))
        } else {
            Some(landed)
        }
    }

    // ---- the colour picker ---------------------------------------------------------------------

    /// Opens the toolkit's colour picker on the Lighting page's Colour row, on the colour the row shows (or a mid
    /// grey when nothing has been set from here: the G6 can't be asked).
    pub(super) fn open_picker(&mut self) {
        let Some(anchor) = self.open_anchor(Setting::Colour) else {
            return;
        };
        let original = Setting::Colour.current(&self.desk.shown(&self.model));
        let mut pk = ColourPick::open(anchor, pick::rgb_or_fallback(original), original);
        pk.effect_before = self.effect_before();
        pk.place(popup_area(self.logical()));
        self.key_origins
            .retain(|(_, origin)| *origin != super::keyboard::KeyOrigin::Picker);
        self.fx.pick = Some(pk);
        self.redraw();
    }

    /// Sends a colour through the desk, as a click at once, throttled while the pointer holds a marker, and with the
    /// last value always on release. It goes as the Colour row's own change ([`App::intent_sent`]): a running effect
    /// stops first, and the prefs forget it, so it can't paint over the colour picked.
    pub(super) fn write_colour(&mut self, v: Val, phase: Phase) {
        if self.intent_sent(Setting::Colour, v, phase)
            && let Some(pk) = &mut self.fx.pick
        {
            pk.sent = Some(v);
        }
    }

    /// Sends what the desk's tick released (a throttled value that waited out its time). A colour that goes while the
    /// picker is open is the picker's: it is recorded as sent, so a cancel puts the colour from before the open back.
    /// A colour going now stops a running effect first, as one sent at once does ([`App::intent_sent`]).
    pub(super) fn send_ticked(&mut self, cmd: Cmd) {
        if let Cmd::Write(w) = &cmd
            && w.setting == Setting::Colour
        {
            let v = w.val;
            for stop in self.effect_cmds(Setting::Colour, v) {
                self.send(stop);
            }
            self.remember_effect(Setting::Colour, v);
            self.sync_meter();
            if let Some(pk) = &mut self.fx.pick {
                pk.sent = Some(v);
            }
        }
        self.send(cmd);
    }

    /// Closes the colour picker. Accepting keeps the colour, sending it when the last one did not go; anything else is
    /// a cancel: the colour from before the open is written back, if something was written during this open.
    pub(super) fn close_picker(&mut self, accept: bool) {
        let Some(pk) = self.fx.pick.take() else {
            return;
        };
        let in_hand = self.desk.dragging() == Some(Setting::Colour);
        let mut write = pick::on_close(pk.sent, pk.colour(), pk.original, accept, in_hand);
        // With no colour known before the open, a cancel that restarts an effect puts back the colour that effect
        // runs in (the worker's red when none is known), so the device, the row and the run agree.
        if !accept
            && write.is_none()
            && pk.sent.is_some()
            && pk.original.is_none()
            && let Some(b) = pk.effect_before
            && b.effect.is_some()
        {
            write = Some(intent::rgb_val(b.colour.unwrap_or(intent::RESTORE_DEFAULT)));
        }
        // A drag left in hand must not send its waiting value after the fact: it would overwrite what goes now.
        let now = self.now();
        self.desk.abandon(Setting::Colour, now);
        if let Some(v) = write {
            self.write_colour(v, if accept { Phase::Release } else { Phase::Click });
        }
        if !accept && pk.sent.is_some() {
            if self.desk.undo.is_some_and(|u| u.setting == Setting::Colour) {
                self.desk.undo = None;
            }
            // Putting the colour back is itself an undo: it leaves no step, and its toast offers none.
            if let Some(pending) = self.desk.pending.get_mut(&Setting::Colour) {
                pending.undo = true;
            }
        }
        // A cancel after a colour went puts back the effect that colour stopped, at its period and in its colour, and
        // the prefs' record and a resume still waiting (a colour sent forgets them even with no effect running).
        if !accept
            && pk.sent.is_some()
            && let Some(b) = pk.effect_before
            && self.model.effect.is_none()
        {
            if let Some(effect) = b.effect {
                self.model.music_wheel = b.wheel;
                let v = Val::Int(intent::effect_index(Some(effect)) as i64);
                for cmd in intent::effect_cmds_at(&mut self.model, b.colour, v, b.period) {
                    self.send(cmd);
                }
            }
            self.resume = b.resume;
            if self.prefs.effect != b.pref {
                self.prefs.effect = b.pref;
                self.prefs.save();
            }
            self.sync_meter();
        }
        self.redraw();
    }

    /// The effect running now, the colour it runs in, and what the prefs and a waiting resume remember, as
    /// [`pick::EffectBefore`] keeps them; `None` when there is nothing of an effect to put back.
    pub(super) fn effect_before(&self) -> Option<pick::EffectBefore> {
        (self.model.effect.is_some() || self.prefs.effect.is_some() || self.resume.is_some()).then(
            || pick::EffectBefore {
                effect: self.model.effect,
                period: self.model.effect_period,
                wheel: self.model.music_wheel,
                colour: self.desk.shown(&self.model).colour,
                pref: self.prefs.effect,
                resume: self.resume,
            },
        )
    }

    /// A press with the colour picker open: it is the picker's on its card; anywhere else the picker closes as a
    /// cancel and nothing under it is pressed.
    pub(super) fn picker_press(&mut self, x: f32, y: f32, clicks: u8) {
        let Some(pk) = self.fx.pick.as_mut() else {
            return;
        };
        let press = pk.press(x, y, self.mods.shift, clicks);
        let colour = match press {
            Press::Away => {
                self.close_picker(false);
                return;
            }
            Press::Colour(v) => Some(v),
            Press::Taken => None,
        };
        if let Some(v) = colour {
            // A press is the start of a drag, as a slider's press is: it goes at once, and the whole press, drag and
            // release is one step for Undo.
            self.write_colour(v, Phase::Drag);
        }
        self.redraw();
    }

    /// The pointer moved with the picker open: a held marker follows it, a selection in the hex field grows. True
    /// when the picture changed.
    pub(super) fn picker_move(&mut self, x: f32, y: f32) -> bool {
        let Some(pk) = self.fx.pick.as_mut() else {
            return false;
        };
        let (redraw, colour) = pk.drag(x, y);
        if let Some(v) = colour {
            // Throttled like a dragged slider: the desk keeps the newest value and sends it when its time comes.
            self.write_colour(v, Phase::Drag);
        }
        redraw
    }

    /// The button went up over the open picker: the drag's last colour goes, whenever it was held.
    pub(super) fn picker_release(&mut self) {
        let Some(pk) = self.fx.pick.as_mut() else {
            return;
        };
        let colour = pk.release();
        if let Some(v) = colour {
            self.write_colour(v, Phase::Release);
        }
        self.redraw();
    }

    /// A key with the picker open: Tab between the parts, the arrows (Shift for more), Enter accepts, Escape cancels.
    pub(super) fn picker_key(&mut self, name: &keys::KeyName, typed: Option<&str>) {
        let Some(pk) = self.fx.pick.as_mut() else {
            return;
        };
        let (outcome, colour) = pk.key(name, self.mods, typed);
        if let Some(v) = colour {
            // Held keys send like a drag: at most one write per interval, the newest value last (`close_picker` and
            // the picker's accept send what was left waiting).
            self.write_colour(v, Phase::Drag);
        }
        match outcome {
            colour_picker::Outcome::Accept => self.close_picker(true),
            colour_picker::Outcome::Cancel => self.close_picker(false),
            colour_picker::Outcome::Redraw | colour_picker::Outcome::Colour => self.redraw(),
            colour_picker::Outcome::None | colour_picker::Outcome::Unused => {}
        }
    }

    // ---- pointer -----------------------------------------------------------------------------

    /// The window's edge at (`x`, `y`) that a press resizes by. The page's scrollbar lies in the right edge's band and
    /// goes before it, the corner's part of the band included, but for a strip at the very edge
    /// ([`scrollbar::RESIZE_STRIP`]) and the band along the window's bottom.
    pub(super) fn edge(&self, x: f32, y: f32) -> Option<ResizeDirection> {
        // A system frame resizes the window itself.
        if self.maximized || !self.model.os.own_caption_buttons {
            return None;
        }
        let (w, h) = self.logical();
        window::edge_at(x, y, w, h).filter(|dir| {
            !matches!(dir, ResizeDirection::East | ResizeDirection::SouthEast)
                || x >= w - scrollbar::RESIZE_STRIP
                || y >= h - window::EDGE
                || mdshared_ui::scroll::bar_at(self.bars(), x, y).is_none()
        })
    }

    pub(super) fn pointer_moved(&mut self, x: f32, y: f32) {
        let before = self.pointer.and_then(|(x, y)| self.hits.at_rect(x, y));
        self.pointer = Some((x, y));
        let mut changed = false;
        let fine = self.mods.shift;
        if let Some(c) = &mut self.capture {
            if c.drag(x, y, fine) {
                let (s, v) = (c.setting, c.val());
                self.intent(s, v, Phase::Drag);
            }
            return;
        }
        if self.bar_moved(x, y) {
            return;
        }
        if self.fx.pick.is_some() {
            if self.picker_move(x, y) {
                self.redraw();
            }
            self.update_cursor(x, y);
            return;
        }
        if let Some(m) = &mut self.fx.menu {
            if m.pointer(x, y) {
                self.redraw();
            }
            self.update_cursor(x, y);
            return;
        }
        if let Some(f) = &mut self.dialog {
            changed |= f.pointer_move(x, y);
        } else {
            changed |= before != self.hits.at_rect(x, y);
            // The tip's wait counts from the pointer coming to rest, so a move on the same control starts it again
            // even when nothing drawn changed.
            let over = self.tip_over(x, y);
            changed |= self.fx.tip.hover_at(Instant::now(), over, (x, y));
        }
        self.update_cursor(x, y);
        if changed {
            self.redraw();
        }
    }

    /// The tip over the read-only control at (`x`, `y`), from the regions the last frame recorded; nothing while a
    /// dialog, a menu, the colour picker or a closing dialog has the window.
    pub(super) fn tip_over(&self, x: f32, y: f32) -> Option<Over<Rect>> {
        if self.dialog.is_some()
            || self.fx.leaving.is_some()
            || self.fx.menu.is_some()
            || self.fx.pick.is_some()
        {
            return None;
        }
        crate::frame::tip_over(&self.hits, x, y)
    }

    /// The pointer's shape at (`x`, `y`): a resize edge, not-allowed over a read-only control, or the arrow. A
    /// scrollbar in hand keeps the arrow whatever it passes over.
    pub(super) fn cursor_at(&self, x: f32, y: f32) -> Cursor {
        if self.fx.bar.held().is_some() {
            return Cursor::Default;
        }
        let inert = self.fx.pick.is_none()
            && self.dialog.is_none()
            && self.fx.menu.is_none()
            && matches!(self.hits.at(x, y), Some(Hit::Inert(_)));
        cursor::pick([
            cursor::of_window_edge(self.edge(x, y)),
            inert.then_some(Cursor::NotAllowed),
        ])
    }

    /// Shows the pointer's shape at (`x`, `y`). The toolkit's `cursor` tells the window only when it changes.
    pub(super) fn update_cursor(&mut self, x: f32, y: f32) {
        let shape = self.cursor_at(x, y);
        if let Some(icon) = self.cursor.set(shape)
            && let Some(w) = &self.window
        {
            w.set_cursor(icon);
        }
    }

    /// The window lost the focus: whatever the pointer had in hand is let go with no click, since winit sends no
    /// release for a press the window lost and the press left behind would act on a later release.
    /// A slider held is let go there, a colour marker too (its last colour goes, and the picker stays open without
    /// one in hand); a control, a dropdown's item and the settings dialog's press and text drag are dropped. The click
    /// count starts again, so click, Alt-Tab, back, click is not a double click.
    pub(super) fn focus_lost(&mut self) {
        self.let_go();
        self.leave_keys();
        self.held_over.clear();
        self.key_origins.clear();
        self.spent = None;
        self.picker_release();
        self.pressed = None;
        self.menu_down = false;
        self.clicks.reset();
        // Another window may have set the pointer's shape meanwhile.
        self.cursor.forget();
        if let Some(f) = &mut self.dialog {
            let _ = f.cancel();
        }
    }

    /// How many presses in a row this one is (1, 2 or 3), by the system's double-click time and rectangle: the
    /// toolkit's click counter.
    pub(super) fn clicks(&mut self, x: f32, y: f32) -> u8 {
        let slop = clicks::click_slop(platform::double_click_size(), self.scale);
        self.clicks.press(
            Instant::now(),
            (x, y),
            (),
            platform::double_click_time(),
            slop,
        ) as u8
    }

    pub(super) fn pressed_at(&mut self, x: f32, y: f32) {
        let hit = self.hits.at(x, y);
        if (self.updates.blocks_input() && hit != Some(Hit::Close))
            || (self.device_paused()
                && self.dialog.is_none()
                && matches!(
                    hit,
                    Some(
                        Hit::Slide(_) | Hit::Tone(_) | Hit::Handle(_) | Hit::Set(..) | Hit::Open(_)
                    )
                ))
        {
            self.say_update_paused();
            return;
        }
        #[cfg(windows)]
        if self.dialog.is_none()
            && self.fx.menu.is_none()
            && self.fx.pick.is_none()
            && matches!(hit, Some(Hit::Slide(_) | Hit::Tone(_) | Hit::Handle(_)))
        {
            self.access_finish_range(self.now());
        }
        // A bar still held had its release lost: a new press starts afresh.
        self.fx.bar.cancel();
        let clicks = self.clicks(x, y);
        // Whatever the press is on, also in an open list or the dialog, the keyboard is let go of: no key presses
        // a control that shows no ring.
        self.focus_by_pointer(None);
        if let Some(f) = &mut self.dialog {
            let out = f.press(x, y, self.mods, clicks);
            self.dialog_outcome(out);
            return;
        }
        // An open dropdown takes the click: on it, the choice is made on release; beside it, it closes.
        if let Some(m) = &self.fx.menu {
            if m.contains(x, y) {
                self.menu_down = true;
            } else {
                self.fx.menu = None;
                self.redraw();
            }
            return;
        }
        // The colour picker takes the press while it is open, wherever it is.
        if self.fx.pick.is_some() {
            self.picker_press(x, y, clicks);
            return;
        }
        // A control just pressed shows no tip until the pointer has left it.
        self.fx.tip.press(self.hits.at_rect(x, y).map(|(_, r)| r));
        if let (Some(dir), Some(w)) = (self.edge(x, y), &self.window) {
            let _ = w.drag_resize_window(dir);
            return;
        }
        if self.bar_press(x, y) {
            return;
        }
        let at = self.hits.stop_at(x, y);
        // Orientation and travel come from the whole slider, not the part of it the view left in sight.
        if let Some((Hit::Slide(s), cut)) = self.hits.at_rect(x, y) {
            let r = self.hits.whole_slider_at(Hit::Slide(s), cut, x, y);
            self.focus_by_pointer(at);
            self.focus = at;
            self.grab(s, r, x, y);
            return;
        }
        if let Some((Hit::Tone(s), cut)) = self.hits.at_rect(x, y) {
            let r = self.hits.whole_slider_at(Hit::Tone(s), cut, x, y);
            self.focus_by_pointer(at);
            self.focus = at;
            self.grab_tone(s, r, x, y);
            return;
        }
        // A press anywhere else takes the keyboard off what had it.
        self.focus_by_pointer(at);
        if let Some(Hit::Handle(s)) = self.hits.at(x, y) {
            self.grab_handle(s, y);
            return;
        }
        match self.hits.at(x, y) {
            Some(Hit::Drag) => {
                if clicks >= 2 {
                    if let Some(w) = &self.window {
                        window::title_double_click(w);
                    }
                } else if let Some(w) = &self.window {
                    let _ = w.drag_window();
                }
            }
            Some(hit) => {
                self.pressed = Some(hit);
                self.redraw();
            }
            None => {}
        }
    }

    pub(super) fn release_without_position(&mut self) {
        self.let_go();
        self.picker_release();
        self.pressed = None;
        self.menu_down = false;
        if let Some(dialog) = &mut self.dialog {
            let _ = dialog.cancel();
        }
        self.redraw();
    }

    /// A release at `x`, `y`. True when it asked to close the window.
    pub(super) fn released_at(&mut self, x: f32, y: f32) -> bool {
        if self.bar_release(x, y) {
            return false;
        }
        if self.capture.is_some() {
            self.let_go();
            return false;
        }
        if self.fx.pick.is_some() {
            self.picker_release();
            return false;
        }
        let pressed_on_menu = std::mem::take(&mut self.menu_down);
        let mut quit = false;
        if let Some(m) = &mut self.fx.menu {
            // Only a press that began on the list chooses: a release with no press of its own (the window lost the
            // focus in between) picks nothing.
            if pressed_on_menu && m.contains(x, y) {
                m.pointer(x, y);
                let chosen = m.chosen();
                if chosen.is_some() {
                    self.fx.menu = None;
                }
                if let Some(hit) = chosen {
                    quit = self.activate_hit(hit);
                }
                self.redraw();
            }
            return quit;
        }
        if let Some(f) = &mut self.dialog {
            let out = f.release(x, y);
            self.dialog_outcome(out);
            return false;
        }
        let pressed = self.pressed.take();
        let over = self.hits.at(x, y);
        self.redraw();
        if let (Some(a), Some(b)) = (pressed, over)
            && a == b
        {
            return self.activate_hit(a);
        }
        false
    }

    /// Acts on a hit. True when it was the close button: the caller owns the event loop that ends the run.
    pub(super) fn activate_hit(&mut self, hit: Hit) -> bool {
        if !hit.acts() {
            return false;
        }
        match hit {
            Hit::Nav(page) => self.set_page(page),
            // From a stage, the page shows the way back (the keys hand the focus over, `press_focus`).
            Hit::Stage(page, id) => {
                self.set_page(page);
                if self.page == page {
                    self.from_stage = Some((page, id));
                }
            }
            Hit::Back => {
                self.from_stage = None;
                self.set_page(Page::Chain);
            }
            Hit::Settings => self.open_dialog(0),
            Hit::Retry | Hit::Refresh => self.ask_read(true),
            Hit::Min => {
                if let Some(w) = &self.window {
                    w.set_minimized(true);
                }
            }
            Hit::Max => {
                if let Some(w) = &self.window {
                    w.set_maximized(!w.is_maximized());
                }
            }
            Hit::Close => return true,
            Hit::Set(s, v) => self.intent(s, v, Phase::Click),
            Hit::Open(Setting::Colour) => self.open_picker(),
            Hit::Open(s) => self.open_menu(s),
            // A slider is taken on the press (`grab`), not on a click.
            Hit::Slide(_)
            | Hit::Tone(_)
            | Hit::Handle(_)
            | Hit::Drag
            | Hit::Inert(_)
            | Hit::Blocked => {}
            Hit::Run(job) => self.run_job(job),
            Hit::Gear(i) => self.gear = if self.gear == Some(i) { None } else { Some(i) },
            Hit::Label => {}
        }
        self.redraw();
        false
    }
}
