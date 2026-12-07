//! The notification-area icon and the one-instance hand-over: starting the icon, showing and hiding the window
//! from it, and what its menu asks for.

use super::*;

impl App {
    /// Puts the icon in the notification area (once). Its clicks come back as [`UserEvent::Tray`].
    pub(super) fn start_tray(&mut self) {
        if self.tray.is_some() {
            return;
        }
        let Some(proxy) = self.jobs.clone() else {
            return;
        };
        self.tray = g6_osaudio::desktop::Tray::start(TRAY_ICON, "SoundBlaster X G6", move |e| {
            let _ = proxy.send_event(UserEvent::Tray(e));
        });
        self.publish_window();
        if self.tray.is_none() {
            crate::log::report("the notification-area icon could not be made");
            // Nothing to bring a hidden window back with: show it.
            if self.start_hidden {
                self.show_window();
            }
        }
    }

    /// Tells a second start which window to reach: the icon's hidden one while it is on (its procedure takes the
    /// hand-over and shows this window, even from the tray), else this window, which the second start brings forward.
    pub(super) fn publish_window(&self) {
        #[cfg(windows)]
        if let Some(g) = &self.instance {
            let h = self
                .tray
                .as_ref()
                .map(|t| t.hwnd())
                .or_else(|| self.window.as_ref().and_then(|w| hwnd(w)))
                .unwrap_or(0);
            g.publish_window(h);
        }
    }

    /// Shows the window (from the tray), in front.
    pub(super) fn show_window(&mut self) {
        self.start_hidden = false;
        if let Some(w) = &self.window {
            w.set_visible(true);
            w.set_minimized(false);
            w.focus_window();
        }
        self.redraw();
    }

    /// Closing: with the icon on, the window only hides; otherwise the app ends.
    pub(super) fn close_or_hide(&mut self, event_loop: &ActiveEventLoop) {
        if self.prefs.close_hides(self.tray.is_some()) {
            self.prefs.save();
            if let Some(w) = &self.window {
                w.set_visible(false);
            }
        } else {
            self.quit(event_loop);
        }
    }

    pub(super) fn tray_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        e: g6_osaudio::desktop::TrayEvent,
    ) {
        use g6_osaudio::desktop::TrayEvent as T;
        match e {
            T::Toggle => {
                let shown = self.window.as_ref().and_then(|w| w.is_visible()) == Some(true);
                if shown && !self.start_hidden {
                    if let Some(w) = &self.window {
                        w.set_visible(false);
                    }
                } else {
                    self.show_window();
                }
            }
            T::Open => self.show_window(),
            T::Output(i) => self.intent(Setting::Output, Val::Int(i64::from(i)), Phase::Click),
            T::Quit => self.quit(event_loop),
        }
    }
}
