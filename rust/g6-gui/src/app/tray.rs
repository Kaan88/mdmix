//! The notification-area icon and the one-instance hand-over: starting the icon, showing and hiding the window
//! from it, and what its menu asks for.
//!
//! On Windows the icon is `g6_osaudio::desktop::Tray`. On macOS it is the toolkit's menu-bar item
//! (`mdshared_ui::tray`) with a one-colour template image, and on Linux the toolkit's StatusNotifierItem
//! (`mdshared_ui::tray`, KDE Plasma, and GNOME with the AppIndicator extension) in colour; their clicks and menu come
//! back as the same [`TrayEvent`](g6_osaudio::desktop::TrayEvent)s ([`menu_bar::event`]), so what they do is the
//! same. A desktop without a StatusNotifierItem host answers an error: there is then no icon, and the window never
//! hides ([`App::without_icon`]).
//!
//! Linux on Wayland: winit can't hide a window there (its `set_visible` does nothing), so hiding lets the window go
//! and showing makes it again ([`UserEvent::Reshow`]).

use super::*;

/// The icon the window hides into: the notification-area icon of g6-osaudio on Windows, the toolkit's tray (the
/// menu-bar item on macOS, the StatusNotifierItem on Linux) elsewhere.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) type TrayIcon = g6_osaudio::desktop::Tray;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) type TrayIcon = mdshared_ui::tray::Tray;

/// The menu-bar item's parts that need no AppKit: its menu, what its clicks ask for, and its picture. Tested on every
/// system; used on macOS, and (the menu and the clicks) on Linux's tray.
#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
pub(super) mod menu_bar {
    use g6_osaudio::desktop::TrayEvent;
    use mdshared_text::image::{self, Image, Limits};
    use mdshared_ui::menu::Item;
    use mdshared_ui::tray::Event;

    const SPEAKERS: u32 = 1;
    const HEADPHONES: u32 = 2;
    const OPEN: u32 = 3;
    const QUIT: u32 = 4;

    /// The name the item's place in the menu bar is kept under.
    pub const ID: &str = "mdmix-g6-gui";

    /// The template glyph at 18 and 36 px (one and two pixels a point): the tray artwork's shape, of which the
    /// system reads only the alpha. Made from `assets/mdmix-tray-1024.png` with
    /// `sips -z 18 18` and `sips -z 36 36`.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    const GLYPH_18: &[u8] = include_bytes!("../../assets/macos/menu-bar-18.png");
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    const GLYPH_36: &[u8] = include_bytes!("../../assets/macos/menu-bar-36.png");

    /// The menu, as the Windows icon's: the two outputs, then Open and Quit.
    pub fn items() -> Vec<Item<u32>> {
        vec![
            Item::new(SPEAKERS, "Speakers"),
            Item::new(HEADPHONES, "Headphones"),
            Item::new(OPEN, "Open").sep(),
            Item::new(QUIT, "Quit"),
        ]
    }

    /// What a click on the item or a choice in its menu asks the window to do: a click shows or hides the window,
    /// as the Windows icon's left click does. A middle click does nothing.
    pub fn event(e: Event) -> Option<TrayEvent> {
        match e {
            Event::Clicked => Some(TrayEvent::Toggle),
            Event::MiddleClicked => None,
            Event::Chosen(SPEAKERS) => Some(TrayEvent::Output(0)),
            Event::Chosen(HEADPHONES) => Some(TrayEvent::Output(1)),
            Event::Chosen(OPEN) => Some(TrayEvent::Open),
            Event::Chosen(QUIT) => Some(TrayEvent::Quit),
            Event::Chosen(_) => None,
        }
    }

    /// The glyph's pictures, smallest first; empty if they don't decode (they are the build's own, so only a broken
    /// build).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn glyphs() -> Vec<Image> {
        [GLYPH_18, GLYPH_36]
            .into_iter()
            .filter_map(|png| image::decode(png, Limits::new(64, 64 * 64)).ok())
            .collect()
    }
}

