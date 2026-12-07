//! One frame of the window: the title row, the sidebar, the page, and the dialog over them.
//!
//! The frame is drawn whole every time, into the painter it is given, in logical px. The title row and the sidebar
//! are the chrome that a backdrop shows through: after each is drawn it is marked for [`mdshared_ui::frost`], and
//! the areas come back in [`FrameOut`].
//!
//! What moves is asked of the animator in [`Fx`] while it is drawn (see `doc/gui-plan.md`, "Motion"). A frame drawn
//! with [`Fx::still`] has nothing in flight and is the picture at rest.

use mdshared_ui::anim::{Id, fluent, pop};
use mdshared_ui::chrome::{self, TITLE_H, WinButton};
use mdshared_ui::frost;
use mdshared_ui::gfx::{Face, Painter, Rect, mix};
use mdshared_ui::glyph;
use mdshared_ui::overlay::{Bubble, TOAST_H};
use mdshared_ui::scroll;
use mdshared_ui::settings::pages::Form;
use mdshared_ui::tooltip::Over;
use std::time::Instant;

use crate::facts::{self, DASH};
use crate::fx::Fx;
use crate::icons;
use crate::intent::{Setting, Val};
use crate::kit::{self, Bind, Env, Focus, Hit, Hits, Tone, Why, chrome_pal};
use crate::levels::Meters;
use crate::model::{Conn, Model, Page};
use crate::pages;
use crate::prefs::Prefs;

pub const SIDE_W: f32 = 236.0;
pub(crate) const PAD: f32 = 20.0;
const NAV_H: f32 = 34.0;
/// The button back to the Signal chain on a page opened from one of its stages.
pub const BACK_LABEL: &str = "Signal chain";

/// The part of the window a flyout may use: everything under the title row. A menu and the colour picker are placed
/// in it, so neither leaves the window at any edge.
pub fn popup_area(size: (f32, f32)) -> Rect {
    Rect::new(0.0, TITLE_H, size.0.max(0.0), (size.1 - TITLE_H).max(0.0))
}

/// The gap between two toasts of the stack.
const TOAST_GAP: f32 = 8.0;

/// The tip over the read-only control at (`x`, `y`) in `hits`: the control's rectangle, which names it to the
/// toolkit's tooltip (a neighbour's tip takes over at once) and places the bubble, and the reason's words.
pub fn tip_over(hits: &Hits, x: f32, y: f32) -> Option<Over<Rect>> {
    match hits.at_rect(x, y) {
        Some((Hit::Inert(why), r)) => Some(Over {
            key: r,
            text: why.text().to_string(),
            anchor: r,
        }),
        Some(_) => hits.tip_at(x, y).map(|(r, text)| Over {
            key: r,
            text: text.to_string(),
            anchor: r,
        }),
        None => None,
    }
}

/// What a frame is drawn from.
pub struct FrameIn<'a> {
    pub model: &'a Model,
    pub prefs: &'a Prefs,
    /// The endpoint whose gear is open (its Windows settings shown under its row).
    pub gear: Option<u8>,
    pub pal: mdshared_ui::theme::Palette,
    pub page: Page,
    /// Logical window size.
    pub size: (f32, f32),
    pub scroll: f32,
    pub maximized: bool,
    pub hover: Option<Hit>,
    /// Where the pointer is, for the tip over a control that is read only.
    pub pointer: Option<(f32, f32)>,
    /// The frame's time, for the tooltip's delay and its next wake.
    pub now: Instant,
    pub pressed: Option<Hit>,
    /// The slider in hand.
    pub dragging: Option<Setting>,
    /// What the keyboard has: a slider or a button.
    pub focus: Option<Focus>,
    /// The page was opened from a stage of the Signal chain: its header has the "Signal chain" button back.
    pub back: bool,
    /// Draw the window's own caption buttons (not in `--shot` of a bare page? always true today).
    pub frosted: bool,
    /// The live playback meter's channels, or no source at all: the Mixer's strips draw a level, or [`levels::NO_METER`].
    pub meters: &'a Meters,
}

