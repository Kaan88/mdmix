//! Windows adapter for mdmix's own winit loop.

use std::cell::Cell;

use crate::access::{self, Access, Target};
use mdshared_ui::a11y::accesskit::Action;
use mdshared_ui::a11y::{self, Request};

use super::*;

#[derive(Default)]
pub(super) struct WindowAccess {
    pub adapter: Option<accesskit_winit::Adapter>,
    pub active: bool,
    pub dirty: Cell<bool>,
    pub last_scroll: Option<f32>,
    tree: Access,
    range_release: Option<(Setting, Instant)>,
}

impl From<accesskit_winit::Event> for UserEvent {
    fn from(event: accesskit_winit::Event) -> Self {
        Self::Access(event)
    }
}

pub(super) fn recording_hits() -> Hits {
    let mut hits = Hits::default();
    hits.access = Some(Default::default());
    hits
}

impl App {
    pub(super) fn access_output_left(&mut self) {
        if self
            .access
            .range_release
            .is_some_and(|(setting, _)| crate::desk::per_output(setting))
        {
            self.access.range_release = None;
        }
        self.access.dirty.set(true);
    }

    pub(super) fn access_wake(&mut self, now: Instant) -> Option<Instant> {
        let (_, due) = self.access.range_release?;
        if now < due {
            return Some(due);
        }
        self.access_finish_range(now);
        None
    }

    pub(super) fn access_finish_range(&mut self, now: Instant) {
        let Some((setting, _)) = self.access.range_release.take() else {
            return;
        };
        if self.capture.is_none() && self.nudging.is_none() && self.desk.dragging() == Some(setting)
        {
            let (cmd, toast) = self.desk.end_gesture(&mut self.model, setting, now);
            if let Some(cmd) = cmd {
                self.send_ticked(cmd);
            }
            if let Some(toast) = toast {
                self.say(toast);
            }
            self.redraw();
        }
    }

    pub(super) fn update_access(&mut self, shown: &Model) {
        if !self.access.active {
            return;
        }
        let connection_live = !self.window_in_background();
        let update = self.access.tree.build(&access::Frame {
            hits: &self.hits,
            model: shown,
            gear: self.gear,
            page: self.page,
            scale: self.scale,
            maximized: self.maximized,
            focus: self
                .focus
                .or_else(|| self.place.as_ref().filter(|_| self.lost).map(|p| p.focus)),
            lost: self.lost,
            connection_live,
            settings: self.dialog.as_ref(),
            fx: &self.fx,
        });
        self.access.dirty.set(false);
        if let (Some(adapter), Some(update)) = (&mut self.access.adapter, update) {
            adapter.update_if_active(|| update);
        }
    }

