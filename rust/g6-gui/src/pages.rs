//! The cards of each page, from the device state (with the values still on their way drawn over it). A control the
//! CLI can write is bound to its setting; the rest are inert with the reason (`kit::Why`).
//!
//! A value the G6 did not give shows as "—", a choice with no answer has nothing chosen, and a slider with no
//! value has its groove alone.

use std::time::Instant;

use g6_proto::effects::Effect;
use g6_proto::equalizer::{EQ_BAND_FREQS, EQ_DB_MAX, EQ_DB_MIN};
use g6_proto::status::DeviceStatus;
use g6_proto::types::SbxEffect;
use mdshared_ui::gfx::{Face, Painter, Rect, Rgb, mix};
use mdshared_ui::glyph;
use mdshared_ui::meter::{LevelMeter, draw_meter};

use crate::facts::{self, DASH};
use crate::icons;
use crate::intent::{self, SWATCHES, Setting, Val};
use crate::kit::{
    self, Bind, Card, Ctl, Draw, Env, Hit, Item, Part, Tone, Why, dd, dimmed, live_seg, row, seg,
    seg_sm, value,
};
use crate::levels::{Meters, NO_METER};
use crate::model::{Conn, MONITORING, MixerView, Model, Page, RECORDING, Strip};
use crate::prefs::{Prefs, Theme};
use mdshared_app::backdrop::Backdrop;
use mdshared_ui::corners::Corners;

fn frac(level: Option<i64>, max: f32) -> Option<f32> {
    level.map(|v| (v as f32 / max).clamp(0.0, 1.0))
}

fn live(s: Setting) -> Bind {
    Bind::Live(s)
}

/// A Windows strip control that is live only when Windows gave the value it would write.
fn mixer_volume_bind(present: Option<u8>, s: Setting) -> Bind {
    if present.is_some() {
        Bind::Live(s)
    } else {
        Bind::Off(Why::NoEndpoint)
    }
}

fn mixer_mute_bind(present: Option<bool>, s: Setting) -> Bind {
    if present.is_some() {
        Bind::Live(s)
    } else {
        Bind::Off(Why::NoEndpoint)
    }
}

fn toggle_row(label: &str, on: Option<bool>, bind: Bind) -> kit::RowSpec {
    row(label, Ctl::Toggle(on, bind))
}

fn percent_slider(level: Option<i64>, bind: Bind) -> Ctl {
    Ctl::Slider {
        frac: frac(level, 100.0),
        reading: facts::percent(level),
        from_middle: false,
        bind,
    }
}

/// A banner above a page: why part of it is out of use.
pub struct Notice {
    pub warn: bool,
    pub text: String,
}

pub fn notices(page: Page, m: &Model) -> Vec<Notice> {
    let mut out = Vec::new();
    if page == Page::Sbx {
        if m.direct() {
            out.push(Notice {
                warn: true,
                text: "Direct mode is on: SBX and Scout Mode are bypassed.".into(),
            });
        } else if m.status.sbx_enabled == Some(false) {
            out.push(Notice {
                warn: false,
                text: if m.status.scout_mode == Some(true) {
                    "Scout Mode is on, so SBX is off and the effects below are not applied.".into()
                } else {
                    "SBX is off: the effects below are not applied.".into()
                },
            });
        }
    }
    out
}

/// The badges at the right of a page's title.
pub fn tags(page: Page, m: &Model) -> Vec<(String, Tone)> {
    let mut out = Vec::new();
    // The values are the last ones read, not this run's: say so quietly, with no banner over the page.
    if m.conn == Conn::Cached {
        out.push(("Reading…".into(), Tone::Quiet));
    }
    let s = &m.status;
    match page {
        Page::Sbx => {
            if s.direct_mode == Some(true) {
                out.push(("DIRECT".into(), Tone::Lit));
            }
            if s.sbx_enabled == Some(true) {
                out.push(("SBX".into(), Tone::Lit));
            }
            if s.scout_mode == Some(true) {
                out.push(("SCOUT".into(), Tone::Lit));
            }
        }
        Page::Equalizer if s.eq_enabled == Some(true) => out.push(("ON".into(), Tone::Lit)),
        Page::Playback if s.direct_mode == Some(true) => out.push(("DIRECT".into(), Tone::Lit)),
        _ => {}
    }
    out
}

/// The cards of a page. The signal chain isn't made of cards: see [`draw_chain`]. `meters` is the live playback
/// level (Windows only); without a source the Mixer's strips say so rather than show a level.
pub fn cards(
    page: Page,
    m: &Model,
    prefs: &Prefs,
    meters: &Meters,
    now: Instant,
) -> Vec<Card<'static>> {
    match page {
        Page::Sbx => sbx(m),
        Page::Equalizer => equalizer(m),
        Page::Playback => playback(m),
        Page::Mixer => mixer(m, meters, now),
        Page::Microphone => microphone(m),
        Page::Lighting => lighting(m),
        Page::Settings => settings(m, prefs),
        Page::Chain => Vec::new(),
    }
}

// ---- SBX ---------------------------------------------------------------------------------------

const EFFECTS: [(SbxEffect, &str, &str); 5] = [
    (SbxEffect::Surround, "Surround", "Widens the sound stage."),
    (
        SbxEffect::Crystalizer,
        "Crystalizer",
        "Brings back detail in compressed music.",
    ),
    (SbxEffect::Bass, "Bass", "Adds weight to low notes."),
    (
        SbxEffect::SmartVolume,
        "Smart Volume",
        "Evens out loud and quiet parts.",
    ),
    (
        SbxEffect::DialogPlus,
        "Dialog+",
        "Lifts voices over the background.",
    ),
];

fn sbx(m: &Model) -> Vec<Card<'static>> {
    let s = &m.status;
    let bypassed = m.direct();
    let mut out = vec![
        Card::new(
            "Processing mode",
            vec![
                toggle_row("SBX", s.sbx_enabled, live(Setting::Sbx))
                    .help("Master switch for the five effects below. Turns Scout Mode off.")
                    .item(),
                toggle_row("Scout Mode", s.scout_mode, live(Setting::ScoutMode))
                    .help("Makes footsteps and quiet cues easier to hear. Turns SBX off.")
                    .item(),
            ],
        )
        .span()
        .off(bypassed),
    ];
    let effects_off = bypassed || s.sbx_enabled == Some(false);
    for (i, (effect, name, help)) in EFFECTS.into_iter().enumerate() {
        let st = s.sbx_effect(effect);
        let i = i as u8;
        let mut items = vec![
            row(
                "",
                percent_slider(st.and_then(|e| e.level), live(Setting::EffectLevel(i))),
            )
            .item(),
        ];
        if effect == SbxEffect::SmartVolume {
            let sel = facts::index_of(&facts::SMART_MODES, s.smart_volume_mode.as_deref());
            items.push(
                row(
                    "Mode",
                    seg_sm(&facts::SMART_MODES, sel, live(Setting::SmartMode)),
                )
                .help("The command line writes Loud and Night; Normal is read only.")
                .item(),
            );
        }
        items.push(Item::Note(help.into()));
        out.push(
            Card::new(name, items)
                .head(st.and_then(|e| e.enabled), live(Setting::EffectOn(i)))
                .off(effects_off),
        );
    }
    out
}

