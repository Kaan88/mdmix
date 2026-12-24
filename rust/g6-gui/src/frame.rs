//! One frame of the window: the title row, the sidebar, the page, and the dialog over them.
//!
//! The frame is drawn whole every time, into the painter it is given, in logical px. The title row and the sidebar
//! are the chrome that a backdrop shows through: after each is drawn it is marked for [`mdshared_ui::frost`], and
//! the areas come back in [`FrameOut`].
//!
//! What moves is asked of the animator in [`Fx`] while it is drawn (see `doc/gui-plan.md`, "Motion"). A frame drawn
//! with [`Fx::still`] has nothing in flight and is the picture at rest.

use mdshared_ui::anim::{fluent, pop};
use mdshared_ui::chrome::{self, TITLE_H, WinButton};
use mdshared_ui::controls::button::Kind;
use mdshared_ui::frost;
use mdshared_ui::gfx::{Face, Painter, Rect, mix};
use mdshared_ui::glyph;
use mdshared_ui::infobar::{self, InfoBar, Severity};
use mdshared_ui::layout::{Align, Flex, Item as Cell};
use mdshared_ui::overlay::{Bubble, TOAST_H};
use mdshared_ui::scroll;
use mdshared_ui::settings::pages::Form;
use mdshared_ui::tooltip::Over;
use std::time::Instant;

use crate::access::Kind as AccessKind;
use crate::facts::{self, DASH};
use crate::fx::Fx;
use crate::intent::Setting;
use crate::kit::widgets;
use crate::kit::{self, Bind, Env, Focus, Hit, Hits, SliderKind, Tone, Why, Zone, chrome_pal};
use crate::levels::Meters;
use crate::model::{Conn, Model, Page};
use crate::pages;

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

/// The widest a tip's text runs before it wraps.
const TIP_MAX_W: f32 = 340.0;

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
    pub update: Option<&'a InfoBar>,
    pub model: &'a Model,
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
    /// What the keyboard has, while its ring shows.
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
    pub menu_closed: bool,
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
    draw(p, input, dialog, fx, Hits::default(), false)
}

/// The live window can opt into recording semantics during the same layout pass.
pub(crate) fn draw_frame_with_hits(
    p: &mut Painter,
    input: &FrameIn,
    dialog: Option<&mut Form>,
    fx: &mut Fx,
    hits: Hits,
) -> FrameOut {
    draw(p, input, dialog, fx, hits, true)
}

fn draw(
    p: &mut Painter,
    input: &FrameIn,
    dialog: Option<&mut Form>,
    fx: &mut Fx,
    hits: Hits,
    validate_menu: bool,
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
        bar,
    } = fx;
    let mut env = Env::new(pal, input.model, input.hover, input.pressed, anim);
    env.hits = hits;
    env.dragging = input.dragging;
    env.focus = input.focus;
    env.pointer = input.pointer;
    p.fill(Rect::new(0.0, 0.0, w, h), pal.page);

    let title = Rect::new(0.0, 0.0, w, TITLE_H);
    let body_y = input.update.map_or(TITLE_H, |bar| {
        env.hits.zone = Zone::Banner;
        crate::update::view::draw(p, &mut env, bar, w, TITLE_H)
    });
    let main = Rect::new(SIDE_W, body_y, (w - SIDE_W).max(0.0), (h - body_y).max(0.0));
    env.hits.access_section(crate::access::Section::Page, main);
    let (view, max_scroll) = draw_main(p, &mut env, input, main, bar.active().0);
    // A page switch blends the old page into the area of the page, over what it drew and under everything else.
    page.apply(env.anim, p, view);

    let side = Rect::new(0.0, body_y, SIDE_W, (h - body_y).max(0.0));
    env.hits
        .access_section(crate::access::Section::Sidebar, side);
    env.hits.zone = Zone::Sidebar;
    draw_sidebar(p, &mut env, input, side);
    env.hits
        .access_section(crate::access::Section::Title, title);
    // The empty title row drags the window. It goes in after the page, which is clipped to its own view anyway, and
    // before the title's own buttons, which are on top of it.
    env.hits.zone = Zone::Title;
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
        // The first animation frame can skip drawing the form. It already owns input,
        // so give its accessibility nodes the same hit geometry before serving them.
        if shown && t <= 0.0 && env.hits.access.is_some() {
            form.layout(p, window);
        }
        let anim = &mut *env.anim;
        pop(p, window, t, (0.0, 0.0), |p| {
            form.draw_animated(p, &pal, window, false, anim, "settings");
            crate::dialog::paint_facts(p, &pal, form);
        });
        if !shown && t <= 0.0 {
            *leaving = None;
        }
    }
    // The current frame knows whether the list's owner still accepts input, even when scrolled away.
    let menu_closed = validate_menu
        && menu.as_ref().is_some_and(|m| {
            !matches!(m.items.first().map(|item| item.id), Some(Hit::Set(s, _))
            if env.hits.focused(Focus::Open(s)).is_some())
        });
    if menu_closed {
        *menu = None;
    }
    // A dropdown's choices, over the page and the chrome.
    if let Some(m) = menu.as_mut().filter(|_| dialog_is_none) {
        let pal = crate::fx::list_pal(&pal, m);
        // What moves under an open frosted list (a scroll or a page switch that runs out, the dialog fading away, a
        // slider gliding to what was read) is blurred anew while it does. The animator says whether the last frame
        // left something on its way, so the frame it arrives on counts too, and at rest nothing is blurred again.
        if env.anim.animating() {
            m.under_changed();
        }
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
            // Several lines when the text is long: a row's help is a sentence or two.
            Bubble::tip_wrapped(p, text, *anchor, w, h, TIP_MAX_W).draw_presence(p, &pal, t);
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
        menu_closed,
        chrome: vec![title, side],
        max_scroll,
        view,
    }
}

