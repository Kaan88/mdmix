//! The signal chain page: the sound's path as stages with their state, drawn from the same model as the pages.
//!
//! Wide, a lane runs left to right and wraps when its stages do not fit; when the page area is narrower than
//! [`COLUMN_BELOW`] each lane is a column from top to bottom and the Direct mode bypass runs down the right of the SBX
//! stage. A stage opens its page. The switches on SBX, Equalizer, Voice Clarity and Lighting, and the Direct mode
//! button on the bypass, are the pages' own controls: the same [`Setting`]s through the same gate, so they apply
//! through the desk (80 ms coalescing, read-back, spring-back, Undo) like the ones on the pages. The chain holds
//! no setting of its own.

use mdshared_ui::gfx::{Face, Painter, Rect, mix};
use mdshared_ui::glyph;

use crate::facts::{self, DASH};
use crate::icons;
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
const NODE_MIN: f32 = 96.0;
const NODE_MAX: f32 = 170.0;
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
            .filter(|(e, _, _)| s.sbx_effect(*e).and_then(|x| x.enabled) == Some(true))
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
            if on(s.eq_enabled) {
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
        node(&out_name, out_sub, Light::Live, Some(Page::Playback)).icon(icons::SPEAKER),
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

pub fn mic_nodes(m: &Model) -> Vec<Node> {
    let s = &m.status;
    // Recording and monitoring of the External Mic, the microphone input of the chain.
    let rec_mic = m.mixer.as_ref().map(|v| v.recording[1]);
    let mon_mic = m.mixer.as_ref().map(|v| v.monitoring[1]);
    let rec = s.recording.unwrap_or_default();
    let vc = s.voice_clarity == Some(true);
    let more = [rec.acoustic_echo_cancellation, rec.smart_volume, rec.mic_eq]
        .iter()
        .filter(|v| **v == Some(true))
        .count();
    let vc_sub = if vc {
        format!(
            "Noise reduction {}{}",
            rec.noise_reduction_level
                .map_or(DASH.into(), |v| v.to_string()),
            if more > 0 {
                format!(", {more} more")
            } else {
                String::new()
            }
        )
    } else if s.voice_clarity.is_none() {
        DASH.into()
    } else {
        "Off".into()
    };
    vec![
        node("Mic in", "External Mic", Light::Live, None).icon(icons::MIC),
        node(
            "Mic boost",
            s.mic_boost_db.map_or(DASH.into(), |d| format!("+{d} dB")),
            Light::Live,
            Some(Page::Microphone),
        ),
        node(
            "Voice Clarity",
            vc_sub,
            if vc { Light::Live } else { Light::Off },
            Some(Page::Microphone),
        )
        .sw(s.voice_clarity, Bind::Live(Setting::VoiceClarity)),
        node(
            "Recording",
            strip_sub(rec_mic, false),
            if rec_mic.and_then(|s| s.muted) == Some(true) {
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
        .icon(icons::MIXER),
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
    .icon(icons::BULB);
    vec![
        light,
        node(
            "G6",
            s.firmware.clone().unwrap_or_else(|| DASH.into()),
            Light::Live,
            Some(Page::Settings),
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
/// `shrink` narrows one stage of a column (the SBX stage, to leave room beside it for the bypass's button).
pub fn arrange(
    flow: Flow,
    count: usize,
    area: Rect,
    need: f32,
    top: f32,
    shrink: Option<(usize, f32)>,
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
                    let cut = shrink.filter(|(k, _)| *k == i).map_or(0.0, |(_, c)| c);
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
            let need = need.ceil().min(area.w);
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

/// The rail that takes Direct mode round the SBX stage, and its button.
#[derive(Debug, Clone, PartialEq)]
pub struct Bypass {
    /// The rail's strokes, as thin rectangles (`px` thick).
    pub bars: Vec<Rect>,
    /// The button on the rail.
    pub pill: Rect,
}

/// The bypass over stage `sbx` as far as stage `eq` (the one after it), or `None` where the two are not joined by
/// wires on one row (a wrapped lane). `pill_w` is the button's width; `px` the stroke.
pub fn bypass(
    flow: Flow,
    rects: &[Rect],
    sbx: usize,
    eq: usize,
    pill_w: f32,
    px: f32,
) -> Option<Bypass> {
    let (a, b) = (*rects.get(sbx)?, *rects.get(eq)?);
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
                pill: Rect::new((x0 + x1) / 2.0 - pill_w / 2.0, top - 10.0, pill_w, 20.0),
            })
        }
        Flow::Column => {
            if b.y <= a.y {
                return None;
            }
            // The rail runs down the right of the stage; the wires above and below turn into it.
            let rail = a.right() + 6.0 + pill_w / 2.0;
            let up = a.y - COL_WIRE / 2.0;
            let down = a.bottom() + COL_WIRE / 2.0;
            let wx = a.x + 26.0;
            Some(Bypass {
                bars: vec![
                    Rect::new(wx, up, rail - wx + px, px),
                    Rect::new(rail, up, px, down - up),
                    Rect::new(wx, down, rail - wx + px, px),
                ],
                pill: Rect::new(rail - pill_w / 2.0, a.cy() - 10.0, pill_w, 20.0),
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
    for (title, nodes, playback) in &lanes {
        p.text(
            Face::Semibold,
            13.0,
            area.x,
            y + 12.0,
            title,
            env.pal.text,
            area.w,
        );
        y += 28.0;
        y += draw_lane(
            p,
            env,
            flow,
            Rect::new(area.x, y, area.w, 0.0),
            nodes,
            *playback,
        );
        y += 18.0;
    }
    y - area.y - 18.0
}

fn bypass_label(direct: Option<bool>) -> String {
    format!(
        "{BYPASS_LABEL}: {}",
        match direct {
            Some(true) => "On",
            Some(false) => "Off",
            None => DASH,
        }
    )
}

fn draw_lane(
    p: &mut Painter,
    env: &mut Env,
    flow: Flow,
    area: Rect,
    nodes: &[Node],
    playback: bool,
) -> f32 {
    let pal = env.pal;
    // The stages share the lane's width (96 to 170 px); a second line wraps rather than widening one.
    let need = NODE_MIN;
    let sbx = nodes.iter().position(|n| n.title == "SBX");
    let eq = nodes.iter().position(|n| n.title == "Equalizer");
    let direct_state = env.model.status.direct_mode;
    let direct = env.model.direct();
    let label = bypass_label(direct_state);
    let pill_w = (p.measure(Face::Semibold, 11.0, &label) + 16.0).ceil();
    let shrink = match (playback, sbx) {
        (true, Some(i)) => Some((i, pill_w + 16.0)),
        _ => None,
    };
    let top = if playback && flow == Flow::Wide {
        22.0
    } else {
        0.0
    };
    let laid = arrange(flow, nodes.len(), area, need, top, shrink);
    let px = p.px().max(1.0) * 1.5;
    for (i, n) in nodes.iter().enumerate() {
        let r = laid.rects[i];
        draw_node(p, env, n, r, flow);
        if i > 0 {
            // The wire between this stage and the one before: cold while Direct mode bypasses SBX.
            let prev = laid.rects[i - 1];
            let cold = playback && direct && (n.title == "SBX" || n.title == "Equalizer");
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
    if playback
        && let (Some(s), Some(e)) = (sbx, eq)
        && let Some(b) = bypass(flow, &laid.rects, s, e, pill_w, px)
    {
        // The bypass over SBX: Direct mode goes round it. Drawn always, lit while Direct mode is on.
        let rail = if direct { pal.accent } else { pal.popup_line };
        for bar in &b.bars {
            p.fill(*bar, rail);
        }
        let hit = env.toggle_hit(direct_state, Bind::Live(Setting::DirectMode));
        let hot = env.is_hover(hit) && hit.acts();
        let fill = if direct {
            pal.accent
        } else {
            mix(pal.popup, pal.text, if hot { 0.10 } else { 0.0 })
        };
        p.frame(
            b.pill,
            10.0,
            fill,
            if direct { pal.accent } else { pal.popup_line },
        );
        p.text_center(
            Face::Semibold,
            11.0,
            b.pill,
            &label,
            if direct { pal.on_accent } else { pal.text },
        );
        // At least 24 high to hit.
        env.hits.add(
            hit,
            Rect::new(b.pill.x, b.pill.y - 2.0, b.pill.w, b.pill.h + 4.0),
        );
    }
    laid.height
}

fn draw_node(p: &mut Painter, env: &mut Env, n: &Node, r: Rect, flow: Flow) {
    let pal = env.pal;
    let hover = n.page.is_some_and(|pg| env.is_hover(Hit::Nav(pg)));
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
        (_, true) => 0.0,
        (_, false) => 18.0,
    };
    let room = r.right() - x - 12.0 - tail;
    p.text(Face::Semibold, 13.0, x, title_y, &n.title, ink, room);
    match flow {
        Flow::Wide => {
            // At most two lines; the second is cut with an ellipsis if it still does not fit.
            let lines = kit::wrap(p, Face::Ui, 11.5, &n.sub, r.w - 24.0);
            for (i, l) in lines.iter().take(2).enumerate() {
                let y = r.y + 39.0 + 14.0 * i as f32;
                p.text(Face::Ui, 11.5, r.x + 12.0, y, l, pal.muted, r.w - 24.0);
            }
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
        kit::led(p, r.right() - 14.0, title_y, led_c);
    }
    // The stage opens its page; its switch is drawn over that region and added after it, so the switch wins.
    if let Some(pg) = n.page {
        env.hits.add(Hit::Nav(pg), r);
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
        env.toggle(p, &pal, b, on);
        // At least 24 high to hit.
        let hit = env.toggle_hit(on, bind);
        env.hits
            .add(hit, Rect::new(b.x - 3.0, b.y - 3.0, b.w + 6.0, b.h + 6.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::Fx;
    use crate::intent::Val;
    use crate::model::Conn;
    use crate::sample::Sample;
    use mdshared_text::Bitmap;
    use mdshared_ui::gfx::Gfx;
    use mdshared_ui::theme::LIGHT;
    use std::time::Instant;

    fn titles(n: &[Node]) -> Vec<&str> {
        n.iter().map(|n| n.title.as_str()).collect()
    }

    fn by<'a>(n: &'a [Node], title: &str) -> &'a Node {
        n.iter().find(|n| n.title == title).unwrap()
    }

    /// One frame of the chain at `width` (page area, padding included); the regions it drew and its height.
    fn draw(m: &Model, width: f32) -> (kit::Hits, f32) {
        let mut bmp = Bitmap::new(width as u32, 1400);
        let mut gfx = Gfx::new();
        let mut fx = Fx::still();
        fx.anim.begin_frame(Instant::now());
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let mut env = Env::new(LIGHT, m, None, None, &mut fx.anim);
        let area = Rect::new(20.0, 0.0, width - 40.0, 0.0);
        let h = draw_chain(&mut p, &mut env, area);
        (env.hits, h)
    }

    fn hit_at(hits: &kit::Hits, r: Rect) -> Option<Hit> {
        hits.at(r.cx(), r.cy())
    }

    #[test]
    fn the_playback_lane_follows_the_model() {
        let live = Sample::Live.model();
        let n = playback_nodes(&live);
        assert_eq!(
            titles(&n),
            ["PC audio", "Decoder", "SBX", "Equalizer", "DAC", "Speakers"]
        );
        // Direct mode is on in the recorded G6: SBX is bypassed and idle, the EQ is off.
        assert_eq!(by(&n, "SBX").sub, "Bypassed");
        assert_eq!(by(&n, "SBX").light, Light::Idle);
        assert_eq!(by(&n, "Equalizer").sub, "Off");
        assert_eq!(by(&n, "Equalizer").light, Light::Off);
        assert_eq!(by(&n, "Decoder").sub, "Normal range");
        assert_eq!(by(&n, "SBX").page, Some(Page::Sbx));
        assert_eq!(by(&n, "DAC").page, Some(Page::Playback));
        assert_eq!(by(&n, "Speakers").page, Some(Page::Playback));
        // The switches are the pages' own: same setting, state from the status.
        assert_eq!(
            by(&n, "SBX").switch,
            Some((Some(false), Bind::Live(Setting::Sbx)))
        );
        assert_eq!(
            by(&n, "Equalizer").switch,
            Some((Some(false), Bind::Live(Setting::Eq)))
        );
        assert!(by(&n, "Decoder").switch.is_none());

        let mut busy = Sample::Busy.model();
        busy.status.sbx_enabled = Some(true);
        let n = playback_nodes(&busy);
        assert_ne!(by(&n, "SBX").sub, "Bypassed");
        assert_eq!(by(&n, "SBX").light, Light::Live);
        assert_eq!(by(&n, "Headphones").page, Some(Page::Playback));
    }

    #[test]
    fn the_other_lanes_follow_the_model() {
        let mut m = Sample::Live.model();
        let n = mic_nodes(&m);
        assert_eq!(
            titles(&n),
            [
                "Mic in",
                "Mic boost",
                "Voice Clarity",
                "Recording",
                "Monitoring",
                "Mixer"
            ]
        );
        assert_eq!(by(&n, "Mic boost").sub, "+0 dB");
        assert_eq!(by(&n, "Voice Clarity").sub, "Off");
        assert_eq!(
            by(&n, "Voice Clarity").switch,
            Some((Some(false), Bind::Live(Setting::VoiceClarity)))
        );
        assert_eq!(by(&n, "Recording").page, Some(Page::Mixer));
        let d = device_nodes(&m);
        assert_eq!(titles(&d), ["Lighting", "G6"]);
        assert_eq!(by(&d, "G6").sub, "2.1.250903.1324");
        assert_eq!(by(&d, "G6").page, Some(Page::Settings));
        // The light can't be turned on from here until a colour is known, as on its page.
        assert_eq!(
            by(&d, "Lighting").switch,
            Some((Some(false), Bind::Off(kit::Why::NoColour)))
        );
        m.colour = Some([1, 2, 3]);
        assert_eq!(
            by(&device_nodes(&m), "Lighting").switch.unwrap().1,
            Bind::Live(Setting::Lighting)
        );
        // Nothing read: dashes and no state, never a guess.
        let none = Model::starting();
        let n = playback_nodes(&none);
        assert_eq!(by(&n, "SBX").switch.unwrap().0, None);
        assert_eq!(by(&n, "Decoder").sub, DASH);
    }

    #[test]
    fn a_page_under_730_wide_is_columns() {
        assert_eq!(flow_for(729.9), Flow::Column);
        assert_eq!(flow_for(730.0), Flow::Wide);
        assert_eq!(flow_for(500.0), Flow::Column);
    }

    #[test]
    fn a_column_stacks_the_stages_inside_the_width() {
        let area = Rect::new(20.0, 100.0, 400.0, 0.0);
        let a = arrange(Flow::Column, 6, area, 150.0, 0.0, Some((2, 116.0)));
        assert_eq!(a.rects.len(), 6);
        for (i, r) in a.rects.iter().enumerate() {
            assert_eq!(r.x, 20.0);
            assert!(r.right() <= area.right() + 0.01);
            if i > 0 {
                assert!(r.y >= a.rects[i - 1].bottom() + COL_WIRE - 0.01);
            }
        }
        assert_eq!(a.rects[2].w, 400.0 - 116.0);
        assert_eq!(a.rects[1].w, 400.0);
        assert_eq!(a.height, a.rects[5].bottom() - area.y);
    }

    #[test]
    fn six_stages_fit_one_row_at_the_threshold() {
        // The narrowest wide page: 730 wide, 20 px of padding either side.
        let a = arrange(
            Flow::Wide,
            6,
            Rect::new(20.0, 0.0, 690.0, 0.0),
            NODE_MIN,
            0.0,
            None,
        );
        assert!(a.rects.iter().all(|r| r.y == 0.0 && r.w >= NODE_MIN));
    }

    #[test]
    fn a_wide_lane_shares_the_width_and_wraps_evenly() {
        let area = Rect::new(0.0, 0.0, 900.0, 0.0);
        let a = arrange(Flow::Wide, 6, area, NODE_MIN, 22.0, None);
        assert!(a.rects.iter().all(|r| r.y == 22.0 && r.right() <= 900.0));
        assert!(a.rects.windows(2).all(|w| w[1].x >= w[0].right() + WIRE));
        // Too narrow for six: two rows of three, not five and a stray.
        let b = arrange(
            Flow::Wide,
            6,
            Rect::new(0.0, 0.0, 520.0, 0.0),
            140.0,
            0.0,
            None,
        );
        let rows: Vec<f32> = b.rects.iter().map(|r| r.y).collect();
        assert_eq!(rows.iter().filter(|y| **y == 0.0).count(), 3);
        assert!(b.rects.iter().all(|r| r.right() <= 520.0));
    }

    #[test]
    fn the_bypass_goes_round_sbx_only_where_its_neighbours_are_wired() {
        let wide = arrange(
            Flow::Wide,
            6,
            Rect::new(0.0, 0.0, 900.0, 0.0),
            NODE_MIN,
            22.0,
            None,
        );
        let b = bypass(Flow::Wide, &wide.rects, 2, 3, 90.0, 1.5).unwrap();
        assert!(b.pill.x >= wide.rects[2].x && b.pill.right() <= wide.rects[3].right());
        assert!(b.pill.y < wide.rects[2].y);
        // A wrap between SBX and the EQ: no bypass.
        let wrapped = arrange(
            Flow::Wide,
            6,
            Rect::new(0.0, 0.0, 520.0, 0.0),
            140.0,
            0.0,
            None,
        );
        assert!(wrapped.rects[2].y != wrapped.rects[3].y);
        assert!(bypass(Flow::Wide, &wrapped.rects, 2, 3, 90.0, 1.5).is_none());
        // A column: the rail and its button are right of SBX, inside the width.
        let area = Rect::new(20.0, 0.0, 400.0, 0.0);
        let col = arrange(Flow::Column, 6, area, 140.0, 0.0, Some((2, 106.0)));
        let b = bypass(Flow::Column, &col.rects, 2, 3, 90.0, 1.5).unwrap();
        assert!(b.pill.x >= col.rects[2].right());
        assert!(b.pill.right() <= area.right() + 0.01);
        assert!((b.pill.cy() - col.rects[2].cy()).abs() < 0.01);
        assert!(b.bars.iter().all(|r| r.right() <= area.right() + 2.0));
    }

    fn connected(mut m: Model) -> Model {
        m.conn = Conn::Connected;
        m
    }

    #[test]
    fn the_switches_and_the_direct_button_write_through_the_pages_settings_in_both_layouts() {
        let m = connected(Sample::Live.model());
        for width in [480.0, 640.0, 729.0, 760.0, 1000.0] {
            let (hits, _) = draw(&m, width);
            let mut seen = 0;
            for (hit, r) in hits.iter() {
                if let Hit::Set(s, v) = hit {
                    // The region is what a click on its middle reaches, at least 24 high.
                    assert_eq!(hit_at(&hits, r), Some(hit), "{width}: {s:?}");
                    assert!(r.h >= 24.0 - 0.01, "{width}: {s:?} is {} high", r.h);
                    assert!(r.x >= 0.0 && r.right() <= width, "{width}: {s:?} sideways");
                    seen += 1;
                    match s {
                        Setting::Sbx | Setting::Eq | Setting::VoiceClarity => {
                            assert_eq!(v, Val::On(true), "{s:?}")
                        }
                        // Direct mode is on: the button switches it off.
                        Setting::DirectMode => assert_eq!(v, Val::On(false)),
                        other => panic!("{other:?}"),
                    }
                }
            }
            // SBX, Equalizer, Voice Clarity and the Direct mode button. Lighting has no colour yet: inert.
            assert_eq!(seen, 4, "{width}");
        }
    }

    #[test]
    fn a_stage_without_a_switch_opens_its_page_and_the_switch_beats_it() {
        let m = connected(Sample::Live.model());
        let (hits, _) = draw(&m, 900.0);
        let sbx = hits.rect_of(Hit::Nav(Page::Sbx)).unwrap();
        // The middle of the stage opens SBX; its switch, at the right of the title row, does not.
        assert_eq!(
            hits.at(sbx.x + 20.0, sbx.y + 45.0),
            Some(Hit::Nav(Page::Sbx))
        );
        assert_eq!(
            hits.at(sbx.right() - 12.0 - 17.0, sbx.y + NODE_H - 20.0),
            Some(Hit::Set(Setting::Sbx, Val::On(true)))
        );
    }

    #[test]
    fn the_controls_are_inert_while_the_g6_is_away_or_not_read() {
        for m in [Sample::Away.model(), Sample::Reading.model()] {
            let (hits, _) = draw(&m, 640.0);
            assert!(
                hits.iter().all(|(h, _)| !matches!(h, Hit::Set(..))),
                "a switch writes with no G6"
            );
            assert!(hits.iter().any(|(h, _)| matches!(h, Hit::Inert(_))));
            // The stages still open their pages.
            assert!(hits.rect_of(Hit::Nav(Page::Equalizer)).is_some());
        }
    }

    #[test]
    fn a_pending_write_shows_on_the_switch_and_flips_the_next_click() {
        // The model the frame gets has the desk's pending value laid over the status: the switch is then on, and a
        // click asks for off.
        let mut m = connected(Sample::Live.model());
        m.status.eq_enabled = Some(true);
        let (hits, _) = draw(&m, 900.0);
        assert!(
            hits.iter()
                .any(|(h, _)| h == Hit::Set(Setting::Eq, Val::On(false)))
        );
    }

    #[test]
    fn the_column_layout_fits_and_is_taller_than_the_wide_one() {
        let m = connected(Sample::Busy.model());
        let (hits, narrow_h) = draw(&m, 500.0);
        let (_, wide_h) = draw(&m, 1000.0);
        assert!(narrow_h > wide_h);
        for (h, r) in hits.iter() {
            assert!(r.x >= 0.0 && r.right() <= 500.0, "{h:?} {r:?}");
        }
    }
}