// ---- Equalizer ---------------------------------------------------------------------------------

fn equalizer(m: &Model) -> Vec<Card<'static>> {
    let s = &m.status;
    let curve = facts::eq_curve(s);
    let preset = match (curve, facts::eq_preset_name(s)) {
        (None, _) => DASH.to_string(),
        (Some(_), Some(name)) => name.to_string(),
        (Some(_), None) => "Custom".to_string(),
    };
    let which = s.output.clone().unwrap_or_else(|| "current".into());
    let on = s.eq_enabled;
    let bands = s.eq_bands_db.unwrap_or([None; 10]);
    let pre = s.eq_preamp_db;
    let off = on == Some(false);
    let preset_bind = if facts::output_of(s).is_some() {
        live(Setting::EqPreset)
    } else {
        Bind::Off(Why::NoOutput)
    };
    let preset_row = row("Preset", dd(preset, &[], preset_bind))
        .help(&format!(
            "A preset has one curve per output. This is its {which} curve."
        ))
        .item();
    let curve_part = Part::Draw(Draw {
        h: 150.0,
        f: Box::new(move |p, env, r| eq_curve(p, env, r, pre, bands, off)),
    });
    let bands_part = Part::Draw(Draw {
        h: 210.0,
        f: Box::new(move |p, env, r| eq_bands(p, env, r, pre, bands, off)),
    });
    vec![
        Card::new("Equalizer", vec![preset_row])
            .head(on, live(Setting::Eq))
            .span()
            .then(curve_part)
            .then(bands_part),
    ]
}

fn db_frac(v: f64) -> f32 {
    ((v - EQ_DB_MIN) / (EQ_DB_MAX - EQ_DB_MIN)).clamp(0.0, 1.0) as f32
}

fn eq_curve(
    p: &mut Painter,
    env: &mut Env,
    r: Rect,
    pre: Option<f64>,
    bands: [Option<f64>; 10],
    off: bool,
) {
    let pal = env.pal;
    let dim = if off { dimmed(&pal, pal.popup) } else { pal };
    let line = if off { dim.muted } else { pal.accent };
    let area = eq_plot(r);
    p.frame(area, 6.0, pal.field, pal.popup_line);
    let px = p.px().max(1.0);
    for db in [-12.0, -6.0, 0.0, 6.0, 12.0] {
        let y = handle_y(area, db);
        let c = if db == 0.0 {
            pal.popup_line
        } else {
            mix(pal.field, pal.popup_line, 0.5)
        };
        p.fill(Rect::new(area.x + 1.0, y, area.w - 2.0, px), c);
        let label = if db > 0.0 {
            format!("+{db:.0}")
        } else {
            format!("{db:.0}")
        };
        p.text_right(Face::Ui, 10.5, area.x - 6.0, y, &label, dim.muted);
    }
    let pts: Vec<Option<(f32, f32)>> = bands
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let x = handle_x(area, i);
            b.map(|v| (x, handle_y(area, v + pre.unwrap_or(0.0))))
        })
        .collect();
    let old = p.clip(area.inset(1.0));
    for w in pts.windows(2) {
        if let [Some(a), Some(b)] = w {
            segment(p, *a, *b, 1.0, line);
        }
    }
    for (i, pt) in pts.iter().enumerate() {
        let Some(pt) = pt else { continue };
        let held = env.held(live(Setting::EqBand(i as u8)));
        let (ring, dot) = if held { (7.0, 5.5) } else { (5.5, 4.0) };
        p.rbox(
            Rect::new(pt.0 - ring, pt.1 - ring, ring * 2.0, ring * 2.0),
            ring,
            pal.field,
        );
        p.rbox(
            Rect::new(pt.0 - dot, pt.1 - dot, dot * 2.0, dot * 2.0),
            dot,
            line,
        );
    }
    p.restore(old);
    // Each band's handle can be dragged up and down: its column is the region, and the press takes it only near
    // the handle (see `App::grab_handle`). A band that can't be changed says why over its column, as its slider does.
    for (i, b) in bands.iter().enumerate() {
        let col = handle_column(area, i);
        let hit = match (env.gate(live(Setting::EqBand(i as u8))), b) {
            (Ok(s), Some(_)) => Hit::Handle(s),
            (Ok(_), None) => Hit::Inert(Why::NotRead),
            (Err(why), _) => Hit::Inert(why),
        };
        if let Hit::Handle(_) = hit {
            // The scrolled view cuts the region; the press needs the plot as drawn.
            env.hits.add_whole(hit, col);
        }
        env.hits.add(hit, col);
    }
}

/// The plot of the curve inside the card's drawing rectangle.
pub fn eq_plot(r: Rect) -> Rect {
    Rect::new(r.x + 34.0, r.y + 8.0, r.w - 34.0 - 4.0, r.h - 16.0)
}

/// How far the handles' centres stand in from the plot's top and bottom.
pub const HANDLE_INSET: f32 = 4.0;

fn handle_x(area: Rect, band: usize) -> f32 {
    area.x + 20.0 + (area.w - 40.0) * band as f32 / 9.0
}

/// The height of a handle at `db` (the band plus the preamp), clamped to the plot's range.
pub fn handle_y(area: Rect, db: f64) -> f32 {
    area.bottom() - HANDLE_INSET - db_frac(db) * (area.h - 2.0 * HANDLE_INSET)
}

/// The region of a band's handle: the plot's full height around the handle's x. Its top and height are the plot's,
/// which [`handle_track`] reads back.
pub fn handle_column(area: Rect, band: usize) -> Rect {
    let x = handle_x(area, band);
    Rect::new(x - 12.0, area.y, 24.0, area.h)
}

/// The rectangle for the toolkit's upright slider (whose thumb is 18 px, so its rectangle is 9 px longer than the
/// handle's travel at each end) that maps a pointer height in `column` to the band's own dB: the handles show band
/// plus preamp, so the travel is moved by the preamp's share of the range.
pub fn handle_track(column: Rect, pre: f64) -> Rect {
    let travel = column.h - 2.0 * HANDLE_INSET;
    let shift = (pre / (EQ_DB_MAX - EQ_DB_MIN)) as f32 * travel;
    Rect::new(
        column.x,
        column.y + HANDLE_INSET - 9.0 - shift,
        column.w,
        travel + 18.0,
    )
}

/// A line segment of width `2 * half`, as a filled quad.
fn segment(p: &mut Painter, a: (f32, f32), b: (f32, f32), half: f32, c: Rgb) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx.hypot(dy).max(0.001);
    let (nx, ny) = (-dy / len * half, dx / len * half);
    p.polygon(
        &[
            (a.0 + nx, a.1 + ny),
            (b.0 + nx, b.1 + ny),
            (b.0 - nx, b.1 - ny),
            (a.0 - nx, a.1 - ny),
        ],
        c,
    );
}