/// What a frame learned while it was drawn.
pub struct FrameOut {
    pub hits: Hits,
    /// Chrome regions, logical px: where a backdrop shows through.
    pub chrome: Vec<Rect>,
    /// The most the page can scroll.
    pub max_scroll: f32,
    /// The page's viewport, for the wheel.
    pub view: Rect,
}

pub fn draw_frame(
    p: &mut Painter,
    input: &FrameIn,
    dialog: Option<&mut Form>,
    fx: &mut Fx,
) -> FrameOut {
    let (w, h) = input.size;
    let dialog_is_none = dialog.is_none();
    let pal = input.pal;
    let Fx {
        anim,
        page,
        toasts,
        leaving,
        tip,
        tip_last,
        menu,
        pick,
    } = fx;
    let mut env = Env::new(pal, input.model, input.hover, input.pressed, anim);
    env.dragging = input.dragging;
    env.focus = input.focus;
    env.pointer = input.pointer;
    p.fill(Rect::new(0.0, 0.0, w, h), pal.page);

    let title = Rect::new(0.0, 0.0, w, TITLE_H);
    let main = Rect::new(
        SIDE_W,
        TITLE_H,
        (w - SIDE_W).max(0.0),
        (h - TITLE_H).max(0.0),
    );
    let (view, max_scroll) = draw_main(p, &mut env, input, main);
    // A page switch blends the old page into the area of the page, over what it drew and under everything else.
    page.apply(env.anim, p, view);

    let side = Rect::new(0.0, TITLE_H, SIDE_W, (h - TITLE_H).max(0.0));
    draw_sidebar(p, &mut env, input, side);
    // The empty title row drags the window. It goes in after the page, which is clipped to its own view anyway, and
    // before the title's own buttons, which are on top of it.
    env.hits.add(Hit::Drag, title);
    if input.frosted {
        frost::mark(p.bmp, p.dev_rect(side));
    }
    draw_title(p, &mut env, input, title);
    if input.frosted {
        frost::mark(p.bmp, p.dev_rect(title));
    }

    // The dialog: it comes in over the window and goes out the same way, as one picture. (The toolkit's form draws
    // its own dimming, so the whole window's worth fades and nothing rises: a shifted dimming would leave a strip.)
    // Inside it, the form's own motion: switches and chosen segments slide, its hover fills fade.
    let shown = dialog.is_some();
    if shown {
        *leaving = None;
    }
    if let Some(form) = dialog.or(leaving.as_mut()) {
        let t = env
            .anim
            .presence("dialog", shown, fluent::ENTER, fluent::EXIT);
        let window = Rect::new(0.0, 0.0, w, h);
        let anim = &mut *env.anim;
        pop(p, window, t, (0.0, 0.0), |p| {
            form.draw_animated(p, &pal, window, false, anim, "settings")
        });
        if !shown && t <= 0.0 {
            *leaving = None;
        }
    }
    // A dropdown's choices, over the page and the chrome.
    if let Some(m) = menu.as_mut().filter(|_| dialog_is_none) {
        m.draw_in(p, &pal, popup_area((w, h)));
    }
    // The colour picker and its card: over the page and the chrome, under the dialog and the toast. It is anchored to
    // the Colour row the page has just recorded, and placed inside the window every frame, so a resize or a scroll
    // under it moves it along.
    let picking = pick.is_some() && dialog_is_none && leaving.is_none();
    if let Some(pk) = pick.as_mut().filter(|_| picking) {
        if let Some(anchor) = env.hits.rect_of(Hit::Open(Setting::Colour)) {
            pk.set_anchor(anchor);
        }
        let card = pk.place(popup_area((w, h)));
        let t = env
            .anim
            .presence("colour-picker", true, fluent::ENTER, fluent::FADE);
        if t > 0.0 {
            pk.draw(p, &pal, t);
            // Nothing under the card is there to be hit while it is open.
            env.hits.add(Hit::Blocked, card);
        }
    }
    // A device control that writes nothing says why, under the pointer. The toolkit's tooltip holds the wait (counted
    // from the pointer coming to rest) and what shows; the tip fades in and out.
    let tips_allowed = dialog_is_none && leaving.is_none() && menu.is_none() && pick.is_none();
    let over = input
        .pointer
        .filter(|_| tips_allowed)
        .and_then(|(x, y)| tip_over(&env.hits, x, y));
    let at = input
        .pointer
        .unwrap_or((f32::NEG_INFINITY, f32::NEG_INFINITY));
    tip.hover_at(input.now, over, at);
    tip.tick(input.now);
    let showing = tip.shown().map(|o| (o.anchor, o.text.clone()));
    let is_showing = showing.is_some();
    if let Some((anchor, text)) = &showing {
        *tip_last = Some((*anchor, text.clone()));
    }
    let t = env
        .anim
        .presence("tip", is_showing, fluent::ENTER, fluent::FADE);
    if t > 0.0 {
        if let Some((anchor, text)) = &tip_last {
            Bubble::tip(p, text, *anchor, w, h).draw_presence(p, &pal, t);
        }
    } else {
        *tip_last = None;
    }
    // The toasts, newest at the bottom: a stack, each leaving on its own timer, the ones above it lifting into the
    // room it leaves. It is on top of everything, the dialog too.
    for s in toasts.frame(env.anim, "toasts", |_| TOAST_H, TOAST_GAP) {
        let mut b = Bubble::toast(p, &s.item.text, main);
        b.rect.y -= s.lift;
        b.draw_presence(p, &pal, s.t);
    }
    FrameOut {
        hits: env.hits,
        chrome: vec![title, side],
        max_scroll,
        view,
    }
}