    pub(super) fn access_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        event: accesskit_winit::Event,
    ) {
        use accesskit_winit::WindowEvent as Event;
        if self
            .window
            .as_ref()
            .is_none_or(|w| w.id() != event.window_id)
        {
            return;
        }
        match event.window_event {
            Event::InitialTreeRequested => {
                self.access.active = true;
                self.access.dirty.set(true);
                self.draw();
            }
            Event::ActionRequested(raw)
                if self.access.active && !self.hidden && !self.start_hidden && !self.minimized =>
            {
                // The input/model may have changed since the node was served. Resolve the request
                // against the current frame, including pending values and any popup or gating change.
                if self.access.dirty.get() {
                    self.draw();
                }
                if self.access_request(a11y::request(raw)) {
                    self.close_or_hide(event_loop);
                }
            }
            Event::AccessibilityDeactivated => {
                self.access.active = false;
                self.access.tree = Access::default();
                self.hits.access = None;
            }
            _ => {}
        }
    }

    /// Resolve only nodes in this frame's frontmost input scope. Return true for the window's Close button.
    fn access_request(&mut self, request: Request) -> bool {
        self.access_request_at(request, self.now())
    }

    fn access_request_at(&mut self, request: Request, now: Instant) -> bool {
        if self.access.dirty.get() {
            return false;
        }
        let id = request.node();
        let Some(&target) = self
            .access
            .tree
            .targets
            .get(&id)
            .filter(|_| self.access.tree.tree.accepts(id))
        else {
            return false;
        };
        if self.updates.blocks_input() {
            return matches!(
                target,
                Target::Region {
                    hit: Hit::Close,
                    ..
                }
            ) && matches!(request, Request::Click(_));
        }
        if matches!(request, Request::Focus(_))
            && let Some(window) = &self.window
            && !window.has_focus()
        {
            window.focus_window();
        }
        match target {
            Target::Region {
                hit,
                focus,
                expanded,
                ..
            } => {
                return self.access_region(hit, focus, expanded, request, now);
            }
            Target::Reveal(rect) if matches!(request, Request::ScrollIntoView(_)) => {
                let rect = self.landed(rect);
                if rect.y < self.view.y {
                    self.scroll_by(self.view.y - rect.y + 12.0);
                } else if rect.bottom() > self.view.bottom() {
                    self.scroll_by(self.view.bottom() - rect.bottom() - 12.0);
                }
            }
            Target::Reveal(_) => {}
            Target::Menu(i) => {
                if let Some(menu) = &mut self.fx.menu
                    && matches!(
                        request,
                        Request::Focus(_) | Request::ScrollIntoView(_) | Request::Click(_)
                    )
                    && menu.highlight(i)
                {
                    if matches!(request, Request::Click(_))
                        && let Some(hit) = menu.chosen()
                    {
                        self.fx.menu = None;
                        self.menu_down = false;
                        self.activate_hit(hit);
                        self.focus_back();
                    }
                    self.redraw();
                }
            }
            Target::SettingsPage(i) if matches!(request, Request::Focus(_) | Request::Click(_)) => {
                if let Some(form) = &mut self.dialog {
                    let rect = form.list_item_rect(i);
                    self.access_dialog_pointer(rect, true);
                }
            }
            Target::SettingsChoice { id, index } => {
                use keys::KeyName as K;
                if let Some(form) = &mut self.dialog
                    && form.focus_row(id)
                    && let Some(Value::Choice(selected)) = form.value(id)
                {
                    if matches!(request, Request::Click(_)) && index != selected {
                        let mods = Mods::default();
                        if form.menu_rect().is_some() {
                            form.key(&K::Escape, mods, None);
                        }
                        form.key(&K::Enter, mods, None);
                        let direction = if index > selected { K::Down } else { K::Up };
                        for _ in 0..index.abs_diff(selected) {
                            form.key(&direction, mods, None);
                        }
                        let out = form.key(&K::Enter, mods, None);
                        self.dialog_outcome(out);
                    } else {
                        self.redraw();
                    }
                }
            }
            Target::SettingsRow { id, rect } => match request {
                Request::Click(_) => self.access_dialog_pointer(rect, true),
                Request::Focus(_) => {
                    if let Some(form) = &mut self.dialog
                        && form.focus_row(id)
                    {
                        self.redraw();
                    }
                }
                _ => {}
            },
            Target::SettingsClose if matches!(request, Request::Focus(_) | Request::Click(_)) => {
                if let Some(form) = &mut self.dialog {
                    let rect = form.close_rect();
                    self.access_dialog_pointer(rect, matches!(request, Request::Click(_)));
                }
            }
            Target::Picker(control) => {
                self.access_finish_range(now);
                let Some(picker) = &mut self.fx.pick else {
                    return false;
                };
                let value = match request {
                    Request::Focus(_) => {
                        picker.focus_access(control);
                        None
                    }
                    Request::SetValue(_, text) if control == access::PickerControl::Hex => {
                        picker.set_hex_access(&text)
                    }
                    other => picker.set_range_access(control, |current| match other {
                        Request::SetNumber(_, n) if n.is_finite() => Some(n),
                        Request::SetValue(_, text) => {
                            let units: &[&str] = if control == access::PickerControl::Hue {
                                &["degrees", "°"]
                            } else {
                                &["%"]
                            };
                            access::number(&text, units)
                        }
                        Request::Other(r) if r.action == Action::Increment => Some(current + 1.0),
                        Request::Other(r) if r.action == Action::Decrement => Some(current - 1.0),
                        _ => None,
                    }),
                };
                if let Some(value) = value {
                    self.write_colour(value, Phase::Drag);
                }
                self.redraw();
            }
            Target::PickerClose(accept) if matches!(request, Request::Click(_)) => {
                self.close_picker(accept);
                self.focus_back();
            }
            Target::PickerClose(_) | Target::SettingsPage(_) | Target::SettingsClose => {}
        }
        false
    }

    fn access_dialog_pointer(&mut self, rect: Rect, click: bool) {
        if let Some(form) = &mut self.dialog
            && form.menu_rect().is_none()
            && rect.w > 0.0
            && rect.h > 0.0
        {
            let (x, y) = (rect.cx(), rect.cy());
            let press = form.press(x, y, Mods::default(), 1);
            if matches!(press, Outcome::Closed) {
                return;
            }
            let result = if click {
                form.release(x, y)
            } else {
                form.cancel()
            };
            let closing = matches!(result, Outcome::Closed);
            self.dialog_outcome(result);
            if closing {
                self.focus_back_to(self.dialog_from);
            }
        }
    }

    fn access_region(
        &mut self,
        hit: Hit,
        focus: Option<Focus>,
        expanded: Option<bool>,
        request: Request,
        now: Instant,
    ) -> bool {
        if self.capture.is_some() || !self.hits_fresh {
            return false;
        }
        if matches!(request, Request::Focus(_) | Request::ScrollIntoView(_)) {
            if let Some(stop) = focus.and_then(|f| self.hits.focused(f)) {
                if matches!(request, Request::Focus(_)) {
                    self.focus_on(stop);
                } else {
                    self.reveal(stop);
                    self.redraw();
                }
            }
            return false;
        }
        if let Some(open) = expanded {
            let open_requested = match request {
                Request::Expand(_) => true,
                Request::Collapse(_) => false,
                Request::Click(_) => !open,
                _ => return false,
            };
            if open_requested == open {
                return false;
            }
            if !open_requested && matches!(hit, Hit::Open(_)) {
                if hit == Hit::Open(Setting::Colour) {
                    self.close_picker(false);
                } else {
                    self.fx.menu = None;
                    self.menu_down = false;
                }
                self.focus_back();
                self.redraw();
                return false;
            }
        } else if !matches!(request, Request::Click(_)) {
            let shown = self.desk.shown(&self.model);
            if let Some((setting, value)) = access::range_action(hit, &shown, &request) {
                if self.nudging.is_some() {
                    self.release_keys();
                }
                if self
                    .access
                    .range_release
                    .is_some_and(|(old, _)| old != setting)
                {
                    self.access_finish_range(now);
                }
                self.intent(setting, value, Phase::Drag);
                if self.desk.dragging() == Some(setting) {
                    self.access.range_release = Some((setting, now + crate::desk::THROTTLE));
                }
            }
            return false;
        }
        self.release_keys();
        if matches!(hit, Hit::Open(_) | Hit::Settings)
            && let Some(stop) = focus.and_then(|f| self.hits.focused(f))
        {
            self.focus_on(stop);
            if self.hits.rect_of(hit).is_none() {
                self.draw();
            }
        }
        self.access_finish_range(now);
        let stage = self.from_stage;
        let close = self.activate_hit(hit);
        if matches!(hit, Hit::Open(_)) {
            self.focus_open_popup(true);
        }
        if matches!(hit, Hit::Nav(_) | Hit::Stage(..) | Hit::Back) {
            self.by_pointer = false;
        }
        // Same hand-over as Enter on a stage or its back button.
        match hit {
            Hit::Nav(page) => self.focus = Some(Focus::Nav(page)),
            Hit::Stage(page, _) if self.page == page => self.focus = Some(Focus::Back),
            Hit::Back => self.focus = stage.map(|(page, id)| Focus::Stage(page, id)),
            _ => {}
        }
        close
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn record(app: &mut App) {
        record_height(app, 720);
    }

    fn record_height(app: &mut App, height: u32) {
        let mut bmp = Bitmap::new(1100, height);
        let mut gfx = Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let shown = app.desk.shown(&app.model);
        let bar = crate::update::view::bar(&app.updates, app.installation.as_ref().err().copied());
        let input = FrameIn {
            update: bar.as_ref(),
            gear: app.gear,
            model: &shown,
            pal: app.pal(),
            page: app.page,
            size: (1100.0, height as f32),
            scroll: 0.0,
            maximized: false,
            hover: None,
            pointer: None,
            now: Instant::now(),
            pressed: None,
            dragging: None,
            focus: app.focus,
            back: false,
            frosted: false,
            meters: &app.meters,
        };
        let out = crate::frame::draw_frame_with_hits(
            &mut p,
            &input,
            app.dialog.as_mut(),
            &mut app.fx,
            recording_hits(),
        );
        app.hits = out.hits;
        app.hits_fresh = true;
        app.view = out.view;
        app.max_scroll = out.max_scroll;
        app.update_access(&shown);
    }

    #[test]
    fn requests_send_the_same_writes_as_the_regions_and_refuse_stale_disabled_nodes() {
        let (worker, writes) = Worker::idle();
        let mut app = App::new(Prefs::default(), worker, LevelsHandle::idle(), None);
        app.model = crate::sample::Sample::Busy.model();
        app.model.effect = None;
        app.page = Page::Playback;
        app.fx = Fx::still();
        app.access.active = true;
        record(&mut app);

        let direct = a11y::id("playback/Signal path/Direct Mode");
        app.access_request(Request::Click(direct));
        assert!(
            matches!(writes.try_recv(), Ok(Cmd::Write(w)) if w.setting == Setting::DirectMode && w.val == Val::On(true))
        );

        record(&mut app);
        let level = a11y::id("playback/Output/Volume");
        app.access_request(Request::Focus(level));
        assert_eq!(app.focus, Some(Focus::Slide(Setting::MasterVolume)));
        app.access_request(Request::SetNumber(level, 31.0));
        assert!(
            writes.try_recv().is_err(),
            "a dirty tree could not be refreshed"
        );
        record(&mut app);
        app.access_request(Request::SetNumber(level, 31.0));
        assert!(
            matches!(writes.try_recv(), Ok(Cmd::Write(w)) if w.setting == Setting::MasterVolume && w.val == Val::Int(31))
        );

        app.model.conn = Conn::Away("Disconnected".into());
        record(&mut app);
        app.access_request(Request::Click(direct));
        app.access_request(Request::SetNumber(level, 32.0));
        assert!(writes.try_recv().is_err());
    }
    fn app_at(page: Page) -> (App, std::sync::mpsc::Receiver<Cmd>) {
        let (worker, writes) = Worker::idle();
        let mut app = App::new(Prefs::default(), worker, LevelsHandle::idle(), None);
        app.model = crate::sample::Sample::Busy.model();
        app.model.effect = None;
        app.page = page;
        app.fx = Fx::still();
        app.access.active = true;
        record(&mut app);
        (app, writes)
    }

    fn ack(app: &mut App, setting: Setting, value: Val, now: Instant) {
        let read = ReadResult {
            user: false,
            status: Ok(app.model.status.clone()),
            mixer: app.model.mixer.clone(),
            mixer_why: None,
            notice: None,
            writes: vec![crate::worker::WriteOutcome {
                setting,
                val: value,
                result: Ok(()),
                follow_up: None,
                recheck: false,
            }],
            effect_ended: None,
            more: false,
            mute_notice: None,
            outside: None,
            outside_mdmix: false,
            accepted_output: None,
            switch_attempted: None,
            presence: None,
        };
        app.desk.reconcile(&mut app.model, read, now);
    }

    #[test]
    fn picker_apply_is_one_undo_and_cancel_does_not_create_undo() {
        for accept in [true, false] {
            let (mut app, writes) = app_at(Page::Lighting);
            app.model.colour = Some([255, 0, 0]);
            record(&mut app);
            let owner = a11y::id("lighting/Lighting/Colour");
            let hex = a11y::id("colour-picker/hex");
            let setting = Setting::Colour;
            let original = intent::rgb_val([255, 0, 0]);
            let first = intent::rgb_val([0, 255, 0]);
            let last = intent::rgb_val([0, 255, 4]);
            let now = Instant::now();
            app.access_request_at(Request::Expand(owner), now);
            assert!(app.fx.pick.as_ref().unwrap().look().ring);
            record(&mut app);
            app.access_request_at(Request::SetValue(hex, "#00ff00".into()), now);
            assert!(matches!(writes.try_recv(), Ok(Cmd::Write(w)) if w.val == first));
            ack(&mut app, setting, first, now);
            let later = Instant::now() + crate::desk::THROTTLE * 2;
            assert_eq!(app.access_wake(later), None);
            assert_eq!(
                app.desk.dragging(),
                Some(setting),
                "an open picker holds the gesture"
            );
            assert!(app.fx.toasts.current().next().is_none());

            record(&mut app);
            app.access_request_at(Request::SetValue(hex, "#00ff04".into()), later);
            if let Some(due) = app.desk.due()
                && let Some(cmd) = app.desk.tick(&app.model, due)
            {
                app.send_ticked(cmd);
            }
            assert!(
                writes
                    .try_iter()
                    .any(|cmd| matches!(cmd, Cmd::Write(w) if w.val == last))
            );
            ack(&mut app, setting, last, later);
            record(&mut app);
            let label = if accept {
                "Apply colour"
            } else {
                "Cancel colour picker"
            };
            app.access_request_at(
                Request::Click(a11y::id(&format!("colour-picker/{label}"))),
                later,
            );
            let final_value = if accept { last } else { original };
            assert!(
                writes
                    .try_iter()
                    .any(|cmd| matches!(cmd, Cmd::Write(w) if w.val == final_value))
            );
            ack(&mut app, setting, final_value, later);
            assert!(app.fx.pick.is_none());
            if accept {
                assert!(
                    matches!(app.desk.undo(&app.model, later), Ok(Some(Cmd::Write(w))) if w.val == original)
                );
            } else {
                assert!(app.desk.undo(&app.model, later).ok().flatten().is_none());
            }
        }
    }

    #[test]
    fn preparing_an_update_sends_the_readers_waiting_slider_value() {
        let (mut app, writes) = app_at(Page::Equalizer);
        let now = Instant::now();
        let setting = Setting::EqPreamp;
        let first = app
            .desk
            .intent(&app.model, setting, Val::Int(20), Phase::Drag, now);
        assert!(matches!(first, Ok(Some(Cmd::Write(_)))));
        let waiting = app
            .desk
            .intent(&app.model, setting, Val::Int(30), Phase::Drag, now);
        assert!(matches!(waiting, Ok(None)));
        app.access.range_release = Some((setting, now + crate::desk::THROTTLE));
        let payload = super::super::tests::downloaded_fixture(&mut app);
        app.prepare_swap(payload);
        assert!(app.access.range_release.is_none());
        assert!(
            matches!(writes.try_recv(), Ok(Cmd::Write(w)) if w.setting == Setting::EqPreamp && w.val == Val::Int(30))
        );
    }

    #[test]
    fn a_mouse_press_on_a_second_slider_finishes_the_reader_range() {
        let (mut app, writes) = app_at(Page::Playback);
        let id = a11y::id("playback/Output/Volume");
        app.access_request(Request::SetNumber(id, 31.0));
        assert!(matches!(writes.try_recv(), Ok(Cmd::Write(w)) if w.val == Val::Int(31)));
        record(&mut app);
        app.access_request(Request::SetNumber(id, 32.0));
        assert!(writes.try_recv().is_err());

        let second = Setting::NoiseReduction;
        let rect = Rect::new(400.0, 200.0, 200.0, 28.0);
        app.hits = Hits::default();
        app.hits.add(Hit::Slide(second), rect);
        app.maximized = true;
        let Val::Int(value) = second.current(&app.model).unwrap() else {
            panic!("slider sample");
        };
        let thumb = rect.x + 9.0 + value as f32 / 100.0 * (rect.w - 18.0);
        app.pressed_at(thumb, rect.cy());
        assert!(app.capture.is_some());
        assert!(matches!(writes.try_recv(), Ok(Cmd::Write(w))
            if w.setting == Setting::MasterVolume && w.val == Val::Int(32)));
    }

    #[test]
    fn square_arrows_move_accessible_focus_to_the_axis_they_adjust() {
        let (mut app, _) = app_at(Page::Lighting);
        app.model.colour = Some([255, 0, 0]);
        app.open_picker();
        app.fx
            .pick
            .as_mut()
            .unwrap()
            .focus_access(access::PickerControl::Brightness);
        for (key, expected) in [
            (keys::KeyName::Up, "colour-picker/Brightness"),
            (keys::KeyName::Right, "colour-picker/Saturation"),
        ] {
            let redraws = app.redraws.get();
            app.key_down(Some(&key), None, false);
            if key == keys::KeyName::Right {
                assert!(
                    app.redraws.get() > redraws,
                    "saturation was already at its limit"
                );
            }
            record(&mut app);
            let tree = app.access.tree.tree.full(a11y::id("mdmix"));
            assert_eq!(tree.focus, a11y::id(expected));
        }
    }

    #[test]
    fn a_reader_range_releases_at_its_deadline_and_output_change_cancels_the_timer() {
        let (mut app, writes) = app_at(Page::Equalizer);
        let now = Instant::now();
        let due = now + crate::desk::THROTTLE;
        let setting = Setting::EqPreamp;
        let before = setting.current(&app.model).unwrap();
        let id = *app
            .access
            .tree
            .targets
            .iter()
            .find(|(_, t)| {
                matches!(
                    t,
                    Target::Region {
                        hit: Hit::Slide(Setting::EqPreamp),
                        ..
                    }
                )
            })
            .unwrap()
            .0;
        app.access_request_at(Request::SetNumber(id, 2.0), now);
        let Cmd::Write(write) = writes.try_recv().unwrap() else {
            panic!("expected a range write")
        };
        setting.put(write.val, &mut app.model);
        ack(&mut app, setting, write.val, now);
        assert_eq!(app.access_wake(now), Some(due));
        assert_eq!(app.access_wake(due), None);
        assert_eq!(app.desk.dragging(), None);
        assert!(
            matches!(app.desk.undo(&app.model, due), Ok(Some(Cmd::Write(w))) if w.val == before)
        );
        app.access.range_release = Some((setting, due));
        app.access_output_left();
        assert_eq!(app.access_wake(now), None);
        assert!(app.access.dirty.get());
    }

    #[test]
    fn dropdown_dispatch_enters_the_list_and_restores_the_owner() {
        let (mut app, writes) = app_at(Page::Playback);
        let owner = a11y::id("playback/Signal path/Filters");
        app.access_request(Request::Expand(owner));
        let menu = app.fx.menu.as_ref().unwrap();
        assert!(menu.hover.is_some());
        let index = menu
            .items
            .iter()
            .position(|item| !item.checked && item.enabled)
            .unwrap();
        let expected = menu.items[index].id;
        record(&mut app);
        let option = *app
            .access
            .tree
            .targets
            .iter()
            .find(|(_, target)| **target == Target::Menu(index))
            .unwrap()
            .0;
        app.access_request(Request::Click(option));
        assert!(app.fx.menu.is_none());
        assert_eq!(app.focus, Some(Focus::Open(Setting::DacFilter)));
        assert!(
            matches!((expected, writes.try_recv()), (Hit::Set(s, v), Ok(Cmd::Write(w))) if w.setting == s && w.val == v)
        );
        record(&mut app);
        app.access_request(Request::Expand(owner));
        record(&mut app);
        app.access_request(Request::Collapse(owner));
        assert!(app.fx.menu.is_none());
    }

    #[test]
    fn settings_requests_use_the_form_and_restore_window_focus() {
        let (mut app, writes) = app_at(Page::Playback);
        let settings = *app
            .access
            .tree
            .targets
            .iter()
            .find(|(_, target)| {
                matches!(
                    target,
                    Target::Region {
                        hit: Hit::Settings,
                        ..
                    }
                )
            })
            .unwrap()
            .0;
        app.access_request(Request::Click(settings));
        record(&mut app);
        let tab = a11y::item_id(a11y::id("settings-pages"), 1);
        app.access_request(Request::Click(tab));
        assert_eq!(app.dialog.as_ref().unwrap().page(), 1);
        record(&mut app);
        app.access_request(Request::Click(a11y::id("playback/Signal path/Direct Mode")));
        assert!(
            writes.try_recv().is_err(),
            "the form hides the page's writable nodes"
        );
        app.access_request(Request::Click(a11y::id(&format!(
            "settings/{}",
            crate::dialog::READ
        ))));
        assert!(matches!(writes.try_recv(), Ok(Cmd::Read { user: true })));
        record(&mut app);
        let desktop = a11y::item_id(a11y::id("settings-pages"), 3);
        app.access_request(Request::Click(desktop));
        assert_eq!(app.dialog.as_ref().unwrap().page(), 3);
        for (index, enabled) in [(1, true), (0, false)] {
            record(&mut app);
            let choice = a11y::id(&format!(
                "settings/{}/{index}",
                crate::dialog::NOTIFICATIONS
            ));
            app.access_request(Request::Click(choice));
            assert_eq!(app.prefs.notifications, enabled);
        }
        record(&mut app);
        app.access_request(Request::Click(a11y::id("settings-close")));
        assert!(app.dialog.is_none());
        assert_eq!(app.focus, Some(Focus::Settings));
    }

    #[test]
    fn only_one_channel_announces_a_connection_change() {
        use crate::notices::{Notice, Observation};
        use crate::worker::{PRESENCE_SETTLE, Presence, PresenceSample};
        use mdshared_ui::a11y::accesskit::Live;

        for (hidden, minimized) in [(false, false), (true, false), (false, true)] {
            let (mut app, _) = app_at(Page::Playback);
            app.model.os = crate::os::Os::WINDOWS;
            app.prefs.notifications = true;
            app.hidden = hidden;
            app.minimized = minimized;
            let start = Instant::now();
            let sample = |app: &mut App, at, state| {
                app.observe_notices(
                    at,
                    Observation {
                        presence: Some(PresenceSample { state, at }),
                        ..Default::default()
                    },
                );
            };
            sample(&mut app, start, Presence::Listed);
            app.model.conn = Conn::Away("Disconnected".into());
            let step = PRESENCE_SETTLE / 4;
            for n in 1..=5 {
                sample(&mut app, start + step * n, Presence::Absent);
            }
            record(&mut app);
            let connection = a11y::id("window/connection");
            let (_, node) = app
                .access
                .tree
                .tree
                .full(a11y::id("mdmix"))
                .nodes
                .into_iter()
                .find(|(id, _)| *id == connection)
                .unwrap();
            assert_eq!(node.value(), Some("G6 not connected"));
            if hidden || minimized {
                assert_eq!(node.live(), Some(Live::Off));
                assert_eq!(app.notices_sent, [Notice::Connection(false)]);
            } else {
                assert_eq!(node.live(), Some(Live::Polite));
                assert!(app.notices_sent.is_empty());
            }
        }
    }

    #[test]
    fn a_timer_requests_paint_without_dirtying_accessibility() {
        let (app, _) = app_at(Page::Mixer);
        let now = Instant::now();
        let redraws = app.redraws.get();
        app.timer_redraw(StartCause::ResumeTimeReached {
            start: now,
            requested_resume: now,
        });
        assert_eq!(app.redraws.get(), redraws + 1);
        assert!(!app.access.dirty.get());
    }
    #[test]
    fn scroll_into_view_reveals_a_text_node_without_taking_focus() {
        let (mut app, writes) = app_at(Page::Mixer);
        record_height(&mut app, 400);
        assert!(app.max_scroll > 0.0);
        let id = *app
            .access
            .tree
            .targets
            .iter()
            .find(
                |(_, target)| matches!(target, Target::Reveal(rect) if rect.y >= app.view.bottom()),
            )
            .unwrap()
            .0;
        app.access_request(Request::ScrollIntoView(id));
        assert!(app.scroll.target() > 0.0);
        assert!(app.focus.is_none());
        assert!(writes.try_recv().is_err());
    }
}

#[cfg(test)]
#[test]
fn a_paused_reader_can_close_but_cannot_take_a_slider() {
    let (mut app, rx) = super::tests::test_app();
    app.access.active = true;
    app.model = crate::sample::Sample::Busy.model();
    app.page = Page::Playback;
    tests::record(&mut app);
    let slider = app
        .access
        .tree
        .targets
        .iter()
        .find_map(|(id, target)| {
            matches!(
                target,
                Target::Region {
                    hit: Hit::Slide(Setting::MasterVolume),
                    ..
                }
            )
            .then_some(*id)
        })
        .unwrap();
    let close = app
        .access
        .tree
        .targets
        .iter()
        .find_map(|(id, target)| {
            matches!(
                target,
                Target::Region {
                    hit: Hit::Close,
                    ..
                }
            )
            .then_some(*id)
        })
        .unwrap();
    app.updates.phase = crate::update::Phase::Preparing;
    assert!(!app.access_request(Request::Focus(slider)));
    assert!(app.focus.is_none());
    assert!(rx.try_recv().is_err());
    assert!(app.access_request(Request::Click(close)));
}