pub fn vslider(
    p: &mut Painter,
    pal: &mdshared_ui::theme::Palette,
    r: Rect,
    frac: Option<f32>,
    from_middle: bool,
    ground: Rgb,
) {
    let (y0, y1) = (r.y + 7.0, r.bottom() - 7.0);
    let groove = Rect::new(r.cx() - 2.0, y0, 4.0, (y1 - y0).max(0.0));
    p.frame(groove, 2.0, pal.field, mix(pal.muted, ground, 0.55));
    let Some(f) = frac else { return };
    let ky = y1 - f.clamp(0.0, 1.0) * (y1 - y0);
    let from = if from_middle { (y0 + y1) / 2.0 } else { y1 };
    let (a, b) = if ky <= from { (ky, from) } else { (from, ky) };
    if b - a > 0.5 {
        p.rbox(Rect::new(groove.x, a, groove.w, b - a), 2.0, pal.accent);
    }
    p.rbox(Rect::new(r.cx() - 9.0, ky - 9.0, 18.0, 18.0), 9.0, ground);
    p.rbox(
        Rect::new(r.cx() - 7.0, ky - 7.0, 14.0, 14.0),
        7.0,
        pal.accent,
    );
}

fn eq_bands(
    p: &mut Painter,
    env: &mut Env,
    r: Rect,
    pre: Option<f64>,
    bands: [Option<f64>; 10],
    off: bool,
) {
    let pal = env.pal;
    let dim = if off { dimmed(&pal, pal.popup) } else { pal };
    let labels = facts::band_labels();
    let n = 11;
    let col_w = r.w / n as f32;
    for i in 0..n {
        let x = r.x + col_w * i as f32;
        let (name, v) = if i == 0 {
            ("Pre".to_string(), pre)
        } else {
            (labels[i - 1].clone(), bands[i - 1])
        };
        let col = Rect::new(x, r.y, col_w, r.h);
        p.text_center(
            Face::Ui,
            11.0,
            Rect::new(col.x, col.y, col.w, 18.0),
            &name,
            dim.muted,
        );
        let setting = if i == 0 {
            Setting::EqPreamp
        } else {
            Setting::EqBand((i - 1) as u8)
        };
        let bind = live(setting);
        let held = env.held(bind);
        let frac = env.glide(v.map(db_frac), held);
        let track = Rect::new(col.x, col.y + 18.0, col.w, col.h - 18.0 - 20.0);
        vslider(p, &dim, track, frac, true, pal.popup);
        let hit = match (env.gate(bind), frac) {
            (Ok(s), Some(_)) => Hit::Slide(s),
            (Ok(_), None) => Hit::Inert(Why::NotRead),
            (Err(why), _) => Hit::Inert(why),
        };
        env.hits.add(hit, track);
        let text = v.map_or(DASH.to_string(), facts::db_short);
        p.text_center(
            Face::Ui,
            11.0,
            Rect::new(col.x, col.bottom() - 20.0, col.w, 20.0),
            &text,
            dim.text,
        );
        if i == 0 {
            let px = p.px().max(1.0);
            p.fill(
                Rect::new(col.right() - px, col.y + 22.0, px, col.h - 28.0),
                pal.popup_line,
            );
        }
    }
    debug_assert_eq!(EQ_BAND_FREQS.len(), 10);
}

/// What the speaker setup rows say about where their selection comes from.
fn layout_note(m: &Model) -> String {
    let layout = m.mixer.as_ref().and_then(|v| v.speaker_layout.as_deref());
    match layout {
        Some(l) if m.mixer.as_ref().and_then(MixerView::layout_index).is_none() => {
            format!("Kept per output. Windows has the output set to {l}, which is none of these.")
        }
        Some(_) => "Kept per output. The choice shown is the one Windows has for the output in use; the other output's isn't read.".into(),
        None => "Kept per output. The speaker setup is read from Windows; it isn't known here, so none is chosen.".into(),
    }
}

// ---- Playback and decoder ----------------------------------------------------------------------

fn playback(m: &Model) -> Vec<Card<'static>> {
    let s = &m.status;
    let out_idx = facts::output_index(s);
    // Windows' speaker setup belongs to the output in use; the other output's isn't read.
    let layout_now = m.mixer.as_ref().and_then(MixerView::layout_index);
    let layout_row = |i: usize| {
        let name = facts::OUTPUTS[i];
        let r = row(
            name,
            seg(
                &facts::LAYOUTS,
                if out_idx == Some(i) { layout_now } else { None },
                Bind::Off(Why::SpeakerSetup),
            ),
        );
        if out_idx == Some(i) {
            r.badge("In use", Tone::Quiet)
        } else {
            r
        }
        .item()
    };
    let dec = facts::index_of(&facts::DECODER_MODES, s.decoder_mode.as_deref());
    let master = m.mixer.as_ref().map(|x| x.master);
    let vol_bind = mixer_volume_bind(master.and_then(|s| s.volume), Setting::MasterVolume);
    let mute_bind = mixer_mute_bind(master.and_then(|s| s.muted), Setting::MasterMute);
    let unreported = |v: Option<String>| {
        v.unwrap_or_else(|| {
            if m.direct() {
                facts::NOT_REPORTED.into()
            } else {
                DASH.into()
            }
        })
    };
    let filter = unreported(facts::filter_label(s));
    let mut decoder = vec![
        row(
            "Dynamic range",
            seg(&facts::DECODER_MODES, dec, live(Setting::DecoderMode)),
        )
        .help("For Dolby Digital input.")
        .item(),
        row(
            "DAC filter",
            dd(filter, &facts::filter_labels(), live(Setting::DacFilter)),
        )
        .item(),
    ];
    if m.direct() && (s.decoder_mode.is_none() || s.dac_filter.is_none()) {
        decoder.push(Item::Note(
            "The G6 reports no decoder mode or filter while Direct mode is on, so none is shown."
                .into(),
        ));
    }
    vec![
        Card::new(
            "Output",
            vec![
                row("Output", seg(&facts::OUTPUTS, out_idx, live(Setting::Output))).help("Keeps the volume.").item(),
                row(
                    "Volume",
                    Ctl::Slider {
                        frac: master.and_then(|x| x.volume).map(|v| f32::from(v) / 100.0),
                        reading: master.and_then(|x| x.volume).map_or(DASH.into(), |v| v.to_string()),
                        from_middle: false,
                        bind: vol_bind,
                    },
                )
                .item(),
                row("Mute", Ctl::Toggle(master.and_then(|x| x.muted), mute_bind)).item(),
                Item::Sub("Speaker setup".into()),
                layout_row(0),
                layout_row(1),
                Item::Note(layout_note(m)),
            ],
        ),
        Card::new("Decoder", decoder),
        Card::new(
            "Signal path",
            vec![
                toggle_row("Direct mode", s.direct_mode, live(Setting::DirectMode))
                    .help("The shortest path to the DAC. Turns off SBX, Scout Mode and SPDIF-Out Direct.")
                    .item(),
                toggle_row("SPDIF-Out Direct", s.spdif_direct, live(Setting::SpdifDirect))
                    .help("Passes the stream to the optical output untouched. Turns off Direct mode.")
                    .item(),
                toggle_row("Headphone virtualization to Line Out", s.line_out_headphone_virtualization, live(Setting::LineOutVirt))
                    .help("For Line Out: the Speakers output.")
                    .item(),
            ],
        )
        .span(),
    ]
}