/// Linux: the tray icon, in colour (from `assets/mdmix-tray-1024.png`, 64 px).
#[cfg(target_os = "linux")]
const LINUX_TRAY_PNG: &[u8] = include_bytes!("../../assets/linux/tray-64.png");

/// Whether the window is a Wayland one (winit can't hide it).
#[cfg(target_os = "linux")]
pub(super) fn on_wayland(w: &Window) -> bool {
    matches!(
        w.window_handle().map(|h| h.as_raw()),
        Ok(RawWindowHandle::Wayland(_))
    )
}

/// Whether a window must be made again to come to the front: a Wayland one on screen somewhere without the focus.
#[cfg(target_os = "linux")]
fn remade_to_show(wayland: bool, drawn: bool, focused: bool) -> bool {
    wayland && drawn && !focused
}

/// Whether a click on the icon hides the window, rather than shows it: one that is shown, and in front where the
/// system lets the app know that only by the focus.
fn click_hides(shown: bool, asks_focus: bool, focused: bool) -> bool {
    shown && (focused || !asks_focus)
}

/// How long a hidden start waits for Explorer to take the icon before it shows the window.
const TRAY_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// Whether `exe` runs from an app bundle (`<name>.app/Contents/MacOS/<exe>`). Only a bundle is sent the Dock's reopen,
/// so on macOS the window hides into the menu bar only then: a copy started by its path keeps its window, whatever
/// the prefs say, since a menu-bar item crowded out of the bar would leave it no way back.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))] // called on macOS only; tested everywhere
pub(super) fn in_app_bundle(exe: &std::path::Path) -> bool {
    let named = |p: Option<&std::path::Path>, name: &str| {
        p.and_then(std::path::Path::file_name)
            .is_some_and(|n| n == name)
    };
    let macos = exe.parent();
    let contents = macos.and_then(std::path::Path::parent);
    let app = contents.and_then(std::path::Path::parent);
    named(macos, "MacOS")
        && named(contents, "Contents")
        && app
            .and_then(std::path::Path::extension)
            .is_some_and(|e| e.eq_ignore_ascii_case("app"))
}

/// At the end of the grace period: a window still hidden by `--tray` shows when the icon isn't in the tray, so it
/// can't be left with nothing to bring it back.
pub(super) fn grace_shows(start_hidden: bool, icon_shown: bool) -> bool {
    start_hidden && !icon_shown
}