// ---- title row ---------------------------------------------------------------------------------

fn draw_title(p: &mut Painter, env: &mut Env, input: &FrameIn, r: Rect) {
    let pal = chrome_pal(&env.pal, input.frosted);
    p.fill(r, pal.title);
    // The mark: a ring with a dot.
    p.rbox(Rect::new(14.0, 12.0, 16.0, 16.0), 8.0, pal.accent);
    p.rbox(Rect::new(16.5, 14.5, 11.0, 11.0), 5.5, pal.title);
    p.rbox(Rect::new(19.0, 17.0, 6.0, 6.0), 3.0, pal.muted);
    let mut x = 40.0;
    x += p.text(
        Face::Semibold,
        12.5,
        x,
        r.cy(),
        "SoundBlaster X G6",
        pal.text,
        260.0,
    );
    let fw = input
        .model
        .status
        .firmware
        .as_deref()
        .filter(|_| input.model.have_status);
    if let Some(fw) = fw
        && r.w > 620.0
    {
        x += 10.0;
        x += p.text(
            Face::Ui,
            12.0,
            x,
            r.cy(),
            &format!("firmware {fw}"),
            pal.muted,
            240.0,
        );
    }
    if matches!(input.model.conn, Conn::Away(_)) {
        x += 10.0;
        kit::badge(p, &pal, x, r.cy(), "Not connected", Tone::Warn);
    }

    // Caption buttons from the right: close, maximise, minimise.
    for (n, kind, hit) in [
        (0, WinButton::Close, Hit::Close),
        (1, WinButton::Max, Hit::Max),
        (2, WinButton::Min, Hit::Min),
    ] {
        let b = chrome::win_button_rect(r.right(), n);
        caption_button(p, env, &pal, kind, b, hit, input.maximized);
        env.hits.add(hit, b);
    }
    // The settings button, left of them.
    let b = Rect::new(r.right() - 3.0 * chrome::WIN_BTN_W - 38.0, 5.0, 32.0, 30.0);
    let hot = env.fade(("hover", Hit::Settings), env.is_hover(Hit::Settings));
    let pressed = env.is_pressed(Hit::Settings) && env.is_hover(Hit::Settings);
    if let Some(fill) = chrome::button_fill(&pal, true, pressed, false, false) {
        fill_fade(p, b, 6.0, fill, hot);
    }
    p.icon(icons::SLIDERS, 15.0, b.cx(), b.cy(), pal.text);
    env.hits.add(Hit::Settings, b);
}