// ---- Mixer -------------------------------------------------------------------------------------

/// A strip of a mixer group: its name, what Windows says, and what its fader and Mute button write.
type MixStrip = (String, Option<Strip>, Bind, Bind);

fn mixer(m: &Model, meters: &Meters, now: Instant) -> Vec<Card<'static>> {
    let s = &m.status;
    let mx = m.mixer.clone();
    let strip_of = |f: &dyn Fn(&MixerView) -> Strip| mx.as_ref().map(f);
    let mon: Vec<MixStrip> = (0..4)
        .map(|i| {
            let st = strip_of(&|v| v.monitoring[i]);
            // The fader has a position only where Windows reports the part's range; then its level can be set.
            let level = match (st.and_then(|x| x.db_range), st.and_then(|x| x.db)) {
                (Some(_), _) => Bind::Live(Setting::MonitoringLevel(i as u8)),
                (None, Some(_)) => Bind::Off(Why::NoRange),
                (None, None) => Bind::Off(Why::NoEndpoint),
            };
            let mute = match st.and_then(|x| x.muted) {
                Some(_) => Bind::Live(Setting::MonitoringMute(i as u8)),
                None => Bind::Off(Why::NoEndpoint),
            };
            (MONITORING[i].to_string(), st, level, mute)
        })
        .collect();
    let rec: Vec<MixStrip> = (0..5)
        .map(|i| {
            let st = strip_of(&|v| v.recording[i]);
            let vol =
                mixer_volume_bind(st.and_then(|x| x.volume), Setting::RecordingVolume(i as u8));
            let mute = mixer_mute_bind(st.and_then(|x| x.muted), Setting::RecordingMute(i as u8));
            (RECORDING[i].to_string(), st, vol, mute)
        })
        .collect();
    let master_strip = strip_of(&|v| v.master);
    let master: Vec<MixStrip> = vec![(
        s.output.clone().unwrap_or_else(|| "Playback".into()),
        master_strip,
        mixer_volume_bind(master_strip.and_then(|x| x.volume), Setting::MasterVolume),
        mixer_mute_bind(master_strip.and_then(|x| x.muted), Setting::MasterMute),
    )];
    let mix_muted = mx.as_ref().and_then(|v| v.mix_muted);
    // The live playback level, copied into the strip's drawing: only the Playback strip has a source today. Line In,
    // Mic, SPDIF and What U Hear have no meter yet, so they say so rather than show a fake level.
    let level = meters.source().map(|(l, r)| (l.clone(), r.clone()));
    let group = |title: &str,
                 strips: Vec<MixStrip>,
                 head: Option<Option<bool>>,
                 wide: bool,
                 level: Option<(LevelMeter, LevelMeter)>| {
        let names: Vec<String> = strips.iter().map(|(n, ..)| n.clone()).collect();
        let mut c = Card::new(title, Vec::new()).rack(names.clone(), wide);
        c.parts.clear();
        if let Some(h) = head {
            c = c.head(h, Bind::Off(Why::Windows)).head_label("Mute mix");
        }
        c.then(Part::Draw(Draw {
            h: 0.0,
            f: Box::new(move |p, env, r| {
                let level = level.as_ref().map(|(l, r)| (l, r, now));
                strips_rack(p, env, r, &strips, &names, wide, level)
            }),
        }))
    };
    vec![
        group("Monitoring", mon, None, false, None),
        group("Recording sources", rec, None, false, None),
        group("Playback", master, Some(mix_muted), true, level),
        Card::new(
            "",
            vec![
                Item::Inline(vec![
                    (
                        "Output".into(),
                        seg_sm(&facts::OUTPUTS, facts::output_index(s), live(Setting::Output)),
                    ),
                    (
                        "Speaker setup".into(),
                        seg_sm(
                            &facts::LAYOUTS,
                            mx.as_ref().and_then(MixerView::layout_index),
                            Bind::Off(Why::SpeakerSetup),
                        ),
                    ),
                    (
                        "Mic boost (dB)".into(),
                        seg_sm(&facts::MIC_BOOSTS, facts::mic_boost_index(s), live(Setting::MicBoost)),
                    ),
                    (
                        "Direct mode".into(),
                        Ctl::Toggle(s.direct_mode, live(Setting::DirectMode)),
                    ),
                ]),
                Item::Note(if m.mixer.is_some() {
                    "Levels and mutes are Windows' own (Core Audio) and are written from here. Monitoring strips have a fader only where Windows reports the part's range.".into()
                } else {
                    "Windows gave no mixer, so every strip shows —. Levels and mutes are Windows' own (Core Audio).".into()
                }),
            ],
        )
        .span(),
    ]
}

/// How tall the words on a strip without a level are, logical px.
const NO_METER_H: f32 = 14.0;

