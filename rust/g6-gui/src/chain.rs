//! The signal chain page: the sound's path as stages with their state, drawn from the same model as the pages.
//!
//! Wide, a lane runs left to right and wraps when its stages do not fit; when the page area is narrower than
//! [`COLUMN_BELOW`] each lane is a column from top to bottom and the Direct mode bypass runs down the right of the SBX
//! and EQ stages. A stage opens its page. The switches on SBX, Equalizer and Lighting, and the Direct mode
//! button on the bypass, are the pages' own controls: the same [`Setting`]s through the same gate, so they apply
//! through the desk (80 ms coalescing, read-back, spring-back, Undo) like the ones on the pages. The chain holds
//! no setting of its own.

use mdshared_ui::gfx::{Face, Painter, Rect, mix};
use mdshared_ui::glyph;

use crate::facts::{self, DASH};
use crate::intent::Setting;
use crate::kit::{self, Bind, Env, Hit};
use crate::model::{Model, Page, Strip};
use crate::pages::{self, EFFECTS};

/// Under this page width a lane is a column (the mockup's container query).
pub const COLUMN_BELOW: f32 = 730.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Flow {
    Wide,
    Column,
}

/// How the lanes run for a page area `page_w` wide (the whole area, padding included).
pub fn flow_for(page_w: f32) -> Flow {
    if page_w < COLUMN_BELOW {
        Flow::Column
    } else {
        Flow::Wide
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Light {
    Live,
    Idle,
    Off,
}

pub struct Node {
    pub title: String,
    pub sub: String,
    light: Light,
    pub page: Option<Page>,
    /// The stage's own switch: its state and what a click writes.
    pub switch: Option<(Option<bool>, Bind)>,
    icon: Option<&'static str>,
}

fn node(title: &str, sub: impl Into<String>, light: Light, page: Option<Page>) -> Node {
    Node {
        title: title.into(),
        sub: sub.into(),
        light,
        page,
        switch: None,
        icon: None,
    }
}

impl Node {
    fn sw(mut self, on: Option<bool>, bind: Bind) -> Node {
        self.switch = Some((on, bind));
        self
    }
    fn icon(mut self, g: &'static str) -> Node {
        self.icon = Some(g);
        self
    }
}

const NODE_H: f32 = 92.0;
const COL_H: f32 = 50.0;
const WIRE: f32 = 20.0;
const COL_WIRE: f32 = 14.0;
const NODE_MIN: f32 = 88.0;
const NODE_MAX: f32 = 170.0;
const PILL_H: f32 = 24.0;
const TOGGLE_SMALL: (f32, f32) = (34.0, 18.0);
const BYPASS_LABEL: &str = "Direct mode";

pub fn playback_nodes(m: &Model) -> Vec<Node> {
    let s = &m.status;
    let direct = m.direct();
    let on = |v: Option<bool>| v == Some(true);
    let sbx_sub = if direct {
        "Bypassed".to_string()
    } else if on(s.scout_mode) {
        "Scout Mode".into()
    } else if on(s.sbx_enabled) {
        let names: Vec<&str> = EFFECTS
            .iter()
            .filter(|(e, _, _)| s.sbx_control(*e).and_then(|x| x.enabled) == Some(true))
            .map(|(_, n, _)| *n)
            .collect();
        if names.is_empty() {
            "No effect on".into()
        } else {
            names.join(", ")
        }
    } else {
        "Off".into()
    };
    let sbx_light = if direct {
        Light::Idle
    } else if on(s.sbx_enabled) || on(s.scout_mode) {
        Light::Live
    } else {
        Light::Off
    };
    let eq_sub = match (s.eq_enabled, facts::eq_curve(s)) {
        _ if direct => "Bypassed".into(),
        (Some(true), Some(_)) => facts::eq_preset_name(s).unwrap_or("Custom").to_string(),
        (Some(true), None) => "On".into(),
        (Some(false), _) => "Off".into(),
        (None, _) => DASH.into(),
    };
    let out_name = s.output.clone().unwrap_or_else(|| "Output".into());
    let out_sub = match m.mixer.as_ref().map(|x| x.master) {
        Some(Strip {
            volume: Some(v),
            muted,
            ..
        }) if muted != Some(true) => format!("Volume {v}"),
        Some(Strip {
            muted: Some(true), ..
        }) => "Muted".into(),
        _ => "Volume —".into(),
    };
    vec![
        node("PC audio", "USB · SPDIF In", Light::Live, None).icon(glyph::RIGHT),
        node(
            "Decoder",
            s.decoder_mode
                .as_ref()
                .map_or(DASH.into(), |d| format!("{d} range")),
            Light::Live,
            Some(Page::Playback),
        ),
        node("SBX", sbx_sub, sbx_light, Some(Page::Sbx))
            .sw(s.sbx_enabled, Bind::Live(Setting::Sbx)),
        node(
            "Equalizer",
            eq_sub,
            if direct {
                Light::Idle
            } else if on(s.eq_enabled) {
                Light::Live
            } else {
                Light::Off
            },
            Some(Page::Equalizer),
        )
        .sw(s.eq_enabled, Bind::Live(Setting::Eq)),
        node(
            "DAC",
            facts::filter_label(s).map_or(DASH.into(), |f| {
                f.replace(" Roll-off / ", ", ").replace(" Phase", "")
            }),
            Light::Live,
            Some(Page::Playback),
        ),
        node(&out_name, out_sub, Light::Live, Some(Page::Playback)).icon(glyph::SPEAKER),
    ]
}

/// A stage's second line from a strip: "Muted", "Volume 80", "-9 dB", or "Volume —" when Windows gave none.
fn strip_sub(st: Option<Strip>, db: bool) -> String {
    match st {
        Some(Strip {
            muted: Some(true), ..
        }) => "Muted".into(),
        Some(Strip {
            volume: Some(v), ..
        }) if !db => format!("Volume {v}"),
        Some(Strip { db: Some(d), .. }) if db => facts::db(d),
        _ => "Volume —".into(),
    }
}

/// What Voice Clarity is doing: the noise reduction level when its switch is on, otherwise the effects that are on.
fn vc_summary(nr: Option<bool>, level: Option<i64>, others: &[&str]) -> String {
    if nr == Some(true) {
        let more = if others.is_empty() {
            String::new()
        } else {
            format!(", {} more", others.len())
        };
        return format!(
            "Noise reduction {}{more}",
            level.map_or(DASH.into(), |v| v.to_string())
        );
    }
    match others {
        [] => "On".into(),
        [one] => (*one).into(),
        many => format!("{} effects", many.len()),
    }
}

pub fn mic_nodes(m: &Model) -> Vec<Node> {
    let s = &m.status;
    // Recording and monitoring of the External Mic, the microphone input of the chain.
    let rec_mic = m.mixer.as_ref().map(|v| v.recording[1]);
    let mon_mic = m.mixer.as_ref().map(|v| v.monitoring[1]);
    let rec = s.recording.unwrap_or_default();
    let vc = s.voice_clarity == Some(true);
    // Direct mode stops recording: its stages are idle, as SBX and the EQ are.
    let direct = m.direct();
    let live = if direct { Light::Idle } else { Light::Live };
    let others: Vec<&str> = [
        (rec.acoustic_echo_cancellation, "Echo cancellation"),
        (rec.smart_volume, "Smart Volume"),
        (rec.mic_eq, "Mic EQ"),
    ]
    .iter()
    .filter(|(v, _)| *v == Some(true))
    .map(|(_, n)| *n)
    .collect();
    let vc_sub = if vc {
        vc_summary(rec.noise_reduction, rec.noise_reduction_level, &others)
    } else if s.voice_clarity.is_none() {
        DASH.into()
    } else {
        "Off".into()
    };
    vec![
        node("Mic in", "External Mic", Light::Live, None).icon(glyph::MIC),
        node(
            "Mic boost",
            s.mic_boost_db.map_or(DASH.into(), |d| format!("+{d} dB")),
            live,
            Some(Page::Microphone),
        ),
        node(
            "Voice Clarity",
            vc_sub,
            if vc { live } else { Light::Off },
            Some(Page::Microphone),
        ),
        node(
            "Recording",
            if direct {
                "Off in Direct Mode".into()
            } else {
                strip_sub(rec_mic, false)
            },
            if direct {
                Light::Idle
            } else if rec_mic.and_then(|s| s.muted) == Some(true) {
                Light::Off
            } else {
                Light::Live
            },
            Some(Page::Mixer),
        ),
        node(
            "Monitoring",
            strip_sub(mon_mic, true),
            if mon_mic.and_then(|s| s.muted) == Some(false) {
                Light::Live
            } else {
                Light::Idle
            },
            Some(Page::Mixer),
        ),
        node(
            "Mixer",
            match m.mixer.as_ref().map(|v| (v.mix_muted, v.master.volume)) {
                Some((Some(true), _)) => "Mix muted".into(),
                Some((_, Some(v))) => format!("Master {v}"),
                _ => "Levels —".into(),
            },
            Light::Live,
            Some(Page::Mixer),
        )
        .icon(glyph::MIXER),
    ]
}

pub fn device_nodes(m: &Model) -> Vec<Node> {
    let s = &m.status;
    let light = node(
        "Lighting",
        match s.rgb_enabled {
            Some(true) => "On",
            Some(false) => "Off",
            None => DASH,
        },
        if s.rgb_enabled == Some(true) {
            Light::Live
        } else {
            Light::Off
        },
        Some(Page::Lighting),
    )
    .sw(s.rgb_enabled, pages::lighting_bind(m))
    .icon(glyph::BULB);
    vec![
        light,
        node(
            "G6",
            s.firmware.clone().unwrap_or_else(|| DASH.into()),
            Light::Live,
            Some(Page::Profiles),
        )
        .icon(glyph::INFO),
    ]
}

/// Where the stages of a lane go.
#[derive(Debug, Clone, PartialEq)]
pub struct Arranged {
    pub rects: Vec<Rect>,
    pub height: f32,
}

/// The stages of one lane of `count` in `area` (its `y` is the lane's top, its `w` the page's content width).
/// `need` is the width a stage wants when wide; `top` is room kept above a wide lane for the bypass's button;
/// `shrink` narrows a run of stages of a column (SBX and the EQ, to leave room beside them for the bypass's rail and
/// button): the stages from `.0` to `.1`, by `.2`.
pub fn arrange(
    flow: Flow,
    count: usize,
    area: Rect,
    needs: &[f32],
    top: f32,
    shrink: Option<(usize, usize, f32)>,
) -> Arranged {
    if count == 0 {
        return Arranged {
            rects: Vec::new(),
            height: 0.0,
        };
    }
    match flow {
        Flow::Column => {
            let rects = (0..count)
                .map(|i| {
                    let cut = shrink
                        .filter(|(a, b, _)| (*a..=*b).contains(&i))
                        .map_or(0.0, |(_, _, c)| c);
                    Rect::new(
                        area.x,
                        area.y + i as f32 * (COL_H + COL_WIRE),
                        (area.w - cut).max(60.0),
                        COL_H,
                    )
                })
                .collect();
            Arranged {
                rects,
                height: count as f32 * COL_H + (count - 1) as f32 * COL_WIRE,
            }
        }
        Flow::Wide => {
            // Every stage as wide as it needs, the rest of the width shared out (up to 170 px each): one row when
            // they fit.
            let total = needs.iter().sum::<f32>() + WIRE * (count - 1) as f32;
            if total <= area.w {
                let extra = (area.w - total) / count as f32;
                let mut x = area.x;
                let rects = needs
                    .iter()
                    .map(|n| {
                        let w = (n + extra).floor().min(NODE_MAX.max(*n));
                        let r = Rect::new(x, area.y + top, w, NODE_H);
                        x += w + WIRE;
                        r
                    })
                    .collect();
                return Arranged {
                    rects,
                    height: NODE_H + top,
                };
            }
            // Too many for one row: rows of an even length, every stage as wide as the widest needs.
            let need = needs
                .iter()
                .copied()
                .fold(NODE_MIN, f32::max)
                .ceil()
                .min(area.w);
            let per_row = (((area.w + WIRE) / (need + WIRE)).floor() as usize).clamp(1, count);
            // Rows of an even length, not a full row and a stray stage.
            let per_row = count.div_ceil(count.div_ceil(per_row));
            let in_row = per_row.min(count);
            let node_w = ((area.w - WIRE * (in_row - 1) as f32) / in_row as f32)
                .floor()
                .min(NODE_MAX);
            let rows = count.div_ceil(per_row);
            let rects = (0..count)
                .map(|i| {
                    let (row, col) = (i / per_row, i % per_row);
                    Rect::new(
                        area.x + col as f32 * (node_w + WIRE),
                        area.y + top + row as f32 * (NODE_H + 28.0),
                        node_w,
                        NODE_H,
                    )
                })
                .collect();
            Arranged {
                rects,
                height: (rows as f32 * (NODE_H + 28.0) - 28.0 + top).max(NODE_H),
            }
        }
    }
}

/// The rail that takes Direct mode round the SBX and EQ stages, and its button.
#[derive(Debug, Clone, PartialEq)]
pub struct Bypass {
    /// The rail's strokes, as thin rectangles (`px` thick).
    pub bars: Vec<Rect>,
    /// The button on the rail.
    pub pill: Rect,
}

/// The bypass from stage `first` (SBX) round every stage up to stage `after` (the DAC, the one after the EQ): Direct
/// mode bypasses SBX and the EQ. `None` where the two are not joined by wires on one row (a wrapped lane). `pill_w`
/// is the button's width; `px` the stroke.
pub fn bypass(
    flow: Flow,
    rects: &[Rect],
    first: usize,
    after: usize,
    pill_w: f32,
    px: f32,
) -> Option<Bypass> {
    let (a, b) = (*rects.get(first)?, *rects.get(after)?);
    match flow {
        Flow::Wide => {
            if (a.y - b.y).abs() > 0.5 || b.x < a.right() {
                return None;
            }
            let (x0, x1) = (a.x - WIRE / 2.0, b.x - WIRE / 2.0);
            let top = a.y - 12.0;
            let mid = a.y + NODE_H / 2.0;
            Some(Bypass {
                bars: vec![
                    Rect::new(x0, top, px, mid - top),
                    Rect::new(x1, top, px, mid - top),
                    Rect::new(x0, top, x1 - x0 + px, px),
                ],
                pill: Rect::new((x0 + x1) / 2.0 - pill_w / 2.0, top - 12.0, pill_w, PILL_H),
            })
        }
        Flow::Column => {
            if b.y <= a.y {
                return None;
            }
            // The rail runs down the right of the stages it goes round; the wires above and below turn into it.
            let rail = a.right() + 6.0 + pill_w / 2.0;
            let up = a.y - COL_WIRE / 2.0;
            let down = b.y - COL_WIRE / 2.0;
            let wx = a.x + 26.0;
            Some(Bypass {
                bars: vec![
                    Rect::new(wx, up, rail - wx + px, px),
                    Rect::new(rail, up, px, down - up),
                    Rect::new(wx, down, rail - wx + px, px),
                ],
                pill: Rect::new(
                    rail - pill_w / 2.0,
                    (up + down) / 2.0 - PILL_H / 2.0,
                    pill_w,
                    PILL_H,
                ),
            })
        }
    }
}

/// The signal chain: three lanes of stages. Returns the height used.
pub fn draw_chain(p: &mut Painter, env: &mut Env, area: Rect) -> f32 {
    let flow = flow_for(area.w + 2.0 * crate::frame::PAD);
    let mut y = area.y;
    let lanes: [(&str, Vec<Node>, bool); 3] = [
        ("Playback", playback_nodes(env.model), true),
        ("Microphone and inputs", mic_nodes(env.model), false),
        ("Device", device_nodes(env.model), false),
    ];
    for (lane, (title, nodes, playback)) in lanes.iter().enumerate() {
        p.text(
            Face::Semibold,
            13.0,
            area.x,
            y + 12.0,
            title,
            env.pal.text,
            area.w,
        );
        env.hits
            .access_heading(Rect::new(area.x, y, area.w, 24.0), title, 1);
        y += 28.0;
        y += draw_lane(
            p,
            env,
            flow,
            Rect::new(area.x, y, area.w, 0.0),
            nodes,
            *playback,
            lane as u8,
        );
        y += 18.0;
    }
    y - area.y - 18.0
}

fn draw_lane(
    p: &mut Painter,
    env: &mut Env,
    flow: Flow,
    area: Rect,
    nodes: &[Node],
    playback: bool,
    lane: u8,
) -> f32 {
    let pal = env.pal;
    // A stage is as wide as its title needs (with its icon), at least 96 px; the stages share the lane's width up
    // to 170 px, and a lane that cannot hold them in one row wraps.
    let mut needs = Vec::new();
    for n in nodes {
        let icon = if n.icon.is_some() { 22.0 } else { 0.0 };
        let tail = match (flow, n.switch.is_some()) {
            (Flow::Column, true) => TOGGLE_SMALL.0 + 8.0,
            _ => 0.0,
        };
        needs.push(
            (p.measure(Face::Semibold, 13.0, &n.title).ceil() + 20.0 + icon + tail).max(NODE_MIN),
        );
    }
    let sbx = nodes.iter().position(|n| n.title == "SBX");
    let eq = nodes.iter().position(|n| n.title == "Equalizer");
    // The stage after the EQ (the DAC): where the bypass comes back.
    let back = eq.map(|i| i + 1).filter(|i| *i < nodes.len());
    let direct_state = env.model.status.direct_mode;
    let direct = env.model.direct();
    // The button is the same size in every state, so nothing moves when Direct mode changes.
    let pill_w =
        (p.measure(Face::Semibold, 11.0, BYPASS_LABEL) + 12.0 + 8.0 + TOGGLE_SMALL.0 + 8.0).ceil();
    let shrink = match (playback, sbx, eq) {
        (true, Some(i), Some(e)) => Some((i, e, pill_w + 16.0)),
        _ => None,
    };
    let top = if playback && flow == Flow::Wide {
        22.0
    } else {
        0.0
    };
    let laid = arrange(flow, nodes.len(), area, &needs, top, shrink);
    let px = p.px().max(1.0) * 1.5;
    for (i, n) in nodes.iter().enumerate() {
        let r = laid.rects[i];
        draw_node(p, env, n, r, flow, lane * 8 + i as u8);
        if i > 0 {
            // The wire between this stage and the one before: cold while Direct mode bypasses SBX and the EQ.
            let prev = laid.rects[i - 1];
            let cold = playback
                && direct
                && sbx
                    .zip(back)
                    .is_some_and(|(first, back)| (first..=back).contains(&i));
            let c = if cold {
                pal.popup_line
            } else {
                mix(pal.muted, pal.page, 0.35)
            };
            match flow {
                Flow::Wide if (prev.y - r.y).abs() < 0.5 => {
                    let y = r.y + NODE_H / 2.0;
                    p.fill(Rect::new(r.x - WIRE + 2.0, y - px / 2.0, WIRE - 4.0, px), c);
                    p.fill(Rect::new(r.x - 6.0, y - 3.0, px, 6.0), c);
                }
                Flow::Wide => {}
                Flow::Column => {
                    let x = r.x + 26.0;
                    p.fill(Rect::new(x, prev.bottom() + 1.0, px, COL_WIRE - 5.0), c);
                    p.fill(Rect::new(x - 3.0, r.y - 5.0, 6.0, px), c);
                }
            }
        }
    }
    if playback && let (Some(si), Some(bi)) = (sbx, back) {
        let b = bypass(flow, &laid.rects, si, bi, pill_w, px);
        // Joined by wires on one row: the rail goes round SBX and the EQ. A wrapped lane has no rail; the button then sits
        // at the right of the lane's title, still a control.
        let (pill, rail) = match b {
            Some(b) => (b.pill, Some(b.bars)),
            None => (
                Rect::new(
                    area.right() - pill_w,
                    area.y - 28.0 + 12.0 - PILL_H / 2.0,
                    pill_w,
                    PILL_H,
                ),
                None,
            ),
        };
        let lit = if direct { pal.accent } else { pal.popup_line };
        for bar in rail.iter().flatten() {
            p.fill(*bar, lit);
        }
        let hit = env.toggle_hit(direct_state, Bind::Live(Setting::DirectMode));
        let hot = env.is_hover(hit) && hit.acts();
        p.frame(
            pill,
            12.0,
            mix(pal.popup, pal.text, if hot { 0.08 } else { 0.0 }),
            if direct { pal.accent } else { pal.popup_line },
        );
        p.text(
            Face::Semibold,
            11.0,
            pill.x + 12.0,
            pill.cy(),
            BYPASS_LABEL,
            pal.text,
            pill.w - 12.0 - TOGGLE_SMALL.0 - 16.0,
        );
        let sw = Rect::new(
            pill.right() - 8.0 - TOGGLE_SMALL.0,
            pill.cy() - TOGGLE_SMALL.1 / 2.0,
            TOGGLE_SMALL.0,
            TOGGLE_SMALL.1,
        );
        kit::widgets::switch(p, env, &pal, sw, direct_state, hit);
        env.hits.add(hit, pill);
        env.hits.describe(|| {
            (
                BYPASS_LABEL.into(),
                crate::access::Kind::Switch(direct_state),
            )
        });
        env.hits.add_tip(pill, pages::DIRECT_HELP);
    }
    laid.height
}

fn draw_node(p: &mut Painter, env: &mut Env, n: &Node, r: Rect, flow: Flow, id: u8) {
    let pal = env.pal;
    let hover = n.page.is_some_and(|pg| env.is_hover(Hit::Stage(pg, id)));
    let (fill, edge) = match n.light {
        Light::Live => (pal.popup, mix(pal.popup_line, pal.accent, 0.45)),
        Light::Idle => (pal.popup, pal.popup_line),
        Light::Off => (mix(pal.popup, pal.page, 0.45), pal.popup_line),
    };
    let fill = if hover {
        mix(fill, pal.text, 0.05)
    } else {
        fill
    };
    if let Some(pg) = n.page
        && env.focused(Hit::Stage(pg, id))
    {
        mdshared_ui::focus::draw_ring(p, &pal, r, 8.0);
    }
    p.frame(r, 8.0, fill, edge);
    let faint = n.light != Light::Live;
    let ink = if faint { pal.muted } else { pal.text };
    let title_y = match flow {
        Flow::Wide => r.y + 19.0,
        Flow::Column => r.y + 17.0,
    };
    let mut x = r.x + 12.0;
    if let Some(g) = n.icon {
        p.icon(g, 14.0, x + 7.0, title_y, ink);
        x += 22.0;
    }
    // The lamp is at the right of the title; a switch sits lower (wide) or at the right, centred (column).
    let tail = match (flow, n.switch.is_some()) {
        (Flow::Column, true) => TOGGLE_SMALL.0 + 8.0,
        (Flow::Column, false) => 18.0,
        (Flow::Wide, _) => 0.0,
    };
    let room = r.right() - x - 12.0 - tail;
    p.text(Face::Semibold, 13.0, x, title_y, &n.title, ink, room);
    match flow {
        Flow::Wide => {
            // At most two lines: the painter's paragraph, cut to the room for two.
            let two = Rect::new(r.x + 12.0, r.y + 30.0, r.w - 24.0, 2.0 * kit::NOTE_LINE);
            let old = p.clip(two);
            p.paragraph(Face::Ui, 11.5, two.x, two.y, two.w, &n.sub, pal.muted);
            p.restore(old);
        }
        Flow::Column => {
            p.text(
                Face::Ui,
                11.5,
                r.x + 12.0,
                r.y + 34.0,
                &n.sub,
                pal.muted,
                r.w - 24.0 - tail,
            );
        }
    }
    let led_c = match n.light {
        Light::Live => [0x3f, 0xb9, 0x50],
        Light::Idle => pal.warn,
        Light::Off => pal.faint,
    };
    if n.switch.is_none() {
        // The lamp: at the right of the title in a column, at the foot of the stage when wide.
        let ly = if flow == Flow::Column {
            title_y
        } else {
            r.bottom() - 20.0
        };
        kit::widgets::led(p, r.right() - 14.0, ly, led_c);
    }
    // The stage opens its page; its switch is drawn over that region and added after it, so the switch wins.
    if let Some(pg) = n.page {
        env.hits.add(Hit::Stage(pg, id), r);
        env.hits
            .describe(|| (format!("Open {}", n.title), crate::access::Kind::Button));
        env.hits.access_help(&n.sub);
    } else {
        env.hits
            .access_text(r, || format!("{}: {}", n.title, n.sub));
    }
    if let Some((on, bind)) = n.switch {
        let cy = if flow == Flow::Column {
            r.cy()
        } else {
            r.bottom() - 20.0
        };
        let b = Rect::new(
            r.right() - 12.0 - TOGGLE_SMALL.0,
            cy - TOGGLE_SMALL.1 / 2.0,
            TOGGLE_SMALL.0,
            TOGGLE_SMALL.1,
        );
        // At least 24 high to hit.
        let hit = env.toggle_hit(on, bind);
        kit::widgets::switch(p, env, &pal, b, on, hit);
        env.hits
            .add(hit, Rect::new(b.x - 3.0, b.y - 3.0, b.w + 6.0, b.h + 6.0));
        env.hits
            .describe(|| (n.title.clone(), crate::access::Kind::Switch(on)));
    }
}

#[cfg(test)]
#[path = "chain_tests.rs"]
mod tests;
