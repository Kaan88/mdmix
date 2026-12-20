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
        let (setting, due) = self.access.range_release?;
        if now < due {
            return Some(due);
        }
        self.access.range_release = None;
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
        None
    }

    pub(super) fn update_access(&mut self, shown: &Model) {
        if !self.access.active {
            return;
        }
        if let Some(menu) = &self.fx.menu
            && !access::menu_available(&self.hits, menu)
        {
            self.fx.menu = None;
            self.menu_down = false;
            self.focus_back();
            self.redraw();
        }
        let update = self.access.tree.build(&access::Frame {
            hits: &self.hits,
            model: shown,
            page: self.page,
            scale: self.scale,
            maximized: self.maximized,
            focus: self
                .focus
                .or_else(|| self.place.as_ref().filter(|_| self.lost).map(|p| p.focus)),
            lost: self.lost,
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
                return self.access_region(hit, focus, expanded, request);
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
                        Request::Other(r) if r.action == Action::Increment => Some(current + 1.0),
                        Request::Other(r) if r.action == Action::Decrement => Some(current - 1.0),
                        _ => None,
                    }),
                };
                if let Some(value) = value {
                    self.write_colour(value, Phase::Drag);
                    self.access.range_release =
                        Some((Setting::Colour, Instant::now() + crate::desk::THROTTLE));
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
                self.intent(setting, value, Phase::Drag);
                self.access.range_release = Some((setting, Instant::now() + crate::desk::THROTTLE));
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
        let stage = self.from_stage;
        let close = self.activate_hit(hit);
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

    fn record(app: &mut App) {
        let mut bmp = Bitmap::new(1100, 720);
        let mut gfx = Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let shown = app.desk.shown(&app.model);
        let input = FrameIn {
            gear: None,
            model: &shown,
            pal: app.pal(),
            page: app.page,
            size: (1100.0, 720.0),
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
        let out =
            crate::frame::draw_frame_with_hits(&mut p, &input, None, &mut app.fx, recording_hits());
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
            matches!(writes.try_recv(), Ok(Cmd::Write(w)) if w.setting == Setting::MasterVolume && w.val == Val::Int(31))
        );

        app.model.conn = Conn::Away("Disconnected".into());
        record(&mut app);
        app.access_request(Request::Click(direct));
        app.access_request(Request::SetNumber(level, 32.0));
        assert!(writes.try_recv().is_err());
    }
}