/// A group's channel strips (the mockup's `.strips`): name, meter and fader, reading, Mute. Left aligned, each as wide
/// as the widest name needs on one line. A `level` (left, right, the frame's time) is the live playback meter; without
/// it the strip's tracks stay flat and say [`NO_METER`].
fn strips_rack(
    p: &mut Painter,
    env: &mut Env,
    r: Rect,
    strips: &[MixStrip],
    names: &[String],
    wide: bool,
    level: Option<(&LevelMeter, &LevelMeter, Instant)>,
) {
    let pal = env.pal;
    let w = kit::strip_w(p, names, wide);
    for (i, (name, st, fader_bind, mute_bind)) in strips.iter().enumerate() {
        let col = Rect::new(r.x + w * i as f32, r.y, w, r.h);
        if i > 0 {
            let px = p.px().max(1.0);
            p.fill(Rect::new(col.x, col.y, px, col.h), pal.popup_line);
        }
        // The name, on one line, in 28 px.
        p.text_center(
            Face::Ui,
            kit::SIZE_SMALL,
            Rect::new(col.x, col.y, w, 28.0),
            name,
            pal.text,
        );
        // Meter and fader, then the reading and Mute. The live level takes the place of the flat tracks; with no
        // source they stay flat and say so under themselves.
        let btn_h = 24.0;
        let val_h = if wide { 24.0 } else { 18.0 };
        let fd = Rect::new(
            col.x,
            col.y + 34.0,
            w,
            col.h - 34.0 - 6.0 - val_h - 6.0 - btn_h,
        );
        let meter_w = 5.0;
        let fader_w = 28.0;
        let gap = 5.0;
        let stereo: usize = if wide { 2 } else { 1 };
        let span_w = meter_w * stereo as f32 + gap * stereo as f32 + fader_w;
        let mut x = fd.x + (w - span_w) / 2.0;
        let meter_h = fd.h - 14.0 - if level.is_none() { NO_METER_H } else { 0.0 };
        for i in 0..stereo {
            let track = Rect::new(x, fd.y + 7.0, meter_w, meter_h);
            match level {
                Some((left, right, at)) => {
                    let meter = if i == 0 { left } else { right };
                    draw_meter(p, &pal, track, meter, at, true);
                }
                None => p.frame(track, 2.0, pal.field, pal.popup_line),
            }
            x += meter_w + gap;
        }
        if level.is_none() {
            p.text_center(
                Face::Ui,
                kit::SIZE_SMALL,
                Rect::new(col.x, fd.bottom() - 7.0 - NO_METER_H, w, NO_METER_H),
                NO_METER,
                pal.faint,
            );
        }
        let vol = st.and_then(|s| s.volume);
        let db = st.and_then(|s| s.db);
        // A percent strip's fader is its volume; a monitoring strip's is its dB within the range Windows reported.
        let frac = match (vol, db, st.and_then(|s| s.db_range)) {
            (Some(v), _, _) => Some(f32::from(v) / 100.0),
            (None, Some(d), Some(range)) => Some(g6_osaudio::db_fraction(d, range)),
            _ => None,
        };
        let held = env.held(*fader_bind);
        let frac = env.glide(frac, held);
        // The fader stops above the "no meter" line, so no groove runs through the words.
        let fader_h = fd.h - if level.is_none() { NO_METER_H } else { 0.0 };
        vslider(
            p,
            &pal,
            Rect::new(x, fd.y, fader_w, fader_h),
            frac,
            false,
            pal.popup,
        );
        let fader_hit = match env.gate(*fader_bind) {
            Err(why) => Hit::Inert(why),
            Ok(strip) if frac.is_some() => Hit::Slide(strip),
            Ok(_) => Hit::Inert(Why::NotRead),
        };
        env.hits.add(fader_hit, Rect::new(x, fd.y, fader_w, fd.h));
        let reading = match (vol, db) {
            (Some(v), _) => v.to_string(),
            (None, Some(d)) => facts::db_short(d),
            (None, None) => DASH.to_string(),
        };
        let (face, size) = if wide {
            (Face::Semibold, 17.0)
        } else {
            (Face::Ui, kit::SIZE_VALUE)
        };
        p.text_center(
            face,
            size,
            Rect::new(col.x, fd.bottom() + 6.0, w, val_h),
            &reading,
            pal.text,
        );
        let muted = st.and_then(|s| s.muted);
        let btn = Rect::new(col.x + (w - 46.0) / 2.0, col.bottom() - btn_h, 46.0, btn_h);
        let (fill, edge, ink) = if muted == Some(true) {
            (pal.warn_bg, pal.warn, pal.warn)
        } else {
            (mix(pal.popup, pal.text, 0.04), pal.popup_line, pal.muted)
        };
        p.frame(btn, 5.0, fill, edge);
        p.text_center(Face::Semibold, 11.0, btn, "Mute", ink);
        let mute_hit = match (env.gate(*mute_bind), muted) {
            (Err(why), _) => Hit::Inert(why),
            (Ok(_), Some(m)) => Hit::Set(mute_bind_setting(*mute_bind), Val::On(!m)),
            (Ok(_), None) => Hit::Inert(Why::NotRead),
        };
        env.hits.add(mute_hit, btn);
    }
}

/// The setting of a bound control. A strip's Mute region is only ever made from a `Live` binding.
fn mute_bind_setting(bind: Bind) -> Setting {
    match bind {
        Bind::Live(s) => s,
        Bind::Off(_) => unreachable!("a mute region is only made for a live binding"),
    }
}

fn strip_slider(st: Option<Strip>, bind: Bind) -> Ctl {
    let v = st.and_then(|s| s.volume);
    Ctl::Slider {
        frac: v.map(|v| f32::from(v) / 100.0),
        reading: v.map_or(DASH.into(), |v| v.to_string()),
        from_middle: false,
        bind,
    }
}

/// A monitoring level is in dB; its slider has a position only where Windows reports the part's range.
fn db_slider(st: Option<Strip>, bind: Bind) -> Ctl {
    Ctl::Slider {
        frac: st
            .and_then(|s| s.db.zip(s.db_range))
            .map(|(d, r)| g6_osaudio::db_fraction(d, r)),
        reading: st.and_then(|s| s.db).map_or(DASH.into(), facts::db),
        from_middle: false,
        bind,
    }
}

// ---- Microphone --------------------------------------------------------------------------------

fn microphone(m: &Model) -> Vec<Card<'static>> {
    let s = &m.status;
    let rec = s.recording.unwrap_or_default();
    let vc_off = s.voice_clarity == Some(false);
    let mic_eq = rec.mic_eq;
    let rec_mic = m.mixer.as_ref().map(|v| v.recording[1]);
    let mon_mic = m.mixer.as_ref().map(|v| v.monitoring[1]);
    let rec_vol = mixer_volume_bind(rec_mic.and_then(|s| s.volume), Setting::RecordingVolume(1));
    let rec_mute = mixer_mute_bind(rec_mic.and_then(|s| s.muted), Setting::RecordingMute(1));
    let mon_mute = mixer_mute_bind(mon_mic.and_then(|s| s.muted), Setting::MonitoringMute(1));
    let mon_level = match (mon_mic.and_then(|s| s.db_range), mon_mic.and_then(|s| s.db)) {
        (Some(_), _) => Bind::Live(Setting::MonitoringLevel(1)),
        (None, Some(_)) => Bind::Off(Why::NoRange),
        (None, None) => Bind::Off(Why::NoEndpoint),
    };
    let mut preset_row = row(
        "Mic EQ preset",
        dd(
            facts::mic_eq_label(s).unwrap_or_else(|| DASH.into()),
            &facts::MIC_EQ_LABELS,
            live(Setting::MicEqPreset),
        ),
    )
    .child();
    if mic_eq == Some(false) {
        preset_row = preset_row.help("Needs Mic EQ.");
    }
    vec![
        Card::new(
            "Microphone",
            vec![
                row("Mic boost (dB)", seg(&facts::MIC_BOOSTS, facts::mic_boost_index(s), live(Setting::MicBoost))).item(),
                row("Recording volume", strip_slider(rec_mic, rec_vol)).item(),
                toggle_row("Mute recording", rec_mic.and_then(|s| s.muted), rec_mute).item(),
                row("Monitoring volume", db_slider(mon_mic, mon_level)).item(),
                toggle_row("Mute monitoring", mon_mic.and_then(|s| s.muted), mon_mute).item(),
                Item::Note("Monitoring plays the microphone back on the output. Volumes and mutes are Windows' (the External Mic) and are written from here; they show — when Windows gave none, and the monitoring fader appears only where Windows reports the level range.".into()),
            ],
        ),
        Card::new(
            "Voice Clarity",
            vec![
                row(
                    "Noise reduction",
                    Ctl::Slider {
                        frac: frac(rec.noise_reduction_level, 100.0),
                        reading: facts::percent(rec.noise_reduction_level),
                        from_middle: false,
                        bind: live(Setting::NoiseReduction),
                    },
                )
                .item(),
                toggle_row("Acoustic echo cancellation", rec.acoustic_echo_cancellation, live(Setting::Aec)).item(),
                toggle_row("Smart Volume", rec.smart_volume, live(Setting::MicSmartVolume)).item(),
                toggle_row("Mic EQ", mic_eq, live(Setting::MicEq)).item(),
                preset_row.item(),
            ],
        )
        .head(s.voice_clarity, live(Setting::VoiceClarity))
        .off(vc_off),
    ]
}

