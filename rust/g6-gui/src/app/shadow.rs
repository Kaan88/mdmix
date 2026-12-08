//! Linux: the window's drop shadow, through the toolkit's `mdshared_ui::shadow::Shadow`, wired the way the
//! toolkit's window host wires it under its feature `host-shadow` (`host/run.rs`): `prepare_corners` on the
//! attributes before `create_window`, `attach_corners` after it, `update` on `Resized`, `ScaleFactorChanged` and
//! `Focused`, and a redraw when it says the look changed.
//!
//! This build has the stock winit and softbuffer, so the toolkit's client-drawn margin (feature `client-margin`,
//! which needs the owner's patched forks of both) is not built, and the routes are:
//!
//! - **Wayland on KDE**: KWin's shadow protocol. KWin draws eight tiles outside the window; the window stays opaque
//!   with square corners, its size, pointer and buffer unchanged (the margin is 0).
//! - **Wayland elsewhere (GNOME, sway), X11 and Xwayland, no compositor**: no shadow, the window exactly as before.
//!   (The toolkit takes no shadow on X11 by design: a tiled X11 window would draw it over its neighbour.)
//!
//! `MD_SHADOW=none` or `MDSHARED_NO_SHADOW=1` turn it off; `MDSHARED_SHADOW_LOG=1` logs the route taken.

use mdshared_ui::corners::Corners;
use mdshared_ui::shadow::{Mode, Shadow};
#[cfg(test)]
use mdshared_ui::shadow::{RouteKind, Session, decide};
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowAttributes};

/// The corners asked of the shadow. Square: rounding needs the client margin (an alpha channel), which this build
/// doesn't have; with it a rounded request would only change the route on KDE to one that isn't built.
const CORNERS: Corners = Corners::Square;

/// The route the toolkit takes for this build (client margin not built) on a session, as `attach` decides it.
#[cfg(test)]
pub(super) fn route(mode: Mode, session: Session, kwin: bool) -> RouteKind {
    decide(
        mode,
        mdshared_ui::shadow::CLIENT_ROUTE_BUILT,
        session,
        kwin,
        CORNERS != Corners::Square,
    )
}

/// The attributes for a window that may get a shadow (unchanged on the routes this build has).
pub(super) fn prepare(
    attributes: WindowAttributes,
    event_loop: &ActiveEventLoop,
) -> WindowAttributes {
    Shadow::prepare_corners(attributes, Mode::from_env(), CORNERS, event_loop)
}

/// The shadow of the window just made, `None` where there is no route (and then nothing changes).
pub(super) fn attach(window: &Window) -> Option<Shadow> {
    let shadow = Shadow::attach_corners(window, Mode::from_env(), CORNERS);
    if std::env::var_os("MDSHARED_SHADOW_LOG").is_some() {
        crate::log::report(&format!(
            "window shadow: {}",
            shadow.as_ref().map_or("none", Shadow::kind)
        ));
    }
    // This build has no client margin: the window's surface is its content, so sizes and the pointer need no
    // mapping. A margin here would mean a route was built that the drawing doesn't handle.
    debug_assert!(shadow.as_ref().is_none_or(|s| s.margin() == 0));
    shadow
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The routes this build takes: KWin's on KDE Wayland, nothing on other compositors, X11 or without a display
    /// server, and nothing when turned off.
    #[test]
    fn kwin_on_kde_wayland_and_nothing_elsewhere() {
        const { assert!(!mdshared_ui::shadow::CLIENT_ROUTE_BUILT) };
        assert_eq!(route(Mode::Auto, Session::Wayland, true), RouteKind::Kwin);
        assert_eq!(route(Mode::Auto, Session::Wayland, false), RouteKind::None);
        assert_eq!(route(Mode::Auto, Session::X11, false), RouteKind::None);
        assert_eq!(route(Mode::Auto, Session::Other, false), RouteKind::None);
        assert_eq!(route(Mode::None, Session::Wayland, true), RouteKind::None);
        // a forced client route can't be taken without the margin built
        assert_eq!(route(Mode::Client, Session::X11, false), RouteKind::None);
        assert_eq!(route(Mode::Client, Session::Wayland, true), RouteKind::None);
    }
}
