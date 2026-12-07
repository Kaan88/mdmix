//! The notification-area icon and the one-instance hand-over: starting the icon, showing and hiding the window
//! from it, and what its menu asks for.

use super::*;

/// How long a hidden start waits for Explorer to take the icon before it shows the window.
const TRAY_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// At the end of the grace period: a window still hidden by `--tray` shows when the icon isn't in the tray, so it
/// can't be left with nothing to bring it back.
pub(super) fn grace_shows(start_hidden: bool, icon_shown: bool) -> bool {
    start_hidden && !icon_shown
}

impl App {
    /// Whether the icon is in the notification area now: the window may only hide into it then.
    pub(super) fn icon_shown(&self) -> bool {
        self.tray
            .as_ref()
            .is_some_and(g6_osaudio::desktop::Tray::icon_shown)
    }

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
        if self.tray.is_some() && self.start_hidden {
            let proxy = self.jobs.clone();
            std::thread::spawn(move || {
                std::thread::sleep(TRAY_GRACE);
                if let Some(p) = proxy {
                    let _ = p.send_event(UserEvent::TrayGrace);
                }
            });
        }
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
        // A flag that missed Explorer taking the icon late is asked again before closing quits.
        let shown = self.icon_shown()
            || (self.prefs.close_to_tray
                && self
                    .tray
                    .as_ref()
                    .is_some_and(g6_osaudio::desktop::Tray::recheck));
        if self.prefs.close_hides(shown) {
            self.prefs.save();
            if let Some(w) = &self.window {
                w.set_visible(false);
            }
        } else {
            if self.prefs.close_to_tray && self.prefs.tray {
                crate::log::append(&format!(
                    "closing quits: the notification-area icon is not shown (icon thread {})",
                    if self.tray.is_some() {
                        "running"
                    } else {
                        "not running"
                    }
                ));
            }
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
            // the window may hide into it from now on
            T::IconShown => crate::log::append("the notification-area icon is shown"),
            T::IconRefused { add, modify } => crate::log::append(&format!(
                "Explorer refused the notification-area icon (NIM_ADD error {add}, NIM_MODIFY error {modify}); retrying"
            )),
        }
    }
}

#[cfg(test)]
mod grace_tests {
    use super::grace_shows;

    #[test]
    fn a_hidden_start_without_the_icon_shows_the_window() {
        assert!(grace_shows(true, false));
        assert!(!grace_shows(true, true));
        assert!(!grace_shows(false, false));
    }
}