// ---- Lighting ----------------------------------------------------------------------------------

fn lighting(m: &Model) -> Vec<Card<'static>> {
    let s = &m.status;
    let on = s.rgb_enabled;
    let ring_on = s.ring_enabled;
    let colour = m.colour;
    let effect = m.effect;
    let hex = colour.map_or(DASH.to_string(), intent::hex_of);
    // Turning the light on sends a colour; with none set from here, there is none to send.
    let head_bind = if on != Some(true) && colour.is_none() {
        Bind::Off(Why::NoColour)
    } else {
        live(Setting::Lighting)
    };
    // Music's colour is the effect's own while it runs; otherwise there is nothing for the switch to change.
    let wheel_bind = if effect == Some(Effect::Music) {
        live(Setting::MusicWheel)
    } else {
        Bind::Off(Why::NeedsMusic)
    };
    let period = effect.map_or(DASH.to_string(), |e| format!("{} s", m.period_of(e)));
    let period_bind = if matches!(effect, Some(Effect::Pulsate | Effect::Cycle)) {
        live(Setting::EffectPeriod)
    } else {
        Bind::Off(Why::NeedsPeriodEffect)
    };
    let quick: Vec<[u8; 3]> = SWATCHES.iter().map(|(_, rgb)| *rgb).collect();
    vec![
        Card::new(
            "Lighting",
            vec![
                row(
                    "Colour",
                    Ctl::Colour {
                        rgb: colour,
                        hex,
                        bind: live(Setting::Colour),
                    },
                )
                .help("Opens a colour picker; the light turns on in the colour picked. The G6 can't be asked which colour it shows, so this is the one set from here.")
                .item(),
                toggle_row("Volume ring light", ring_on, live(Setting::VolumeRing)).help("The LED indicator round the knob.").item(),
                row(
                    "Quick picks",
                    Ctl::Swatches {
                        colours: quick,
                        bind: live(Setting::Colour),
                    },
                )
                .help("Sets the colour at once, without the picker.")
                .item(),
            ],
        )
        .head(on, head_bind)
        .then(Part::Draw(Draw {
            h: 112.0,
            f: Box::new(move |p, env, r| light_ring(p, env, r, on, colour)),
        })),
        Card::new(
            "Effects",
            vec![
                row(
                    "Effect",
                    seg(
                        &intent::EFFECT_LABELS,
                        Some(intent::effect_index(effect)),
                        live(Setting::Effect),
                    ),
                )
                .help("Streamed from this window while it is open; the G6 stores no effect.")
                .item(),
                row("Period", value(period))
                    .help("Seconds for one pulse or colour turn. Each effect starts on its own (2, 6 and 12 s); the G6 has no period of its own.")
                    .item(),
                row(
                    "Speed",
                    seg(&intent::PERIOD_LABELS, None, period_bind),
                )
                .help("Halves or doubles the period of Pulsate or Cycle (the CLI's --lighting-effect-period takes any number above 0). Kept for the next start.")
                .item(),
                toggle_row("Music: cycle colours", Some(m.music_wheel), wheel_bind)
                    .help("Music follows the playback level (Windows), in the wheel's colours or in the colour above.")
                    .item(),
                Item::Note("Host-side effects: they run while this window is open and stop when it closes or a colour (or Off) is chosen; nothing is read back. A running one starts again when the window next opens and finds the G6, until a colour or Off is chosen. While one runs the window skips its quiet re-reads. Music follows the playback level (Windows).".into()),
            ],
        ),
    ]
}

fn light_ring(p: &mut Painter, env: &mut Env, r: Rect, on: Option<bool>, colour: Option<[u8; 3]>) {
    let pal = env.pal;
    let dim = pal;
    let c = (r.x + 56.0, r.cy());
    let disc = if pal.dark {
        [0x2a, 0x2a, 0x2e]
    } else {
        [0x4a, 0x4a, 0x50]
    };
    p.rbox(
        Rect::new(c.0 - 46.0, c.1 - 46.0, 92.0, 92.0),
        46.0,
        [0x18, 0x18, 0x1a],
    );
    p.rbox(Rect::new(c.0 - 40.0, c.1 - 40.0, 80.0, 80.0), 40.0, disc);
    let ring = match (on, colour) {
        (Some(true), Some(c)) => c,
        (Some(true), None) => mix(pal.text, pal.popup, 0.2),
        _ => [0x3a, 0x3a, 0x40],
    };
    p.rbox(Rect::new(c.0 - 35.0, c.1 - 35.0, 70.0, 70.0), 35.0, ring);
    p.rbox(
        Rect::new(c.0 - 30.0, c.1 - 30.0, 60.0, 60.0),
        30.0,
        [0x18, 0x18, 0x1a],
    );
    let text = match (on, colour) {
        (Some(true), Some(_)) => "Lit in the colour set from here.",
        (Some(true), None) => "Lit. The G6 can't be asked which colour it shows.",
        (Some(false), _) => "Off.",
        (None, _) => "State not read.",
    };
    let lines = kit::wrap(p, Face::Ui, 12.0, text, r.w - 120.0);
    for (i, line) in lines.iter().enumerate() {
        let y = c.1 - 8.0 * (lines.len() as f32 - 1.0) + 16.0 * i as f32;
        p.text(Face::Ui, 12.0, r.x + 120.0, y, line, dim.muted, r.w - 120.0);
    }
}

// ---- Settings ----------------------------------------------------------------------------------

fn dl(label: &str, text: impl Into<String>) -> Item {
    row(label, value(text)).item()
}

