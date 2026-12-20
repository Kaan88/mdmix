//! Linux: the window's drop shadow and rounded corners, through the toolkit's `mdshared_ui::shadow::Shadow`, wired
//! the way the toolkit's window host wires it under its feature `host-shadow` (`host/run.rs`, `host/margin.rs`) and
//! as its `docs/LINUX.md` "app-side checklist" asks:
//!
//! 1. `prepare_corners` on the attributes before `create_window` (transparent, and on Wayland the size grown by the
//!    margin, on a client route), `attach_corners` after it, then the minimum CONTENT size through
//!    `set_min_content_size`.
//! 2. With the client margin, the softbuffer surface carries premultiplied alpha and the content is written with
//!    alpha 0xFF ([`copy_content`]).
//! 3. The surface (what winit reports) and the content (what the app draws, `content_size`) are two sizes; the
//!    content is copied to `content_origin`.
//! 4. `update` on `Resized`, `ScaleFactorChanged` and `Focused`.
//! 5. `paint_frame` and `paint_corners` after the content copy.
//! 6. The pointer through `to_content`: negative or past the content on the resize band, which the edge hit test
//!    (`window::edge_at`, `x < EDGE`) already takes as an edge.
//!
//! The routes ([`mdshared_ui::shadow::decide`]): with the feature `client-margin` (this crate's `client-margin`,
//! on by default, with the patched winit and softbuffer of the workspace root) Wayland gets the client margin on every
//! compositor while the corners are rounded (KDE too, since the corners need an alpha channel), KWin's protocol on KDE
//! with square corners; X11 and Xwayland get nothing unless `MD_SHADOW=client` (an X11 window manager may not honour
//! the margin); no compositor, nothing. Without the feature: KWin's protocol on KDE Wayland, nothing elsewhere. While
//! maximized, fullscreen or tiled the margin is 0 (Wayland) or cleared (X11). `MD_SHADOW=client|kwin|none` forces a
//! route, `MDSHARED_NO_SHADOW=1` turns it off, `MDSHARED_SHADOW_LOG=1` logs the route taken.

use mdshared_ui::corners::Corners;
use mdshared_ui::shadow::{Mode, Shadow};
#[cfg(test)]
use mdshared_ui::shadow::{RouteKind, Session, decide};
use winit::dpi::LogicalSize;
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowAttributes};

/// The route the toolkit takes for this build on a session, as `attach` decides it.
#[cfg(test)]
pub(super) fn route(mode: Mode, session: Session, kwin: bool, corners: Corners) -> RouteKind {
    decide(
        mode,
        mdshared_ui::shadow::CLIENT_ROUTE_BUILT,
        session,
        kwin,
        corners != Corners::Square,
    )
}

/// The attributes for a window that may get a shadow with `corners`.
pub(super) fn prepare(
    attributes: WindowAttributes,
    corners: Corners,
    event_loop: &ActiveEventLoop,
) -> WindowAttributes {
    Shadow::prepare_corners(attributes, Mode::from_env(), corners, event_loop)
}

/// The shadow of the window just made with [`prepare`]'s attributes, `None` where there is no route (and then the
/// window is as before). Sets the minimum content size (`min`, logical px) by the route.
pub(super) fn attach(window: &Window, corners: Corners, min: (u32, u32)) -> Option<Shadow> {
    let shadow = Shadow::attach_corners(window, Mode::from_env(), corners);
    if let Some(s) = &shadow {
        s.set_min_content_size(window, LogicalSize::new(f64::from(min.0), f64::from(min.1)));
    }
    if std::env::var_os("MDSHARED_SHADOW_LOG").is_some() {
        crate::log::report(&format!(
            "window shadow: {}",
            shadow.as_ref().map_or("none", Shadow::kind)
        ));
    }
    shadow
}

/// The margin in force (device px), 0 without a shadow.
pub(super) fn margin(shadow: Option<&Shadow>) -> u32 {
    shadow.map_or(0, Shadow::margin)
}

/// The content's size in a surface of `surface` device px: the surface less the margin on every side. A side of 0
/// stays 0 (a minimised window), any other at least 1.
pub(super) fn content_size(m: u32, surface: (u32, u32)) -> (u32, u32) {
    let side = |s: u32| {
        if s == 0 {
            0
        } else {
            s.saturating_sub(m.saturating_mul(2)).max(1)
        }
    };
    (side(surface.0), side(surface.1))
}

/// A pointer position winit reports (surface device px) as content device px.
pub(super) fn to_content(m: u32, x: f64, y: f64) -> (f64, f64) {
    (x - f64::from(m), y - f64::from(m))
}