// ---- title row ---------------------------------------------------------------------------------

fn draw_title(p: &mut Painter, env: &mut Env, input: &FrameIn, r: Rect) {
    let pal = chrome_pal(&env.pal, input.frosted);
    p.fill(r, pal.title);
    let own = input.model.os.own_caption_buttons;
    let mut x = if own {
        // The mark: a ring with a dot.
        p.rbox(Rect::new(14.0, 12.0, 16.0, 16.0), 8.0, pal.accent);
        p.rbox(Rect::new(16.5, 14.5, 11.0, 11.0), 5.5, pal.title);
        p.rbox(Rect::new(19.0, 17.0, 6.0, 6.0), 3.0, pal.muted);
        40.0
    } else {
        // The system's three buttons are at the row's left: the name starts after them, where the toolkit starts a
        // tab strip on a Mac, without the mark.
        chrome::TABS_LEFT
    };
    x += p.text(
        Face::Semibold,
        12.5,
        x,
        r.cy(),
        crate::APP_NAME,
        pal.text,
        260.0,
    );
    if matches!(input.model.conn, Conn::Away(_)) {
        x += 10.0;
        widgets::badge(p, &pal, x, r.cy(), "Not connected", Tone::Warn);
    }

    // Caption buttons from the right: close, maximise, minimise (where the window draws its own).
    let buttons = if own {
        [
            (0, WinButton::Close, Hit::Close),
            (1, WinButton::Max, Hit::Max),
            (2, WinButton::Min, Hit::Min),
        ]
        .as_slice()
    } else {
        &[]
    };
    for &(n, kind, hit) in buttons {
        let b = chrome::win_button_rect(r.right(), n);
        chrome::draw_win_button_animated(
            p,
            &pal,
            env.anim,
            ("caption", hit),
            kind,
            b,
            input.maximized,
            env.is_hover(hit),
            env.is_pressed(hit),
        );
        env.hits.add(hit, b);
    }
    // The settings button, left of them, or at the right edge.
    let right = if own {
        r.right() - 3.0 * chrome::WIN_BTN_W - 6.0
    } else {
        r.right() - 8.0
    };
    let b = Rect::new(right - 32.0, 5.0, 32.0, 30.0);
    widgets::icon_button(p, env, &pal, b, glyph::SLIDERS, false, Hit::Settings);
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
    widgets::led(p, x + 4.0, y + 18.0, dot);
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
    env.hits
        .access_text(Rect::new(x + 18.0, y + 17.0, inner - 18.0, 20.0), || {
            sub.into()
        });
    y += 36.0 + 10.0;

    // The sidebar's widgets are named apart from the page's, so nothing the page draws (a gear opening, another
    // page) renames them or hands them a page widget's motion.
    env.begin_scope("sidebar");
    // Output: the toolkit's selector, the one in use in the accent. A click on the other switches (--set-output).
    let out_r = Rect::new(x, y, inner, kit::SEG_H);
    let bind = Bind::Live(Setting::Output);
    let out_hits: Vec<Hit> = (0..facts::OUTPUTS.len())
        .map(|k| kit::seg_hit(env, bind, k))
        .collect();
    let rects = widgets::segmented(
        p,
        env,
        &live,
        out_r,
        &facts::OUTPUTS,
        facts::output_index(&m.status),
        &out_hits,
    );
    env.hits.add_choice(&out_hits, &rects, out_r);
    env.hits.describe_segments(facts::OUTPUTS.len(), |k| {
        (
            format!("Output: {}", facts::OUTPUTS[k]),
            AccessKind::Choice(facts::output_index(&m.status) == Some(k)),
        )
    });
    y += kit::SEG_H + 10.0;

    // Master volume: the mute as an icon button, the slider, the reading. It is Core Audio's, so it is a dash
    // until Windows gives it.
    let master = m.mixer.as_ref().map(|v| v.master);
    let muted = master.and_then(|s| s.muted);
    let vol = master.and_then(|s| s.volume);
    let reading = vol.map_or(DASH.to_string(), |v| v.to_string());
    let cells = Flex::row().align(Align::Center).layout(
        Rect::new(x, y, inner, kit::CTL_H),
        &[
            Cell::fixed(kit::LEAD_W).cross(kit::ICON_BTN),
            Cell::flex(1.0),
            Cell::fixed(widgets::reading_w(p, &reading) + 4.0),
        ],
    );
    let mute_bind = match muted {
        Some(_) => Bind::Live(Setting::MasterMute),
        None => Bind::Off(Why::NoEndpoint),
    };
    let mute_hit = env.toggle_hit(muted, mute_bind);
    let mute_r = Rect::new(cells[0].x, cells[0].y, kit::ICON_BTN, kit::ICON_BTN);
    widgets::icon_button(
        p,
        env,
        &pal,
        mute_r,
        if muted == Some(true) {
            glyph::MUTED
        } else {
            glyph::SPEAKER
        },
        false,
        mute_hit,
    );
    env.hits.add(mute_hit, mute_r);
    env.hits
        .describe(|| ("Volume mute".into(), AccessKind::Switch(muted)));
    let bind = if vol.is_some() {
        Bind::Live(Setting::MasterVolume)
    } else {
        Bind::Off(Why::NoEndpoint)
    };
    let hit = env.slide_hit(bind, vol.is_some(), Hit::Slide);
    widgets::slide(
        p,
        env,
        &live,
        cells[1],
        vol.map(|v| f32::from(v) / 100.0),
        SliderKind::FLAT,
        hit,
    );
    // The region is the track the slider was drawn in: the thumb is taken where the pointer is.
    env.hits.add(hit, cells[1]);
    env.hits.describe(|| {
        (
            "Volume".into(),
            AccessKind::slider(
                Setting::MasterVolume,
                vol.map(|v| crate::intent::Val::Int(v.into())),
            ),
        )
    });
    p.text_right(
        Face::Ui,
        kit::SIZE_VALUE,
        cells[2].right(),
        cells[2].cy(),
        &reading,
        pal.muted,
    );
    y += kit::CTL_H + 10.0;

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
    // One list for Tab, entered at the page shown.
    let list = env.hits.begin_group();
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
        if env.focused(hit) {
            widgets::ring_inside(p, env, row);
        }
        env.hits
            .add_in_group(list, Focus::Nav(page), page == input.page, hit, row);
    }
}