pub fn device_rows(s: &DeviceStatus) -> Vec<(&'static str, String)> {
    let gone = if s.direct_mode == Some(true) {
        facts::NOT_REPORTED
    } else {
        DASH
    };
    vec![
        (
            "Firmware",
            s.firmware.clone().unwrap_or_else(|| DASH.into()),
        ),
        ("Output", s.output.clone().unwrap_or_else(|| DASH.into())),
        ("Direct mode", facts::on_off(s.direct_mode)),
        ("SPDIF-Out Direct", facts::on_off(s.spdif_direct)),
        (
            "Decoder mode",
            s.decoder_mode.clone().unwrap_or_else(|| gone.into()),
        ),
        (
            "DAC filter",
            facts::filter_label(s).unwrap_or_else(|| gone.into()),
        ),
        ("SBX", facts::on_off(s.sbx_enabled)),
        ("Scout Mode", facts::on_off(s.scout_mode)),
        ("Equalizer", facts::on_off(s.eq_enabled)),
        (
            "Mic boost",
            s.mic_boost_db.map_or(DASH.into(), |d| format!("{d} dB")),
        ),
    ]
}

fn settings(m: &Model, prefs: &Prefs) -> Vec<Card<'static>> {
    let s = &m.status;
    let mut status: Vec<Item> = device_rows(s)
        .into_iter()
        .map(|(l, v)| {
            if l == "Firmware" {
                row(
                    l,
                    Ctl::Value {
                        text: v,
                        mono: true,
                    },
                )
                .item()
            } else {
                dl(l, v)
            }
        })
        .collect();
    status.push(dl("Speaker setup", DASH));
    status.push(dl("Transport", "HID, interface 4"));
    status.push(
        row(
            "Read the status again",
            Ctl::Button {
                label: "Read again".into(),
                hit: Hit::Refresh,
            },
        )
        .item(),
    );
    vec![
        Card::new(
            "Profiles",
            vec![Item::Note(
                "A profile loads many settings onto the G6 at once, so profiles come with the write path. The command line has them today: g6 --profile-save and --profile-load.".into(),
            )],
        ),
        Card::new("Device status", status),
        Card::new("Appearance", appearance_rows(prefs)).span(),
    ]
}

pub fn appearance_rows(prefs: &Prefs) -> Vec<Item> {
    vec![
        row(
            "Theme",
            live_seg(&Theme::LABELS, Some(prefs.theme.index()), Hit::Theme),
        )
        .item(),
        row(
            "Window backdrop",
            live_seg(
                &Backdrop::LABELS,
                Some(prefs.backdrop.index()),
                Hit::Backdrop,
            ),
        )
        .help(Backdrop::HELP)
        .item(),
        row(
            "Window corners",
            live_seg(&Corners::LABELS, Some(prefs.corners.index()), Hit::Corners),
        )
        .help(corners_help())
        .item(),
    ]
}

fn corners_help() -> &'static str {
    mdshared_ui::corners::setting_help()
}

// ---- Signal chain ------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Light {
    Live,
    Idle,
    Off,
}

struct Node {
    title: String,
    sub: String,
    light: Light,
    page: Option<Page>,
    switch: Option<Option<bool>>,
    icon: Option<&'static str>,
    color: Option<Rgb>,
}

fn node(title: &str, sub: impl Into<String>, light: Light, page: Option<Page>) -> Node {
    Node {
        title: title.into(),
        sub: sub.into(),
        light,
        page,
        switch: None,
        icon: None,
        color: None,
    }
}

impl Node {
    fn sw(mut self, on: Option<bool>) -> Node {
        self.switch = Some(on);
        self
    }
    fn icon(mut self, g: &'static str) -> Node {
        self.icon = Some(g);
        self
    }
}

const NODE_H: f32 = 62.0;
const WIRE: f32 = 20.0;
const NODE_MIN: f32 = 120.0;