/// A rounded box at `alpha` of its colour; at 1 it is the plain box and at 0 nothing.
fn fill_fade(p: &mut Painter, r: Rect, radius: f32, c: mdshared_ui::gfx::Rgb, alpha: f32) {
    if alpha >= 1.0 {
        p.rbox(r, radius, c);
    } else if alpha > 0.0 {
        p.rbox_a(r, radius, c, alpha);
    }
}

/// One of the window's caption buttons, as `chrome::draw_win_button` draws it but with the hover fading in and out
/// (83 ms). The close button's red and its white glyph fade together.
fn caption_button(
    p: &mut Painter,
    env: &mut Env,
    pal: &mdshared_ui::theme::Palette,
    kind: WinButton,
    b: Rect,
    hit: Hit,
    maximized: bool,
) {
    let g = match kind {
        WinButton::Close => glyph::WIN_CLOSE,
        WinButton::Max if maximized => glyph::WIN_RESTORE,
        WinButton::Max => glyph::WIN_MAX,
        WinButton::Min => glyph::WIN_MIN,
    };
    let hot = env.fade(("hover", hit), env.is_hover(hit));
    let pressed = env.is_pressed(hit) && env.is_hover(hit);
    let mut ink = pal.text;
    if hot > 0.0 {
        let fill = match kind {
            WinButton::Close if pressed => mix(pal.danger, [0, 0, 0], 0.15),
            WinButton::Close => pal.danger,
            _ if pressed => pal.press,
            _ => pal.hover,
        };
        if hot >= 1.0 {
            p.fill(b, fill);
        } else {
            p.fill_a(b, fill, hot);
        }
        if kind == WinButton::Close {
            ink = mix(pal.text, [255, 255, 255], hot);
        }
    }
    p.icon(g, 10.0, b.cx(), b.cy(), ink);
}

// ---- sidebar -----------------------------------------------------------------------------------