impl App {
    /// Whether the icon is in the notification area now: the window may only hide into it then.
    pub(super) fn icon_shown(&self) -> bool {
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            self.tray.as_ref().is_some_and(TrayIcon::icon_shown)
        }
        #[cfg(target_os = "linux")]
        {
            self.tray.as_ref().is_some_and(TrayIcon::is_shown)
        }
        #[cfg(target_os = "macos")]
        {
            self.may_hide() && self.tray.as_ref().is_some_and(TrayIcon::is_shown)
        }
    }

    /// Whether the window may hide at all (close to, minimise to, start hidden): on macOS only from an app bundle
    /// ([`in_app_bundle`]), whose Dock icon brings it back even when the menu bar has no room for the item.
    pub(super) fn may_hide(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.bundled
        }
        #[cfg(not(target_os = "macos"))]
        {
            true
        }
    }

    /// Hides the window into the icon. macOS: a full-screen window leaves full screen first (a hidden one would
    /// leave an empty Space behind).
    pub(super) fn hide_window(&mut self) {
        self.leave_keys();
        // Wayland: winit's `set_visible` does nothing, so the window is let go, and made again to show it.
        #[cfg(target_os = "linux")]
        if self.window.as_ref().is_some_and(|w| on_wayland(w)) {
            self.let_window_go();
            self.hidden = true;
            self.sync_meter();
            return;
        }
        if let Some(w) = &self.window {
            #[cfg(target_os = "macos")]
            if w.fullscreen().is_some() {
                w.set_fullscreen(None);
            }
            w.set_visible(false);
        }
        // Hidden, the meter stops polling (unless the Music effect follows the level).
        self.hidden = true;
        self.sync_meter();
    }

    /// [`App::icon_shown`] after asking the system again (Windows: Explorer may have taken the icon late).
    fn icon_rechecked(&self) -> bool {
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            self.tray.as_ref().is_some_and(TrayIcon::recheck)
        }
        #[cfg(target_os = "linux")]
        {
            self.icon_shown()
        }
        #[cfg(target_os = "macos")]
        {
            self.icon_shown()
        }
    }

    /// Makes the icon: Windows' in the notification area, which reports its own events.
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn make_tray(
        proxy: winit::event_loop::EventLoopProxy<UserEvent>,
        asked: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) -> Option<TrayIcon> {
        g6_osaudio::desktop::Tray::start(TRAY_ICON, crate::APP_NAME, move |e| {
            if e == g6_osaudio::desktop::TrayEvent::HandOver {
                asked.fetch_add(1, SeqCst);
            }
            let _ = proxy.send_event(UserEvent::Tray(e));
        })
    }

    /// Makes the menu-bar item (on the main thread: the loop is running), with its template glyph and menu. Its
    /// clicks wake the loop with [`UserEvent::MenuBar`], which takes them from the item.
    #[cfg(target_os = "macos")]
    fn make_tray(proxy: winit::event_loop::EventLoopProxy<UserEvent>) -> Option<TrayIcon> {
        use mdshared_ui::tray::{Identity, Tray};
        let glyphs = menu_bar::glyphs();
        let largest = glyphs.last()?;
        let made = Tray::new(
            &Identity {
                name: crate::APP_NAME,
                id: menu_bar::ID,
            },
            largest,
            move || {
                let _ = proxy.send_event(UserEvent::MenuBar);
            },
        );
        let mut tray = match made {
            Ok(t) => t,
            Err(e) => {
                crate::log::report(&format!("the menu-bar item could not be made: {e}"));
                return None;
            }
        };
        if let Err(e) = tray.set_template_icon(&glyphs) {
            crate::log::append(&format!("the menu-bar glyph stays in colour: {e}"));
        }
        if let Err(e) = tray.set_menu(&menu_bar::items()) {
            crate::log::append(&format!("the menu-bar item has no menu: {e}"));
        }
        Some(tray)
    }

    /// Linux: the StatusNotifierItem (`mdshared_ui::tray`), in colour, with the Windows icon's menu. Its clicks wake
    /// the loop with [`UserEvent::MenuBar`], and so does the desktop taking the icon or losing it. Made without
    /// waiting for the desktop: at sign-in its shell may come later, and the toolkit then puts the icon up when it
    /// does ([`TrayIcon::is_shown`] says whether it is; without it the window never hides).
    #[cfg(target_os = "linux")]
    fn make_tray(proxy: winit::event_loop::EventLoopProxy<UserEvent>) -> Option<TrayIcon> {
        use mdshared_text::image::{self, Limits};
        use mdshared_ui::tray::{Identity, Tray};
        let icon = image::decode(LINUX_TRAY_PNG, Limits::new(256, 256 * 256)).ok()?;
        let made = Tray::new_background(
            &Identity {
                name: crate::APP_NAME,
                id: menu_bar::ID,
            },
            &icon,
            move || {
                let _ = proxy.send_event(UserEvent::MenuBar);
            },
        );
        let mut tray = match made {
            Ok(t) => t,
            Err(e) => {
                crate::log::append(&format!("no tray icon: {e}"));
                return None;
            }
        };
        let _ = tray.set_tooltip(crate::APP_NAME);
        if let Err(e) = tray.set_menu(&menu_bar::items()) {
            crate::log::append(&format!("the tray icon has no menu: {e}"));
        }
        Some(tray)
    }

    /// Linux on Wayland: lets the window go (with its surface and shadow) to hide it; [`UserEvent::Reshow`] makes
    /// it again. The backdrop is asked for again on the new window.
    #[cfg(target_os = "linux")]
    pub(super) fn let_window_go(&mut self) {
        self.focus_lost();
        // The window is made again from the prefs: its size, place and maximized state go there first.
        self.remember_geometry();
        // The pointer was over this window; the new one starts without one.
        self.pointer = None;
        self.surface = None;
        self.shadow = None;
        self.window = None;
        self.drawn_once = false;
        // winit says nothing more of a window that is gone, not that it lost the focus either.
        self.focused = false;
        self.minimized = false;
        self.occluded = false;
        self.frost = Frost::default();
        self.let_go = true;
    }

    /// The menu-bar item asked for something: what it asks is done as the Windows icon's events are.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(super) fn menu_bar_events(&mut self, event_loop: &ActiveEventLoop) {
        let events = self.tray.as_ref().map(TrayIcon::events).unwrap_or_default();
        for e in events.into_iter().filter_map(menu_bar::event) {
            self.tray_event(event_loop, e);
        }
        #[cfg(target_os = "linux")]
        if let Some(presence) = self.tray.as_ref().map(TrayIcon::presence) {
            self.icon_seen(
                presence,
                self.hidden || self.start_hidden,
                std::time::Instant::now(),
            );
        }
    }

    /// Linux: what the desktop says of the icon a window may be hidden in. Each loss has the whole [`TRAY_GRACE`], also
    /// one soon after another.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))] // called on Linux only; tested everywhere
    pub(super) fn icon_seen(
        &mut self,
        presence: mdshared_ui::tray::Presence,
        hidden: bool,
        now: std::time::Instant,
    ) {
        use mdshared_ui::tray::Presence;
        match presence {
            Presence::Shown => self.grace_until = None,
            Presence::Hidden if hidden => self.start_grace(now),
            Presence::Hidden | Presence::Unknown => {}
        }
    }

    /// Gives the icon [`TRAY_GRACE`] from now to be there, if it isn't given it already; a window still hidden without
    /// it then shows ([`App::grace_over`]).
    pub(super) fn start_grace(&mut self, now: std::time::Instant) {
        let until = *self.grace_until.get_or_insert(now + TRAY_GRACE);
        self.wake_for_grace(until.saturating_duration_since(now));
    }

    /// Has [`UserEvent::TrayGrace`] come after `wait`, unless one is on its way: that one looks at the time left.
    fn wake_for_grace(&mut self, wait: std::time::Duration) {
        if std::mem::replace(&mut self.tray_grace, true) {
            return;
        }
        let Some(proxy) = self.jobs.clone() else {
            return;
        };
        std::thread::spawn(move || {
            std::thread::sleep(wait);
            let _ = proxy.send_event(UserEvent::TrayGrace);
        });
    }

    /// [`UserEvent::TrayGrace`] came: whether the window is to show. Not while the icon has time left (it was lost
    /// again after the wake was set): then another wake is set for that.
    pub(super) fn grace_over(
        &mut self,
        now: std::time::Instant,
        hidden: bool,
        icon_shown: bool,
    ) -> bool {
        self.tray_grace = false;
        let Some(until) = self.grace_until else {
            return false;
        };
        if now < until && !icon_shown {
            self.wake_for_grace(until.saturating_duration_since(now));
            return false;
        }
        self.grace_until = None;
        grace_shows(hidden, icon_shown)
    }

    /// Puts the icon in the notification area (once). Its clicks come back as [`UserEvent::Tray`].
    pub(super) fn start_tray(&mut self) {
        if self.tray.is_some() {
            return;
        }
        let Some(proxy) = self.jobs.clone() else {
            return;
        };
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            self.tray = Self::make_tray(proxy, self.asked.clone());
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            self.tray = Self::make_tray(proxy);
        }
        self.publish_window();
        if self.tray.is_some() && self.start_hidden {
            self.start_grace(std::time::Instant::now());
        }
        if self.tray.is_none() {
            crate::log::report(crate::os::Os::says(
                "the notification-area icon could not be made",
                "the menu-bar item could not be made",
                "no notification-area icon on this system",
            ));
            self.without_icon();
        }
    }

    /// The icon could not be made (Linux has none in this app yet): nothing could bring a hidden window back, so a
    /// window kept hidden by `--tray` is shown. Closing and minimising never hide it either, as long as
    /// [`App::icon_shown`] is false (`Prefs::close_hides`, `Prefs::minimize_hides`).
    pub(super) fn without_icon(&mut self) {
        if self.start_hidden {
            self.show_window();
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

    /// Shows the window (from the tray, or for a second start), in front.
    pub(super) fn show_window(&mut self) {
        self.silence_notices();
        #[cfg(target_os = "linux")]
        {
            // Wayland lets a window neither come forward nor out of its minimised state by itself: one that is behind
            // others, minimised or on another desktop is made again, with its page, scroll and size.
            let wayland = self.window.as_ref().is_some_and(|w| on_wayland(w));
            if remade_to_show(wayland, self.drawn_once, self.focused) {
                self.let_window_go();
            }
            // One let go is made again first, on the loop.
            if self.window.is_none()
                && self.let_go
                && let Some(p) = &self.jobs
            {
                let _ = p.send_event(UserEvent::Reshow);
                return;
            }
        }
        self.window_shown();
    }

    /// [`App::show_window`] for a window that is there.
    pub(super) fn window_shown(&mut self) {
        self.start_hidden = false;
        self.hidden = false;
        // A token not spent on a window made for it is not for a later one.
        #[cfg(target_os = "linux")]
        {
            self.activation = None;
        }
        if let Some(w) = &self.window {
            // macOS: out of the Dock before it is shown and focused; a focus the system doesn't give at once is asked
            // again when the window is back (`App::refocus`).
            #[cfg(target_os = "macos")]
            {
                w.set_minimized(false);
                w.set_visible(true);
                w.focus_window();
                self.want_focus = true;
            }
            #[cfg(not(target_os = "macos"))]
            {
                w.set_visible(true);
                w.set_minimized(false);
                w.focus_window();
            }
        }
        self.sync_meter();
        self.redraw();
    }

    /// macOS: a window shown from the menu bar that didn't get the focus yet asks for it again (after its restore
    /// from the Dock, say). Called on its Resized and Occluded events; its Focused event ends the asking.
    #[cfg(target_os = "macos")]
    pub(super) fn refocus(&mut self) {
        if !self.want_focus {
            return;
        }
        if self.focused {
            self.want_focus = false;
        } else if let Some(w) = &self.window
            && w.is_visible() == Some(true)
            && w.is_minimized() != Some(true)
        {
            w.focus_window();
        }
    }

    /// Follows the window's minimised state; a fresh minimise hides the window into the icon when the prefs say so
    /// (minimise to tray or menu bar): it leaves the taskbar or the Dock, and the icon brings it back.
    pub(super) fn check_minimized(&mut self) {
        let Some(w) = self.window.clone() else {
            return;
        };
        let was = self.minimized;
        self.minimized = w.is_minimized() == Some(true);
        if was && !self.minimized {
            self.silence_notices();
        }
        if self.minimized && !was && self.prefs.minimize_hides(self.icon_shown()) {
            self.prefs.save();
            self.hide_window();
        }
    }

    /// Closing: with the icon on, the window only hides; otherwise the app ends.
    pub(super) fn close_or_hide(&mut self, event_loop: &ActiveEventLoop) {
        // A flag that missed Explorer taking the icon late is asked again before closing quits.
        let shown = self.icon_shown() || (self.prefs.close_to_tray && self.icon_rechecked());
        if self.prefs.close_hides(shown) {
            self.prefs.save();
            self.hide_window();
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
                // Wayland doesn't say whether a window is visible: one that was drawn is.
                let visible = self.window.as_ref().map(|w| w.is_visible());
                let shown = visible.is_some_and(|v| v.unwrap_or(self.drawn_once));
                // macOS and Wayland: a click hides only the window in front and focused; one behind others comes
                // forward.
                let asks_focus = cfg!(target_os = "macos") || visible == Some(None);
                if click_hides(shown && !self.start_hidden, asks_focus, self.focused) {
                    self.hide_window();
                } else {
                    self.show_window();
                }
            }
            T::Open => self.show_window(),
            T::HandOver => {
                self.answered += 1;
                self.show_window();
            }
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

    /// Wayland: only a window that is on screen without the focus is made again to come forward.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_wayland_window_behind_others_is_made_again() {
        use super::remade_to_show;
        assert!(remade_to_show(true, true, false));
        assert!(!remade_to_show(true, true, true), "it is in front");
        assert!(!remade_to_show(true, false, false), "it is being made");
        assert!(!remade_to_show(false, true, false), "X11 can raise it");
    }

    /// A click hides a window that is shown; where only the focus tells (macOS, Wayland), only one in front.
    #[test]
    fn a_click_on_the_icon_hides_the_window_in_front() {
        use super::click_hides;
        assert!(click_hides(true, false, false), "Windows, X11");
        assert!(click_hides(true, true, true));
        assert!(!click_hides(true, true, false), "behind others");
        assert!(!click_hides(false, false, true), "hidden");
    }
}

#[cfg(test)]
mod bundle_tests {
    use super::in_app_bundle;
    use std::path::Path;

    #[test]
    fn only_an_exe_in_an_app_bundle_counts() {
        assert!(in_app_bundle(Path::new(
            "/Applications/mdmix.app/Contents/MacOS/mdmix"
        )));
        assert!(in_app_bundle(Path::new(
            "/Users/k/x/Mdmix.APP/Contents/MacOS/g6"
        )));
        for p in [
            "/Users/k/mdmix/rust/target/debug/g6-gui",
            "/Applications/mdmix.app/Contents/Resources/mdmix",
            "/Applications/mdmix/Contents/MacOS/mdmix",
            "/Contents/MacOS/mdmix",
            "mdmix",
            "",
        ] {
            assert!(!in_app_bundle(Path::new(p)), "{p}");
        }
    }
}

#[cfg(test)]
mod menu_bar_tests {
    use super::menu_bar::{event, glyphs, items};
    use g6_osaudio::desktop::TrayEvent;
    use mdshared_ui::tray::Event;

    /// The menu-bar item's menu is the Windows icon's, and each of its items asks for what the Windows one does.
    #[test]
    fn the_menu_bar_menu_is_the_tray_menu() {
        let menu = items();
        let labels: Vec<&str> = menu.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, ["Speakers", "Headphones", "Open", "Quit"]);
        assert!(menu[2].separator_before);
        let asked: Vec<_> = menu.iter().map(|i| event(Event::Chosen(i.id))).collect();
        assert_eq!(
            asked,
            [
                Some(TrayEvent::Output(0)),
                Some(TrayEvent::Output(1)),
                Some(TrayEvent::Open),
                Some(TrayEvent::Quit)
            ]
        );
        assert_eq!(event(Event::Clicked), Some(TrayEvent::Toggle));
        assert_eq!(event(Event::MiddleClicked), None);
        assert_eq!(event(Event::Chosen(99)), None);
    }

    /// The template glyph decodes at both sizes, has a shape, and leaves its edge clear.
    #[test]
    fn the_menu_bar_glyph_is_18_and_36_px_with_a_shape() {
        let g = glyphs();
        assert_eq!(
            g.iter().map(|i| (i.width, i.height)).collect::<Vec<_>>(),
            [(18, 18), (36, 36)]
        );
        for i in &g {
            let alpha: Vec<u8> = i.rgba.chunks(4).map(|p| p[3]).collect();
            assert!(alpha.iter().filter(|&&a| a > 128).count() > (i.width * i.height / 8) as usize);
            let w = i.width as usize;
            assert!((0..w).all(|x| alpha[x] == 0), "the top row is clear");
        }
    }
}