fn playback_nodes(m: &Model) -> Vec<Node> {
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
        node("SBX", sbx_sub, sbx_light, Some(Page::Sbx)).sw(s.sbx_enabled),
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
        .sw(s.eq_enabled),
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

fn mic_nodes(m: &Model) -> Vec<Node> {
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
        .sw(s.voice_clarity),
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

fn device_nodes(m: &Model) -> Vec<Node> {
    let s = &m.status;
    let mut light = node(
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
    .sw(s.rgb_enabled)
    .icon(icons::BULB);
    light.color = None;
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

/// The signal chain: three lanes of stages. Returns the height used. A lane wraps into more rows when the page is
/// too narrow for it (the column layout under 730 px is step G8).
pub fn draw_chain(p: &mut Painter, env: &mut Env, area: Rect) -> f32 {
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
        y += draw_lane(p, env, Rect::new(area.x, y, area.w, 0.0), nodes, *playback);
        y += 18.0;
    }
    y - area.y - 18.0
}

fn draw_lane(p: &mut Painter, env: &mut Env, area: Rect, nodes: &[Node], playback: bool) -> f32 {
    let pal = env.pal;
    // Every stage is as wide as the widest title needs (with its icon and its lamp or switch) and a good part of the
    // longest second line; the lane wraps into more rows when that many do not fit side by side.
    let mut need = NODE_MIN;
    for n in nodes {
        let tail = if n.switch.is_some() {
            TOGGLE_SMALL.0 + 8.0
        } else {
            18.0
        };
        let head = p.measure(Face::Semibold, 13.0, &n.title)
            + 24.0
            + tail
            + if n.icon.is_some() { 22.0 } else { 0.0 };
        let sub = p.measure(Face::Ui, kit::SIZE_SMALL, &n.sub).min(150.0) + 24.0;
        need = need.max(head).max(sub);
    }
    let need = need.ceil().min(area.w);
    let per_row = (((area.w + WIRE) / (need + WIRE)).floor() as usize).clamp(1, nodes.len());
    // Rows of an even length, not a full row and a stray stage.
    let per_row = nodes.len().div_ceil(nodes.len().div_ceil(per_row));
    let in_row = per_row.min(nodes.len());
    let node_w = ((area.w - WIRE * (in_row - 1) as f32) / in_row as f32)
        .floor()
        .min(need.max(210.0));
    let direct = env.model.direct();
    let mut rows = 0;
    // Positions of SBX's neighbours' wires, for the bypass.
    let mut bypass: Option<(f32, f32, f32)> = None;
    for (i, n) in nodes.iter().enumerate() {
        let (row_i, col) = (i / per_row, i % per_row);
        rows = row_i + 1;
        let x = area.x + col as f32 * (node_w + WIRE);
        let y = area.y + row_i as f32 * (NODE_H + 28.0) + if playback { 22.0 } else { 0.0 };
        let r = Rect::new(x, y, node_w, NODE_H);
        draw_node(p, env, n, r);
        if col > 0 {
            // The wire between this stage and the one before: cold while Direct mode bypasses SBX.
            let cold = playback && direct && (n.title == "SBX" || n.title == "Equalizer");
            let c = if cold {
                pal.popup_line
            } else {
                mix(pal.muted, pal.page, 0.35)
            };
            let px = p.px().max(1.0) * 1.5;
            p.fill(
                Rect::new(x - WIRE + 2.0, y + NODE_H / 2.0 - px / 2.0, WIRE - 4.0, px),
                c,
            );
            p.fill(Rect::new(x - 6.0, y + NODE_H / 2.0 - 3.0, px, 6.0), c);
            if playback && n.title == "SBX" {
                bypass = Some((x - WIRE / 2.0, y, 0.0));
            }
            if playback
                && n.title == "Equalizer"
                && let Some((x0, y0, _)) = bypass
            {
                bypass = Some((x0, y0, x - WIRE / 2.0));
            }
        }
    }
    if playback
        && direct
        && let Some((x0, y0, x1)) = bypass.filter(|b| b.2 > 0.0)
    {
        // The bypass over SBX: Direct mode goes round it.
        let c = pal.accent;
        let px = p.px().max(1.0) * 1.5;
        let top = y0 - 12.0;
        p.fill(Rect::new(x0, top, px, y0 + NODE_H / 2.0 - top), c);
        p.fill(Rect::new(x1, top, px, y0 + NODE_H / 2.0 - top), c);
        p.fill(Rect::new(x0, top, x1 - x0 + px, px), c);
        let label = "Direct mode";
        let w = p.measure(Face::Semibold, 11.0, label) + 16.0;
        let b = Rect::new((x0 + x1) / 2.0 - w / 2.0, top - 10.0, w, 20.0);
        p.frame(b, 10.0, mix(pal.popup, pal.accent, 0.14), c);
        p.text_center(Face::Semibold, 11.0, b, label, pal.accent);
    }
    let lane_h = rows as f32 * (NODE_H + 28.0) - 28.0 + if playback { 22.0 } else { 0.0 };
    lane_h.max(NODE_H)
}

fn draw_node(p: &mut Painter, env: &mut Env, n: &Node, r: Rect) {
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
    let mut x = r.x + 12.0;
    if let Some(g) = n.icon {
        p.icon(g, 14.0, x + 7.0, r.y + 19.0, ink);
        x += 22.0;
    }
    let room = r.right()
        - x
        - 12.0
        - if n.switch.is_some() {
            TOGGLE_SMALL.0 + 8.0
        } else {
            18.0
        };
    p.text(Face::Semibold, 13.0, x, r.y + 19.0, &n.title, ink, room);
    p.text(
        Face::Ui,
        11.5,
        r.x + 12.0,
        r.y + 42.0,
        &n.sub,
        pal.muted,
        r.w - 24.0,
    );
    let led_c = match n.light {
        Light::Live => [0x3f, 0xb9, 0x50],
        Light::Idle => pal.warn,
        Light::Off => pal.faint,
    };
    match n.switch {
        Some(on) => {
            let dim = pal;
            env.toggle(
                p,
                &dim,
                Rect::new(
                    r.right() - 12.0 - TOGGLE_SMALL.0,
                    r.y + 19.0 - TOGGLE_SMALL.1 / 2.0,
                    TOGGLE_SMALL.0,
                    TOGGLE_SMALL.1,
                ),
                on,
            );
        }
        None => kit::led(p, r.right() - 14.0, r.y + 19.0, led_c),
    }
    if let Some(pg) = n.page {
        env.hits.add(Hit::Nav(pg), r);
    }
}

const TOGGLE_SMALL: (f32, f32) = (34.0, 18.0);

#[cfg(test)]
mod tests {
    use mdshared_ui::slider::Slider;

    fn band_at(pre: f64, start: f64, y: f32) -> Val {
        let col = handle_column(eq_plot(Rect::new(0.0, 0.0, 600.0, 150.0)), 4);
        let sl = Slider::new(EQ_DB_MIN as f32, EQ_DB_MAX as f32, start as f32)
            .step(0.5)
            .vertical();
        Setting::EqBand(4).val_of(sl.value_at(handle_track(col, pre), col.cx(), y))
    }

    /// A pointer on a handle gives the band's own dB back, the preamp's offset taken out.
    #[test]
    fn a_handle_maps_its_height_to_the_band_db() {
        let area = eq_plot(Rect::new(0.0, 0.0, 600.0, 150.0));
        for pre in [0.0, 3.0, -4.5] {
            for db in [-12.0, -7.5, 0.0, 2.5, 6.0, 12.0] {
                let y = handle_y(area, db + pre);
                // Where the handle is drawn clamps at the plot's ends; inside it the mapping is exact.
                if (EQ_DB_MIN..=EQ_DB_MAX).contains(&(db + pre)) {
                    assert_eq!(
                        band_at(pre, 0.0, y),
                        Val::Int((db * 10.0) as i64),
                        "pre {pre} db {db}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_handle_drag_clamps_and_rounds_to_half_a_db() {
        let area = eq_plot(Rect::new(0.0, 0.0, 600.0, 150.0));
        // Far above and below the plot: the ends of the range.
        assert_eq!(band_at(0.0, 0.0, -500.0), Val::Int(120));
        assert_eq!(band_at(0.0, 0.0, 900.0), Val::Int(-120));
        assert_eq!(band_at(5.0, 0.0, -500.0), Val::Int(120));
        // Between two steps the value lands on a step: 0.1 dB above a handle at +3 is still +3, 0.3 dB above is +3.5.
        let per_db = (area.h - 2.0 * HANDLE_INSET) / 24.0;
        let y = handle_y(area, 3.0);
        assert_eq!(band_at(0.0, 0.0, y - 0.1 * per_db), Val::Int(30));
        assert_eq!(band_at(0.0, 0.0, y - 0.3 * per_db), Val::Int(35));
        assert_eq!(band_at(0.0, 0.0, y + 0.3 * per_db), Val::Int(25));
    }

    use super::*;
    use crate::sample::Sample;

    #[test]
    fn every_page_has_cards_but_the_chain() {
        let m = Sample::Live.model();
        for page in Page::ALL {
            assert_eq!(
                cards(page, &m, &Prefs::default(), &Meters::none(), Instant::now()).is_empty(),
                page == Page::Chain,
                "{page:?}"
            );
        }
    }

    #[test]
    fn direct_mode_is_the_first_notice_on_the_sbx_page() {
        let m = Sample::Live.model();
        let n = notices(Page::Sbx, &m);
        assert_eq!(n.len(), 1);
        assert!(n[0].text.starts_with("Direct mode is on"));
        assert!(notices(Page::Equalizer, &m).is_empty());
        let mut busy = Sample::Busy.model();
        assert!(notices(Page::Sbx, &busy).is_empty());
        busy.status.sbx_enabled = Some(false);
        assert!(notices(Page::Sbx, &busy)[0].text.starts_with("SBX is off"));
    }

    #[test]
    fn the_device_rows_show_a_dash_for_what_was_not_read() {
        let rows = device_rows(&DeviceStatus::default());
        assert!(rows.iter().all(|(_, v)| v == DASH), "{rows:?}");
        let live = device_rows(&crate::sample::live_status());
        assert_eq!(live[0].1, "2.1.250903.1324");
    }
}