// ---- the page ----------------------------------------------------------------------------------

/// A banner across the top of the page area: the toolkit's InfoBar. Its one action, if any, is `action`. Returns
/// where the page starts under it.
fn banner(
    p: &mut Painter,
    env: &mut Env,
    bar: &InfoBar,
    main: Rect,
    top: f32,
    action: Option<Hit>,
) -> f32 {
    let pal = env.pal;
    let w = main.w - 2.0 * PAD;
    let r = Rect::new(main.x + PAD, top + 12.0, w, bar.height(p, w));
    let button = bar.parts(p, r).actions.first().map(|(_, b)| *b);
    let over = action
        .zip(button)
        .filter(|(hit, b)| env.over(*hit, *b))
        .map(|_| infobar::Hit::Action(0));
    let look = infobar::Look {
        hover: over,
        focused: action
            .filter(|hit| env.focused(*hit))
            .map(|_| infobar::Hit::Action(0)),
        ..infobar::Look::default()
    };
    infobar::draw_infobar_with(p, &pal, r, bar, look);
    env.hits.access_live(r, || {
        if bar.title().is_empty() {
            bar.message().into()
        } else {
            format!("{}. {}", bar.title(), bar.message())
        }
    });
    if let Some((hit, b)) = action.zip(button) {
        env.hits.add(hit, b);
    }
    r.bottom() + 4.0
}