/// Copies the content bitmap (BGRA bytes, `cw` px a row) into the surface buffer (`0xAARRGGBB`, `sw` px a row) at
/// `(m, m)`, every pixel with alpha 0xFF when `opaque` (an ARGB surface would show a pixel the painter left at alpha 0
/// as a hole). Rows and columns past either buffer are cut off.
pub(super) fn copy_content(
    src: &[u8],
    cw: usize,
    dst: &mut [u32],
    sw: usize,
    m: usize,
    opaque: bool,
) {
    let src_rows = src.len() / (cw * 4).max(1);
    let dst_rows = dst.len() / sw.max(1);
    let w = cw.min(sw.saturating_sub(m));
    let h = src_rows.min(dst_rows.saturating_sub(m));
    let alpha = if opaque { 0xFF00_0000 } else { 0 };
    for y in 0..h {
        let from = &src[y * cw * 4..(y * cw + w) * 4];
        let at = (y + m) * sw + m;
        for (d, px) in dst[at..at + w].iter_mut().zip(from.as_chunks::<4>().0) {
            *d = u32::from_le_bytes(*px) | alpha;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdshared_ui::shadow::CLIENT_ROUTE_BUILT;

    /// The routes this build takes. With the client margin built (the default): Wayland gets it on every compositor
    /// while the corners are rounded, KDE keeps KWin's protocol for square corners; X11 and no display server get
    /// nothing unless the client route is forced. Without it: KWin's protocol on KDE Wayland, nothing elsewhere.
    #[test]
    fn the_routes_of_this_build() {
        let round = Corners::Round;
        assert_eq!(
            route(Mode::None, Session::Wayland, true, round),
            RouteKind::None
        );
        assert_eq!(
            route(Mode::Auto, Session::X11, false, round),
            RouteKind::None
        );
        assert_eq!(
            route(Mode::Auto, Session::Other, false, round),
            RouteKind::None
        );
        assert_eq!(
            route(Mode::Auto, Session::Wayland, true, Corners::Square),
            RouteKind::Kwin
        );
        if CLIENT_ROUTE_BUILT {
            assert_eq!(
                route(Mode::Auto, Session::Wayland, true, round),
                RouteKind::ClientWayland
            );
            assert_eq!(
                route(Mode::Auto, Session::Wayland, false, round),
                RouteKind::ClientWayland
            );
            assert_eq!(
                route(Mode::Client, Session::X11, false, round),
                RouteKind::ClientX11
            );
        } else {
            assert_eq!(
                route(Mode::Auto, Session::Wayland, true, round),
                RouteKind::Kwin
            );
            assert_eq!(
                route(Mode::Auto, Session::Wayland, false, round),
                RouteKind::None
            );
            assert_eq!(
                route(Mode::Client, Session::X11, false, round),
                RouteKind::None
            );
        }
    }

    #[test]
    fn the_content_is_the_surface_less_the_margin() {
        assert_eq!(content_size(0, (800, 600)), (800, 600));
        assert_eq!(content_size(36, (872, 672)), (800, 600));
        // minimised stays 0; a surface smaller than the margins keeps one px
        assert_eq!(content_size(36, (0, 0)), (0, 0));
        assert_eq!(content_size(36, (50, 50)), (1, 1));
        // the pointer moves back by the margin: negative on the resize band outside the content
        assert_eq!(to_content(36, 40.0, 30.0), (4.0, -6.0));
        assert_eq!(to_content(0, 40.0, 30.0), (40.0, 30.0));
    }

    #[test]
    fn the_content_is_copied_opaque_at_the_margin() {
        // 2x2 content: BGRA bytes, alpha 0 (as a painter may leave it)
        let src: Vec<u8> = [0x11u8, 0x22, 0x33, 0x00].repeat(4);
        let mut dst = vec![0u32; 6 * 6];
        copy_content(&src, 2, &mut dst, 6, 2, true);
        for y in 0..6 {
            for x in 0..6 {
                let want = if (2..4).contains(&x) && (2..4).contains(&y) {
                    0xFF33_2211
                } else {
                    0
                };
                assert_eq!(dst[y * 6 + x], want, "({x},{y})");
            }
        }
        // no margin, not opaque: the old copy, pixel for pixel
        let mut flat = vec![0u32; 4];
        copy_content(&src, 2, &mut flat, 2, 0, false);
        assert_eq!(flat, [0x0033_2211; 4]);
        // a surface smaller than content plus margin cuts it off without a panic
        let mut small = vec![0u32; 3 * 3];
        copy_content(&src, 2, &mut small, 3, 2, true);
        assert_eq!(small[2 * 3 + 2], 0xFF33_2211);
    }
}