fn draw_sidebar(p: &mut Painter, env: &mut Env, input: &FrameIn, r: Rect) {
    let live = env.pal;
    // Over a backdrop the chrome's secondary text is the full text colour, as in the mockup.
    let pal = chrome_pal(&live, input.frosted);
    let m = input.model;
    p.fill(r, live.pane);
    let px = p.px().max(1.0);
    p.fill(Rect::new(r.right() - px, r.y, px, r.h), live.line);
    let x = r.x + 14.0;
    let inner = r.w - 28.0 - px;
    let mut y = r.y + 14.0;

    // Name and state: a lamp, the name at 14 px and what the G6 is doing under it.
    let (dot, sub, sub_color) = match &m.conn {
        Conn::Connected => ([0x3f, 0xb9, 0x50], "USB DAC and amp", pal.muted),
        Conn::Reading => (pal.faint, "Reading the G6…", pal.muted),
        Conn::Cached => (pal.accent, "Reading the G6…", pal.muted),
        Conn::Away(_) => (pal.warn, "Not connected", pal.warn),
    };
    kit::led(p, x + 4.0, y + 18.0, dot);
    p.text(
        Face::Semibold,
        14.0,
        x + 18.0,
        y + 9.0,
        "SoundBlaster X G6",
        pal.text,
        inner - 18.0,
    );
    p.text(
        Face::Ui,
        12.0,
        x + 18.0,
        y + 27.0,
        sub,
        sub_color,
        inner - 18.0,
    );
    y += 36.0 + 10.0;

    // Output: two equal halves, the one in use in the accent. A click on the other switches (--set-output).
    let out_r = Rect::new(x, y, inner, kit::SEG_H);
    let bind = Bind::Live(Setting::Output);
    let out_hits: Vec<Hit> = (0..facts::OUTPUTS.len())
        .map(|k| kit::seg_hit(env, bind, k))
        .collect();
    let hovered = env.seg_hover(&out_hits, out_r);
    let rects = kit::draw_seg_with(
        p,
        &live,
        Some((&mut *env.anim, Id::new("side-output"))),
        out_r,
        &facts::OUTPUTS,
        facts::output_index(&m.status),
        hovered,
        kit::SegKind {
            small: false,
            fill: true,
        },
    );
    for (hit, rc) in out_hits.into_iter().zip(rects) {
        env.hits.add(hit, rc);
    }
    y += kit::SEG_H + 10.0;

    // Master volume: it is Core Audio's, so it is a dash until Windows gives it.
    let master = m.mixer.as_ref().map(|v| v.master);
    let muted = master.and_then(|s| s.muted) == Some(true);
    p.icon(
        if muted { icons::MUTED } else { icons::SPEAKER },
        15.0,
        x + 14.0,
        y + 14.0,
        pal.text,
    );
    // The icon is the mute: a click asks for the other state, as the mockup's speaker button does.
    let mute_bind = match master.and_then(|s| s.muted) {
        Some(_) => Bind::Live(Setting::MasterMute),
        None => Bind::Off(Why::NoEndpoint),
    };
    let mute_hit = match (env.gate(mute_bind), master.and_then(|s| s.muted)) {
        (Err(why), _) => Hit::Inert(why),
        (Ok(_), Some(m)) => Hit::Set(Setting::MasterMute, Val::On(!m)),
        (Ok(_), None) => Hit::Inert(Why::NotRead),
    };
    env.hits.add(mute_hit, Rect::new(x + 2.0, y, 26.0, 28.0));
    let vol = master.and_then(|s| s.volume);
    let reading = vol.map_or(DASH.to_string(), |v| v.to_string());
    let val_w = 40.0;
    let track = Rect::new(x + 30.0, y, inner - 30.0 - val_w, 28.0);
    let frac = vol.map(|v| {
        env.anim
            .value("side-volume", f32::from(v) / 100.0, fluent::MOVE)
    });
    let bind = if vol.is_some() {
        Bind::Live(Setting::MasterVolume)
    } else {
        Bind::Off(Why::NoEndpoint)
    };
    env.focus_ring(p, bind, track, live.pane);
    kit::slider(p, &live, track, frac, false, live.pane);
    let hit = match (env.gate(bind), frac) {
        (Ok(s), Some(_)) => Hit::Slide(s),
        (Ok(_), None) => Hit::Inert(Why::NotRead),
        (Err(why), _) => Hit::Inert(why),
    };
    env.hits.add(hit, Rect::new(x, y, inner, 28.0));
    p.text_right(
        Face::Ui,
        kit::SIZE_VALUE,
        x + inner,
        y + 14.0,
        &reading,
        pal.muted,
    );
    y += 28.0 + 10.0;

    // The pages: 34 high, 2 apart, the current one on the `on` fill with the accent mark. The mark and its fill slide
    // from the page that was current to the one that is (167 ms), kept relative to the list so a sidebar that
    // reflows (the speaker caption wrapping) does not set them sliding; hover fades in and out (83 ms).
    y += 6.0;
    let list_top = y;
    let mut rows = Vec::new();
    for page in Page::ALL {
        if page == Page::Chain {
            y += 4.0;
            p.fill(Rect::new(r.x + 8.0, y, r.w - 16.0 - px, px), live.line);
            y += 5.0;
        }
        rows.push((page, Rect::new(r.x + 6.0, y, r.w - 12.0 - px, NAV_H)));
        y += NAV_H + 2.0;
    }
    for &(page, row) in &rows {
        let hit = Hit::Nav(page);
        let selected = page == input.page;
        let hot = env.fade(("nav-hover", page), env.is_hover(hit) && !selected);
        let fill = if env.is_pressed(hit) {
            live.press
        } else {
            live.hover
        };
        fill_fade(p, row, 5.0, fill, hot);
    }
    if let Some(&(_, row)) = rows.iter().find(|(pg, _)| *pg == input.page) {
        let rel = Rect::new(row.x - r.x, row.y - list_top, row.w, row.h);
        let at = env.anim.value("nav-selected", rel, fluent::MOVE);
        let at = Rect::new(r.x + at.x, list_top + at.y, at.w, at.h);
        p.rbox(at, 5.0, live.on);
        p.rbox(
            Rect::new(at.x, at.y + 7.0, 3.0, at.h - 14.0),
            1.5,
            live.accent,
        );
    }
    for (page, row) in rows {
        let hit = Hit::Nav(page);
        let lit = env.fade(("nav-ink", page), page == input.page);
        p.icon(
            page.icon(),
            15.0,
            row.x + 24.0,
            row.cy(),
            mix(pal.muted, live.accent, lit),
        );
        p.text(
            Face::Ui,
            13.0,
            row.x + 42.0,
            row.cy(),
            page.title(),
            mix(pal.muted, pal.text, lit),
            row.w - 52.0,
        );
        env.hits.add(hit, row);
    }
}