/// Draws the connection banner and the page, its scrollbar wide while `bar_active`. Returns the viewport and how far
/// the page can scroll.
fn draw_main(
    p: &mut Painter,
    env: &mut Env,
    input: &FrameIn,
    main: Rect,
    bar_active: bool,
) -> (Rect, f32) {
    let pal = env.pal;
    let mut top = main.y;
    env.hits.zone = Zone::Banner;
    // The banner doesn't scroll: it is the first thing seen when the G6 is away.
    match &input.model.conn {
        Conn::Connected => {}
        // The last known values are on screen and inert: a small "Reading…" badge in the page head says why, and
        // there is no banner to dismiss.
        Conn::Cached => {}
        Conn::Reading => {
            let bar = InfoBar::new(Severity::Info, "", "Reading the G6…").closable(false);
            top = banner(p, env, &bar, main, top, None);
        }
        Conn::Away(why) => {
            let text = if input.model.have_status {
                format!("{why} These are the last settings read from it.")
            } else {
                why.to_string()
            };
            let bar = InfoBar::new(Severity::Warning, "G6 not connected", text)
                .action(0, "Retry")
                .closable(false);
            top = banner(p, env, &bar, main, top, Some(Hit::Retry));
        }
    }
    let view = Rect::new(main.x, top, main.w, (main.bottom() - top).max(0.0));
    let old = p.clip(view);
    env.hits.zone = Zone::Page;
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
        // The toolkit's button has no icon beside its label: the secondary button, with both drawn over it.
        widgets::button(p, env, &pal, b, "", Kind::Secondary, Hit::Back);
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
        env.hits.add(Hit::Back, b);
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
    env.hits.access_heading(
        Rect::new(x_title, cy - 12.0, tw - back_w, 24.0),
        page.title(),
        0,
    );
    let tags = pages::tags(page, input.model);
    let tags_w: f32 = tags
        .iter()
        .map(|(t, _)| widgets::badge_w(p, t) + 6.0)
        .sum::<f32>()
        - 6.0;
    let mut tag_x = x + w - tags_w;
    for (text, tone) in &tags {
        let width = widgets::badge(p, &pal, tag_x, cy, text, *tone);
        env.hits
            .access_text(Rect::new(tag_x, cy - 10.0, width, 20.0), || {
                text.to_string()
            });
        tag_x += width + 6.0;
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
        env.hits
            .access_text(Rect::new(x + tw + 12.0, cy - 8.0, aw, 18.0), || {
                about.to_owned()
            });
        y += 2.0 + 23.0 + 12.0;
    } else {
        // Too long for the line: it goes under the title, wrapped.
        let h = widgets::note(p, &pal, x, y + 2.0 + 23.0, w, about);
        env.hits
            .access_text(Rect::new(x, y + 25.0, w, h), || about.to_owned());
        y += 2.0 + 23.0 + h + 10.0;
    }

    for n in pages::notices(page, input.model) {
        let severity = if n.warn {
            Severity::Warning
        } else {
            Severity::Info
        };
        let bar = InfoBar::new(severity, "", n.text).closable(false);
        let h = bar.height(p, w);
        let notice = Rect::new(x, y, w, h);
        infobar::draw_infobar(p, &pal, notice, &bar, None);
        env.hits.access_text(notice, || bar.message().to_owned());
        y += h + 12.0;
    }

    let start = y;
    env.begin_scope(page);
    let used = if page == Page::Chain {
        crate::chain::draw_chain(p, env, Rect::new(x, y, w, 0.0))
    } else {
        let cards = pages::cards(page, input.model, input.meters, input.now, input.gear);
        // What the view has left below the page's header, for the mixer groups to fit in.
        let left = view.h - (y - (view.y - input.scroll)) - 12.0;
        kit::flow(p, env, Rect::new(x, y, w, 0.0), &cards, left)
    };
    let content = (start + used + 24.0) - (view.y - input.scroll);
    let max_scroll = (content - view.h).max(0.0);
    p.restore(old);
    // What scrolled out of the view can't be hit: not the page's controls, and not over the banner or the title row.
    env.hits.clip_from(hits_from, view);
    if let Some((track, thumb)) =
        scroll::scrollbar(view, content, view.h, input.scroll.min(max_scroll))
    {
        scroll::draw_scrollbar_animated(p, &pal, env.anim, "page-bar", track, thumb, bar_active);
    }
    (view, max_scroll)
}

#[cfg(test)]
#[path = "frame_tests.rs"]
mod tests;