// ---- the page ----------------------------------------------------------------------------------

/// Draws the connection banner and the page. Returns the viewport and how far the page can scroll.
fn draw_main(p: &mut Painter, env: &mut Env, input: &FrameIn, main: Rect) -> (Rect, f32) {
    let pal = env.pal;
    let mut top = main.y;
    // The banner doesn't scroll: it is the first thing seen when the G6 is away.
    match &input.model.conn {
        Conn::Connected => {}
        // The last known values are on screen and inert: a small "Reading…" badge in the page head says why, and
        // there is no banner to dismiss.
        Conn::Cached => {}
        Conn::Reading => {
            let r = Rect::new(main.x + PAD, top + 12.0, main.w - 2.0 * PAD, 36.0);
            p.rbox(r, 6.0, mix(pal.popup, pal.text, 0.05));
            p.icon(glyph::INFO, 15.0, r.x + 20.0, r.cy(), pal.accent);
            p.text(
                Face::Ui,
                12.5,
                r.x + 40.0,
                r.cy(),
                "Reading the G6…",
                pal.text,
                r.w - 56.0,
            );
            top = r.bottom() + 4.0;
        }
        Conn::Away(why) => {
            let r = Rect::new(main.x + PAD, top + 12.0, main.w - 2.0 * PAD, 36.0);
            p.shadow(r, 6.0, pal.dark);
            p.rbox(r, 6.0, pal.warn_bg);
            p.icon(glyph::WARN, 15.0, r.x + 20.0, r.cy(), pal.warn);
            let bw = kit::button_w(p, "Retry");
            let b = Rect::new(r.right() - bw - 8.0, r.cy() - 12.0, bw, 24.0);
            let text = format!("G6 not connected. {why} These are the last settings read from it.");
            let shown = if input.model.have_status {
                text
            } else {
                format!("G6 not connected. {why}")
            };
            p.text(
                Face::Ui,
                12.5,
                r.x + 40.0,
                r.cy(),
                &shown,
                pal.warn,
                b.x - r.x - 52.0,
            );
            env.button(p, &pal, b, "Retry", Hit::Retry);
            env.hits.add(Hit::Retry, b);
            top = r.bottom() + 4.0;
        }
    }
    let view = Rect::new(main.x, top, main.w, (main.bottom() - top).max(0.0));
    let old = p.clip(view);
    let hits_from = env.hits.len();
    let x = view.x + PAD;
    let w = (view.w - 2.0 * PAD).max(100.0);
    let mut y = view.y + 18.0 - input.scroll;

    // Header: the title, what the page is for beside it on the same line when it fits, and the badges at the right
    // (the mockup's `.phead`: h2 17 px, the description 11.5 px, 12 px apart).
    let page = input.page;
    let cy = y + 2.0 + 11.5;
    // Opened from a chain stage: the way back is first on the line, and the title moves right of it.
    let back_w = if input.back {
        let bw = (p.measure(Face::Ui, 12.5, BACK_LABEL) + 12.0 + 16.0 + 10.0).ceil();
        let b = Rect::new(x, cy - 13.0, bw, 26.0);
        env.button_ring(p, Hit::Back, b, 5.0, pal.page);
        env.button(p, &pal, b, "", Hit::Back);
        p.icon(glyph::BACK, 14.0, b.x + 15.0, b.cy(), pal.text);
        p.text(
            Face::Ui,
            12.5,
            b.x + 28.0,
            b.cy(),
            BACK_LABEL,
            pal.text,
            bw - 30.0,
        );
        env.hits.add_focusable(Hit::Back, b);
        bw + 12.0
    } else {
        0.0
    };
    let x_title = x + back_w;
    let tw = p.measure(Face::Semibold, kit::SIZE_H2, page.title()) + back_w;
    p.text(
        Face::Semibold,
        kit::SIZE_H2,
        x_title,
        cy,
        page.title(),
        pal.text,
        (w - back_w).max(0.0),
    );
    let tags = pages::tags(page, input.model);
    let tags_w: f32 = tags
        .iter()
        .map(|(t, _)| kit::badge_w(p, t) + 6.0)
        .sum::<f32>()
        - 6.0;
    let mut tag_x = x + w - tags_w;
    for (text, tone) in &tags {
        tag_x += kit::badge(p, &pal, tag_x, cy, text, *tone) + 6.0;
    }
    let about = page.about();
    let aw = p.measure(Face::Ui, kit::SIZE_SMALL, about);
    let room = w - tw - 12.0 - tags_w - 12.0;
    if aw <= room {
        p.text(
            Face::Ui,
            kit::SIZE_SMALL,
            x + tw + 12.0,
            cy + 1.5,
            about,
            pal.muted,
            room,
        );
        y += 2.0 + 23.0 + 12.0;
    } else {
        // Too long for the line: it goes under the title, wrapped.
        let lines = kit::wrap(p, Face::Ui, kit::SIZE_SMALL, about, w);
        for (i, l) in lines.iter().enumerate() {
            p.text(
                Face::Ui,
                kit::SIZE_SMALL,
                x,
                y + 2.0 + 23.0 + 6.0 + 15.0 * i as f32,
                l,
                pal.muted,
                w,
            );
        }
        y += 2.0 + 23.0 + 6.0 + 15.0 * lines.len() as f32 + 10.0;
    }

    for n in pages::notices(page, input.model) {
        let r = Rect::new(x, y, w, 36.0);
        let (fill, ink, g) = if n.warn {
            (pal.warn_bg, pal.warn, glyph::WARN)
        } else {
            (mix(pal.popup, pal.text, 0.05), pal.text, glyph::INFO)
        };
        p.rbox(r, 6.0, fill);
        p.icon(g, 15.0, r.x + 20.0, r.cy(), ink);
        p.text(Face::Ui, 12.5, r.x + 40.0, r.cy(), &n.text, ink, r.w - 56.0);
        y += 48.0;
    }

    let start = y;
    env.begin_scope(page);
    let used = if page == Page::Chain {
        crate::chain::draw_chain(p, env, Rect::new(x, y, w, 0.0))
    } else {
        let cards = pages::cards(
            page,
            input.model,
            input.prefs,
            input.meters,
            input.now,
            input.gear,
        );
        kit::flow(p, env, Rect::new(x, y, w, 0.0), &cards)
    };
    let content = (start + used + 24.0) - (view.y - input.scroll);
    let max_scroll = (content - view.h).max(0.0);
    p.restore(old);
    // What scrolled out of the view can't be hit: not the page's controls, and not over the banner or the title row.
    env.hits.clip_from(hits_from, view);
    if let Some((track, thumb)) =
        scroll::scrollbar(view, content, view.h, input.scroll.min(max_scroll))
    {
        scroll::draw_scrollbar(p, &pal, track, thumb, false);
    }
    (view, max_scroll)
}

#[cfg(test)]
#[path = "frame_tests.rs"]
mod tests;
