//! The cards of each page, from the device state (with the values still on their way drawn over it). A control the
//! CLI can write is bound to its setting; the rest are inert with the reason (`kit::Why`).
//!
//! A value the G6 did not give shows as "—", a choice with no answer has nothing chosen, and a slider with no
//! value has its groove alone.

use std::time::Instant;

use g6_proto::effects::Effect;
use g6_proto::model::SbxControl;
use g6_proto::params::{EQ_BAND_LABELS, EQ_GAIN_MAX_DB, EQ_GAIN_MIN_DB};
use g6_proto::status::DeviceStatus;
use mdshared_ui::gfx::{Face, Painter, Rect, Rgb, mix};
use mdshared_ui::meter::{LevelMeter, draw_meter};

use crate::dial;
use crate::facts::{self, DASH};
use crate::intent::{self, SWATCHES, Setting, Val};
use crate::kit::{
    self, Bind, Card, Ctl, Draw, Env, Hit, Item, Job, Part, Tone, Why, dd, dimmed, live_seg, row,
    seg, seg_sm, value,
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

/// What Direct mode does, on its page and on the Signal chain's button.
pub(crate) const DIRECT_HELP: &str =
    "The shortest path to the DAC. Turns off SBX, Scout Mode and SPDIF-Out Direct.";

/// SBC's "Audio Quality": Windows' default format of the endpoint, as a dropdown of the formats it takes. Windows
/// only (`None` elsewhere): it is the endpoint's format, and SBC sends the G6 nothing for it (`g6-sbc-mit-d`).
fn quality_row(m: &Model, s: Setting, label: &str) -> Option<Item> {
    if !cfg!(windows) {
        return None;
    }
    let found = s.formats(m.mixer.as_ref());
    // A format in use that is no PCM choice is described as Windows has it.
    let text = s
        .current(m)
        .map(|v| s.text(v))
        .or_else(|| found.and_then(|(fc, _)| fc.current_text.clone()))
        .unwrap_or_else(|| DASH.to_string());
    let options: Vec<String> = s.options_in(m).into_iter().map(|(l, _)| l).collect();
    let options: Vec<&str> = options.iter().map(String::as_str).collect();
    let bind = match quality_bind(found.map(|(fc, _)| fc), s) {
        Ok(s) => live(s),
        Err(why) => Bind::Off(why),
    };
    Some(
        row(label, dd(text, &options, bind))
            .help("Windows' default format for this endpoint (shared mode).")
            .child()
            .item(),
    )
}

/// What an "Audio Quality" dropdown can do: choose among the probed list, or say why it can't (the endpoint missing,
/// the probe still to come, refused, or empty).
fn quality_bind(fc: Option<&g6_osaudio::FormatChoices>, s: Setting) -> Result<Setting, Why> {
    use g6_osaudio::{Probe, ProbeError};
    let fc = fc.ok_or(Why::NoEndpoint)?;
    match fc.probe {
        Probe::Refused(ProbeError::ExclusiveNotAllowed) => Err(Why::ExclusiveNotAllowed),
        Probe::Refused(ProbeError::DeviceInUse) => Err(Why::DeviceInUse),
        Probe::NotYet => Err(Why::FormatsPending),
        Probe::Done if fc.supported.is_empty() => Err(Why::NoFormats),
        Probe::Done => Ok(s),
    }
}

fn toggle_row(label: &str, on: Option<bool>, bind: Bind) -> kit::RowSpec {
    row(label, Ctl::Toggle(on, bind))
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

/// The cards of a page. The signal chain isn't made of cards: see `chain::draw_chain`. `meters` is the live playback
/// level (Windows only); without a source the Mixer's strips say so rather than show a level.
pub fn cards(
    page: Page,
    m: &Model,
    prefs: &Prefs,
    meters: &Meters,
    now: Instant,
    gear: Option<u8>,
) -> Vec<Card<'static>> {
    match page {
        Page::Sbx => sbx(m),
        Page::Equalizer => equalizer(m),
        Page::Playback => playback(m, gear),
        Page::Mixer => mixer(m, meters, now),
        Page::Microphone => microphone(m, gear),
        Page::Lighting => lighting(m),
        Page::Settings => settings(m, prefs),
        Page::Chain => Vec::new(),
    }
}

// ---- SBX ---------------------------------------------------------------------------------------

pub(crate) const EFFECTS: [(SbxControl, &str, &str); 5] = [
    (SbxControl::Surround, "Surround", "Widens the sound stage."),
    (
        SbxControl::Crystalizer,
        "Crystalizer",
        "Brings back detail in compressed music.",
    ),
    (SbxControl::Bass, "Bass", "Adds weight to low notes."),
    (
        SbxControl::SmartVolume,
        "Smart Volume",
        "Evens out loud and quiet parts.",
    ),
    (
        SbxControl::DialogPlus,
        "Dialog+",
        "Lifts voices over the background.",
    ),
];

fn sbx(m: &Model) -> Vec<Card<'static>> {
    let s = &m.status;
    let bypassed = m.direct();
    // Scout Mode is a sound mode of its own beside SBX (each turns the other off), so it is a card with its own
    // switch: under the Acoustic Engine card's switch it would fade with SBX off, when it is the one in use.
    let mut out = vec![
        Card::new(
            "Scout Mode",
            vec![Item::Note(
                "Makes footsteps and quiet cues easier to hear. Turns SBX off.".into(),
            )],
        )
        .head(s.scout_mode, live(Setting::ScoutMode))
        .span()
        .off(bypassed),
    ];
    let effects_off = bypassed || s.sbx_enabled == Some(false);
    // One dial per effect, as SBC's Acoustic Engine: the level round the dial, the effect's switch under it.
    let dials: Vec<(Option<i64>, Option<bool>, &'static str, u8)> = EFFECTS
        .iter()
        .enumerate()
        .map(|(i, (effect, name, _))| {
            let st = s.sbx_control(*effect);
            let short = if *effect == SbxControl::SmartVolume {
                "Smart Vol"
            } else {
                name
            };
            (
                st.and_then(|e| e.level),
                st.and_then(|e| e.enabled),
                short,
                i as u8,
            )
        })
        .collect();
    let sel = facts::index_of(&facts::SMART_MODES, s.smart_volume_mode.as_deref());
    out.push(
        Card::new("Acoustic Engine", vec![])
            .head(s.sbx_enabled, live(Setting::Sbx))
            .then(Part::Draw(Draw {
                h: DIALS_H,
                f: Box::new(move |p, env, r| sbx_dials(p, env, r, &dials, effects_off)),
            }))
            .then(Part::Items(vec![
                profile_row(m),
                row(
                    "Smart Volume mode",
                    seg_sm(&facts::SMART_MODES, sel, live(Setting::SmartMode)),
                )
                .help("The command line writes Loud and Night; Normal is read only.")
                .item(),
            ]))
            .span()
            .off(bypassed),
    );
    out
}

/// Whether Windows gave anything of endpoint `i` (`model::OS_ENDPOINTS`) that its gear would show: an endpoint it
/// doesn't expose has no gear rather than a panel of dashes.
fn has_endpoint_settings(m: &Model, i: u8) -> bool {
    let Some(mx) = m.mixer.as_ref().filter(|_| cfg!(windows)) else {
        return false;
    };
    let k = usize::from(i);
    mx.balance[k].is_some()
        || mx.defaults[k].is_some()
        || quality_setting(i).is_some_and(|s| s.formats(Some(mx)).is_some())
}

/// The "Audio Quality" of endpoint `i`, where SBC has one.
fn quality_setting(i: u8) -> Option<Setting> {
    match i {
        0 => Some(Setting::PlaybackQuality),
        n if crate::model::QUALITY_INPUTS.contains(&(n - 1)) => {
            Some(Setting::RecordingQuality(n - 1))
        }
        _ => None,
    }
}

/// A row with the gear of endpoint `i` when Windows exposes it, followed (while the gear is open) by its settings.
fn with_gear(m: &Model, r: kit::RowSpec, i: u8, open: Option<u8>) -> Vec<Item> {
    if !has_endpoint_settings(m, i) {
        return vec![r.item()];
    }
    let is_open = open == Some(i);
    let mut out = vec![r.gear(i, is_open).item()];
    if is_open {
        out.extend(endpoint_settings(m, i));
    }
    out
}

/// SBC's settings of an endpoint, behind its gear: Audio Quality, the left/right balance, and the "Set Default"
/// pair (default device, default communication device), each a switch that is on where the endpoint has that role.
fn endpoint_settings(m: &Model, i: u8) -> Vec<Item> {
    let mx = m.mixer.as_ref();
    let k = usize::from(i);
    let bal = mx.and_then(|x| x.balance[k]);
    let defaults = mx.and_then(|x| x.defaults[k]);
    let gate = |present: bool, s: Setting| {
        if !cfg!(windows) {
            Bind::Off(Why::NotWindows)
        } else if present {
            live(s)
        } else {
            Bind::Off(Why::NoEndpoint)
        }
    };
    let role = |on: Option<bool>, s: Setting| match on {
        Some(true) => Bind::Off(Why::AlreadyDefault),
        _ => gate(on.is_some(), s),
    };
    let mut out: Vec<Item> = quality_setting(i)
        .and_then(|s| quality_row(m, s, "Audio Quality"))
        .into_iter()
        .collect();
    if bal.is_some() {
        out.push(
            row(
                "Balance",
                Ctl::Slider {
                    frac: bal.map(|b| ((b + 100) as f32 / 200.0).clamp(0.0, 1.0)),
                    reading: bal.map_or(DASH.into(), facts::balance_text),
                    from_middle: true,
                    bind: gate(bal.is_some(), Setting::Balance(i)),
                },
            )
            .help("Windows' left/right balance of this endpoint.")
            .child()
            .item(),
        );
    }
    if defaults.is_some() {
        out.push(
            toggle_row(
                "Set as Default Device",
                defaults.map(|d| d.0),
                role(defaults.map(|d| d.0), Setting::DefaultDevice(i)),
            )
            .help("Windows' default device of this direction.")
            .child()
            .item(),
        );
        out.push(
            toggle_row(
                "Set as Default Communication Device",
                defaults.map(|d| d.1),
                role(defaults.map(|d| d.1), Setting::DefaultComm(i)),
            )
            .help("Windows' default communication device of this direction.")
            .child()
            .item(),
        );
    }
    out
}

/// SBC's SBX profiles (Gaming, Music, Movie, ...) as a dropdown: the one whose settings are on the G6 for the
/// output in use, or "Custom".
fn profile_row(m: &Model) -> Item {
    let s = &m.status;
    let text = match (s.sbx.is_some(), Setting::SbxProfile.current(m)) {
        (false, _) => DASH.to_string(),
        (true, Some(v)) => Setting::SbxProfile.text(v),
        (true, None) => "Custom".to_string(),
    };
    let bind = if facts::output_of(s).is_some() {
        live(Setting::SbxProfile)
    } else {
        Bind::Off(Why::NoOutput)
    };
    row("Profile", dd(text, &[], bind))
        .help("Sets the five effects, the Smart Volume mode, Scout Mode and SBX as the profile has them for the output in use.")
        .item()
}

/// The height of the row of SBX dials: the dial, its switch and its name.
const DIALS_H: f32 = 168.0;

/// The five SBX dials side by side in `r`, each with its switch and name under it.
fn sbx_dials(
    p: &mut Painter,
    env: &mut Env,
    r: Rect,
    dials: &[(Option<i64>, Option<bool>, &'static str, u8)],
    effects_off: bool,
) {
    let pal = env.pal;
    let n = dials.len().max(1) as f32;
    let col_w = r.w / n;
    let d = (col_w - 16.0).clamp(48.0, 96.0);
    for (k, (level, on, name, i)) in dials.iter().enumerate() {
        // Whole pixels: the dial, its switch and its name share one centre, and the switches one baseline.
        let cx = (r.x + col_w * (k as f32 + 0.5)).round();
        let dial_r = Rect::new(cx - d / 2.0, r.y + 4.0, d, d);
        let lit = !effects_off && *on != Some(false);
        dial::draw(
            p,
            env,
            dial_r,
            frac(*level, 100.0),
            &level.map_or(DASH.to_string(), |v| v.to_string()),
            lit,
            live(Setting::EffectLevel(*i)),
        );
        let sw = Rect::new(
            cx - kit::TOGGLE_W / 2.0,
            (dial_r.bottom() + 10.0).round(),
            kit::TOGGLE_W,
            kit::TOGGLE_H,
        );
        env.toggle(p, &pal, sw, *on);
        let hit = env.toggle_hit(*on, live(Setting::EffectOn(*i)));
        env.hits.add(hit, sw);
        // What the effect does is the tip of its name and its switch, not a paragraph under the dials.
        let (_, full, help) = EFFECTS[usize::from(*i)];
        let tip = format!("{full}: {help} Drag the dial up or down, or use the arrow keys.");
        env.hits.add_tip(sw, tip.clone());
        let label = Rect::new(cx - col_w / 2.0, sw.bottom() + 6.0, col_w, 18.0);
        let name_w = p.measure(Face::Ui, kit::SIZE_LABEL, name).ceil() + 2.0;
        let name_r = Rect::new(cx - name_w / 2.0, label.y, name_w, label.h);
        env.hits.add(Hit::Label, name_r);
        env.hits.add_tip(name_r, tip);
        p.text_center(
            Face::Ui,
            kit::SIZE_LABEL,
            label,
            name,
            if lit { pal.text } else { pal.muted },
        );
    }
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
    let tone_part = Part::Draw(Draw {
        h: TONE_H,
        f: Box::new(move |p, env, r| tone_sliders(p, env, r, bands, off)),
    });
    vec![
        Card::new("Equalizer", vec![preset_row])
            .head(on, live(Setting::Eq))
            .span()
            .then(curve_part)
            .then(tone_part)
            .then(bands_part),
    ]
}

/// SBC's Bass and Treble sliders: views of the 62 Hz and 8 kHz bands (`g6-sbc-mit-d`: Bass writes only band 0x0c,
/// Treble only 0x13), with their own label and −12/12 ends. They are dragged in whole dB (`App::grab`).
pub const TONE_BANDS: [(&str, u8); 2] = [("Bass", 1), ("Treble", 8)];

/// One tone row's height; the part holds both.
const TONE_ROW: f32 = 34.0;
const TONE_H: f32 = TONE_ROW * 2.0 + 8.0;

fn tone_sliders(p: &mut Painter, env: &mut Env, r: Rect, bands: [Option<f64>; 10], off: bool) {
    let pal = env.pal;
    let dim = if off { dimmed(&pal, pal.popup) } else { pal };
    for (k, (name, band)) in TONE_BANDS.iter().enumerate() {
        let v = bands[usize::from(*band)];
        let row_r = Rect::new(r.x, r.y + 4.0 + TONE_ROW * k as f32, r.w, TONE_ROW);
        p.text(Face::Ui, 13.0, row_r.x, row_r.cy(), name, dim.text, 66.0);
        let lo_x = row_r.x + 70.0;
        p.text(Face::Ui, 10.5, lo_x, row_r.cy(), "-12", dim.muted, 26.0);
        let reading_w = 56.0;
        let hi_r = row_r.right() - reading_w - 6.0;
        p.text_right(Face::Ui, 10.5, hi_r, row_r.cy(), "12", dim.muted);
        let track = Rect::new(
            lo_x + 28.0,
            row_r.y + 6.0,
            (hi_r - 20.0 - lo_x - 28.0).max(40.0),
            TONE_ROW - 12.0,
        );
        let bind = live(Setting::EqBand(*band));
        let held = env.held(bind);
        let frac = env.glide(v.map(db_frac), held);
        env.tone_ring(p, bind, track, pal.popup);
        kit::slider(p, &dim, track, frac, true, pal.popup);
        let text = v.map_or(DASH.to_string(), facts::db);
        p.text_right(Face::Ui, 11.0, row_r.right(), row_r.cy(), &text, dim.text);
        let hit = match (env.gate(bind), frac) {
            (Ok(s), Some(_)) => Hit::Tone(s),
            (Ok(_), None) => Hit::Inert(Why::NotRead),
            (Err(why), _) => Hit::Inert(why),
        };
        env.hits.add(hit, track);
    }
}

fn db_frac(v: f64) -> f32 {
    ((v - EQ_GAIN_MIN_DB) / (EQ_GAIN_MAX_DB - EQ_GAIN_MIN_DB)).clamp(0.0, 1.0) as f32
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
    // A smooth curve through each run of known handles, as SBC draws it, flat past the first and last band.
    let runs: Vec<Vec<(f32, f32)>> = pts
        .split(|pt| pt.is_none())
        .map(|run| run.iter().flatten().copied().collect::<Vec<_>>())
        .filter(|run| !run.is_empty())
        .collect();
    for run in &runs {
        let mut path = smooth_curve(run, 12);
        if pts.first().is_some_and(Option::is_some) && run.first() == pts[0].as_ref() {
            path.insert(0, (area.x, run[0].1));
        }
        if pts.last().is_some_and(Option::is_some) && run.last() == pts[9].as_ref() {
            path.push((area.right(), run[run.len() - 1].1));
        }
        for w in path.windows(2) {
            segment(p, w[0], w[1], 1.0, line);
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

/// Points along a monotone cubic (Fritsch-Carlson) through `pts`, whose x rise: it passes through every point and
/// never leaves the range of the two points it joins, so it neither overshoots the ends of the scale nor bumps
/// between equal neighbours. `steps` points per span, the points themselves included.
pub fn smooth_curve(pts: &[(f32, f32)], steps: usize) -> Vec<(f32, f32)> {
    let n = pts.len();
    if n < 2 {
        return pts.to_vec();
    }
    let h: Vec<f32> = pts
        .windows(2)
        .map(|w| (w[1].0 - w[0].0).max(1e-6))
        .collect();
    let d: Vec<f32> = pts
        .windows(2)
        .zip(&h)
        .map(|(w, h)| (w[1].1 - w[0].1) / h)
        .collect();
    // Tangents: zero at a peak, a dip or a flat, else the weighted harmonic mean of the slopes either side.
    let mut m = vec![0.0f32; n];
    m[0] = d[0];
    m[n - 1] = d[n - 2];
    for k in 1..n - 1 {
        if d[k - 1] * d[k] > 0.0 {
            let (w1, w2) = (2.0 * h[k] + h[k - 1], h[k] + 2.0 * h[k - 1]);
            m[k] = (w1 + w2) / (w1 / d[k - 1] + w2 / d[k]);
        }
    }
    // The ends: a tangent steeper than three times the slope would overshoot.
    for (k, dk) in [(0, d[0]), (n - 1, d[n - 2])] {
        if m[k].abs() > 3.0 * dk.abs() {
            m[k] = 3.0 * dk;
        }
    }
    let mut out = vec![pts[0]];
    for k in 0..n - 1 {
        let (x0, y0, x1, y1) = (pts[k].0, pts[k].1, pts[k + 1].0, pts[k + 1].1);
        for j in 1..=steps.max(1) {
            let t = j as f32 / steps.max(1) as f32;
            let (t2, t3) = (t * t, t * t * t);
            let y = (2.0 * t3 - 3.0 * t2 + 1.0) * y0
                + (t3 - 2.0 * t2 + t) * h[k] * m[k]
                + (-2.0 * t3 + 3.0 * t2) * y1
                + (t3 - t2) * h[k] * m[k + 1];
            let y = y.clamp(y0.min(y1), y0.max(y1));
            out.push((x0 + t * (x1 - x0), y));
        }
    }
    out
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
    let shift = (pre / (EQ_GAIN_MAX_DB - EQ_GAIN_MIN_DB)) as f32 * travel;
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
        env.focus_ring(p, bind, track, pal.popup);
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
    debug_assert_eq!(EQ_BAND_LABELS.len(), 10);
}

/// What the speaker setup rows say about where their selection comes from.
fn layout_note(m: &Model) -> String {
    let layout = m.mixer.as_ref().and_then(|v| v.speaker_layout.as_deref());
    match layout {
        Some(l) if m.mixer.as_ref().and_then(MixerView::layout_index).is_none() => {
            format!("Windows has the output set to {l}, which is none of these.")
        }
        Some(_) => "Windows' speaker setup of the G6, set and read for the output in use (nothing is sent to the G6, as with SBC); the other output's isn't read.".into(),
        None => "The speaker setup is read from Windows; it isn't known here, so none is chosen.".into(),
    }
}

// ---- Playback and decoder ----------------------------------------------------------------------

fn playback(m: &Model, gear: Option<u8>) -> Vec<Card<'static>> {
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
                if out_idx == Some(i) && cfg!(windows) && m.mixer.is_some() {
                    live(Setting::SpeakerSetup)
                } else {
                    Bind::Off(Why::SpeakerSetup)
                },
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
            "Dolby DRC",
            seg(&facts::DECODER_MODES, dec, live(Setting::DecoderMode)),
        )
        .help("Dynamic range compression for Dolby Digital input.")
        .item(),
    ];
    if m.direct() && s.decoder_mode.is_none() {
        decoder.push(Item::Note(
            "The G6 reports no decoder mode while Direct mode is on, so none is shown.".into(),
        ));
    }
    vec![
        Card::new(
            "Output",
            vec![
                row(
                    "Output",
                    seg(&facts::OUTPUTS, out_idx, live(Setting::Output)),
                )
                .help("Keeps the volume.")
                .item(),
            ]
            .into_iter()
            .chain(with_gear(
                m,
                row(
                    "Volume",
                    Ctl::Slider {
                        frac: master.and_then(|x| x.volume).map(|v| f32::from(v) / 100.0),
                        reading: master
                            .and_then(|x| x.volume)
                            .map_or(DASH.into(), |v| v.to_string()),
                        from_middle: false,
                        bind: vol_bind,
                    },
                )
                .mute(master.and_then(|x| x.muted), mute_bind),
                0,
                gear,
            ))
            .chain([
                Item::Sub("Speaker setup".into()),
                layout_row(0),
                layout_row(1),
                Item::Note(layout_note(m)),
            ])
            .collect(),
        ),
        Card::new(
            "Signal path",
            vec![
                Item::Inline(vec![
                    (
                        "Direct Mode".into(),
                        Ctl::Toggle(s.direct_mode, live(Setting::DirectMode)),
                    ),
                    (
                        "SPDIF-Out Direct Mode".into(),
                        Ctl::Toggle(s.spdif_direct, live(Setting::SpdifDirect)),
                    ),
                ]),
                Item::Note(format!(
                    "Direct Mode: {DIRECT_HELP} SPDIF-Out Direct Mode passes the stream to the optical output untouched and turns off Direct Mode."
                )),
                Item::Inline(vec![(
                    "Filters".into(),
                    dd(filter, &facts::filter_labels(), live(Setting::DacFilter)),
                )]),
                toggle_row(
                    "Headphone virtualization to Line Out",
                    s.line_out_headphone_virtualization,
                    live(Setting::LineOutVirt),
                )
                .help("For Line Out: the Speakers output.")
                .item(),
            ]
            .into_iter()
            .chain((m.direct() && s.dac_filter.is_none()).then(|| {
                Item::Note(
                    "The G6 reports no filter while Direct mode is on, so none is shown.".into(),
                )
            }))
            .collect(),
        )
        .span(),
        Card::new("Decoder", decoder).span(),
        speakers_card(m),
    ]
}

/// The speakers of Windows' speaker setup round the listener, as SBC draws them: a click plays noise on that one
/// speaker (Windows), the button below on each in turn.
fn speakers_card(m: &Model) -> Card<'static> {
    let mask = m
        .mixer
        .as_ref()
        .and_then(MixerView::layout_index)
        .map(|i| [0x3u32, 0x60F, 0x63F][i]);
    let speakers: Vec<(u8, &'static str, &'static str)> = mask
        .map(|mask| {
            g6_osaudio::signal::channels_of_mask(mask)
                .into_iter()
                .filter_map(|(_, short, long)| {
                    g6_osaudio::signal::SPEAKER_BITS
                        .iter()
                        .position(|(_, s, _)| *s == short)
                        .map(|k| (k as u8, short, long))
                })
                .collect()
        })
        .unwrap_or_default();
    let can = cfg!(windows) && !speakers.is_empty();
    let note = if !cfg!(windows) {
        "The speaker test plays through Windows: not available on this system."
    } else if speakers.is_empty() {
        "Windows' speaker setup isn't known, so there are no speakers to test."
    } else {
        "Click a speaker to hear noise from it alone, or test each in turn. Played by this window through Windows; nothing is sent to the G6."
    };
    let mut items = vec![Item::Note(note.into())];
    if can {
        items.push(Item::Inline(vec![(
            String::new(),
            Ctl::Button {
                label: "Test all speakers".into(),
                hit: Hit::Run(Job::SpeakerTest(kit::ALL_SPEAKERS)),
            },
        )]));
    }
    Card::new("Speaker test", vec![])
        .then(Part::Draw(Draw {
            h: 220.0,
            f: Box::new(move |p, env, r| speaker_diagram(p, env, r, &speakers, can)),
        }))
        .then(Part::Items(items))
        .span()
}

/// Where a speaker stands round the listener, in degrees clockwise from straight ahead.
fn speaker_angle(short: &str) -> f32 {
    match short {
        "FL" => -30.0,
        "FR" => 30.0,
        "C" => 0.0,
        "LFE" => 15.0,
        "SL" => -90.0,
        "SR" => 90.0,
        "BL" => -145.0,
        "BR" => 145.0,
        _ => 180.0,
    }
}

fn speaker_diagram(
    p: &mut Painter,
    env: &mut Env,
    r: Rect,
    speakers: &[(u8, &'static str, &'static str)],
    can: bool,
) {
    let pal = env.pal;
    let c = (r.cx(), r.y + r.h / 2.0);
    let rad = (r.h / 2.0 - 26.0).max(20.0);
    // the circle the speakers stand on, and the listener in the middle
    p.rbox(
        Rect::new(c.0 - rad, c.1 - rad, rad * 2.0, rad * 2.0),
        rad,
        mix(pal.text, pal.popup, 0.85),
    );
    p.rbox(
        Rect::new(
            c.0 - rad + 2.0,
            c.1 - rad + 2.0,
            rad * 2.0 - 4.0,
            rad * 2.0 - 4.0,
        ),
        rad - 2.0,
        pal.popup,
    );
    p.rbox(Rect::new(c.0 - 9.0, c.1 - 9.0, 18.0, 18.0), 9.0, pal.muted);
    for (k, short, long) in speakers {
        // the subwoofer sits a little inside the circle, beside the centre
        let (a, d) = if *short == "LFE" {
            (speaker_angle(short), rad * 0.55)
        } else {
            (speaker_angle(short), rad)
        };
        let t = a.to_radians();
        // spread sideways, so the front three don't touch
        let (x, y) = (c.0 + d * 1.8 * t.sin(), c.1 - d * t.cos());
        let b = Rect::new(x - 22.0, y - 13.0, 44.0, 26.0);
        if can {
            env.button(p, &pal, b, short, Hit::Run(Job::SpeakerTest(*k)));
            env.hits.add(Hit::Run(Job::SpeakerTest(*k)), b);
            env.hits.add_tip(b, *long);
        } else {
            p.rbox(b, 6.0, mix(pal.text, pal.popup, 0.85));
            let w = p.measure(Face::Ui, 12.0, short);
            p.text(Face::Ui, 12.0, x - w / 2.0, y, short, pal.muted, 44.0);
        }
    }
}

// ---- Mixer -------------------------------------------------------------------------------------

/// A strip of a mixer group: its name, what Windows says, and what its fader and Mute button write.
type MixStrip = (String, Option<Strip>, Bind, Bind);

fn mixer(m: &Model, meters: &Meters, now: Instant) -> Vec<Card<'static>> {
    let s = &m.status;
    let mx = m.mixer.clone();
    let strip_of = |f: &dyn Fn(&MixerView) -> Strip| mx.as_ref().map(f);
    // SBC's order: Monitoring Line In, External Mic, SPDIF In; Recording External Mic, SPDIF In, What U Hear, Line In.
    // The plain "Mic" endpoint, which SBC doesn't list, comes last in each.
    let mon: Vec<MixStrip> = [0usize, 1, 2, 3]
        .into_iter()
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
    let rec: Vec<MixStrip> = [1usize, 2, 3, 0, 4]
        .into_iter()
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
        group("Playback", master, Some(mix_muted), true, level),
        group("Monitoring", mon, None, false, None),
        group("Recording", rec, None, false, None),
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
        env.focus_ring(
            p,
            *fader_bind,
            Rect::new(x, fd.y, fader_w, fader_h),
            pal.popup,
        );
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

fn microphone(m: &Model, gear: Option<u8>) -> Vec<Card<'static>> {
    let s = &m.status;
    let rec = s.recording.unwrap_or_default();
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
    let mut nr_level_row = row(
        "Noise reduction level",
        Ctl::Slider {
            frac: frac(rec.noise_reduction_level, 100.0),
            reading: facts::percent(rec.noise_reduction_level),
            from_middle: false,
            bind: live(Setting::NoiseReduction),
        },
    )
    .child();
    if rec.noise_reduction == Some(false) {
        nr_level_row = nr_level_row.help("Needs Noise reduction.");
    }
    if mic_eq == Some(false) {
        preset_row = preset_row.help("Needs Mic EQ.");
    }
    // The other inputs SBC lists under Recording: their Windows recording volumes and mutes (the same controls as
    // the Mixer's Recording strips).
    let mut other_input = Vec::new();
    // The plain "Mic" endpoint, which SBC doesn't list, only where Windows has it.
    for i in [2usize, 3, 0, 4] {
        let st = m.mixer.as_ref().map(|v| v.recording[i]);
        if i == 4 && st.and_then(|s| s.volume).is_none() {
            continue;
        }
        let vol = mixer_volume_bind(st.and_then(|s| s.volume), Setting::RecordingVolume(i as u8));
        let mute = mixer_mute_bind(st.and_then(|s| s.muted), Setting::RecordingMute(i as u8));
        other_input.extend(with_gear(
            m,
            row(RECORDING[i], strip_slider(st, vol)).mute(st.and_then(|s| s.muted), mute),
            i as u8 + 1,
            gear,
        ));
    }
    vec![
        Card::new(
            "Microphone",
            vec![
            ]
            .into_iter()
            .chain(with_gear(
                m,
                row("Mic recording volume", strip_slider(rec_mic, rec_vol))
                    .mute(rec_mic.and_then(|s| s.muted), rec_mute),
                2,
                gear,
            ))
            .chain([
                row("Microphone boost (dB)", seg(&facts::MIC_BOOSTS, facts::mic_boost_index(s), live(Setting::MicBoost))).item(),
                row("Mic monitoring volume", db_slider(mon_mic, mon_level))
                    .mute(mon_mic.and_then(|s| s.muted), mon_mute)
                    .help("Plays the microphone back on the output (Windows' External Mic monitoring).")
                    .item(),
            ])
            .collect(),
        ),
        Card::new(
            "Voice Clarity",
            vec![
                toggle_row("Noise reduction", rec.noise_reduction, live(Setting::NoiseReductionSwitch)).item(),
                nr_level_row
                .item(),
                toggle_row("Acoustic echo cancellation", rec.acoustic_echo_cancellation, live(Setting::Aec)).item(),
                toggle_row("Smart Volume", rec.smart_volume, live(Setting::MicSmartVolume)).item(),
                toggle_row("Mic EQ", mic_eq, live(Setting::MicEq)).item(),
                preset_row.item(),
                Item::Note(format!(
                    "Voice Clarity, as the G6 reports it: {}. It has no switch of its own; in the SBC captures it went off with the last of these effects.",
                    match s.voice_clarity {
                        Some(true) => "on",
                        Some(false) => "off",
                        None => DASH,
                    }
                )),
            ],
        ),
        voice_morph(m),
        Card::new("Other Input", other_input).span(),
    ]
}

/// Voice Morph as SBC lays it out: the switch in the header, the voice under it. A voice is picked only while the
/// switch is on.
fn voice_morph(m: &Model) -> Card<'static> {
    let on = m.status.recording.unwrap_or_default().voice_morph;
    let bind = if on == Some(false) {
        Bind::Off(Why::NeedsVoiceMorph)
    } else {
        live(Setting::VoiceMorphVoice)
    };
    let mut voice = row(
        "Voice",
        dd(
            facts::voice_morph_label(&m.status).unwrap_or_else(|| DASH.into()),
            &facts::VOICE_MORPH_LABELS,
            bind,
        ),
    );
    if on == Some(false) {
        voice = voice.help("Needs Voice Morph.");
    }
    Card::new(
        "Voice Morph",
        vec![
            voice.item(),
            Item::Inline(vec![(
                String::new(),
                Ctl::Button {
                    label: "Test".into(),
                    hit: Hit::Run(Job::VoiceTest),
                },
            )]),
            Item::Note("Test records 3 s from the External Mic and plays it back here, with the G6's effects on it (Windows).".into()),
            Item::Note("A running Sound Blaster Command can turn Voice Morph back on.".into()),
        ],
    )
    .head(on, live(Setting::VoiceMorph))
}

// ---- Lighting ----------------------------------------------------------------------------------

/// The Lighting switch: turning the light on sends a colour; with none set from here, there is none to send.
pub(crate) fn lighting_bind(m: &Model) -> Bind {
    if m.status.rgb_enabled != Some(true) && m.colour.is_none() {
        Bind::Off(Why::NoColour)
    } else {
        live(Setting::Lighting)
    }
}

fn lighting(m: &Model) -> Vec<Card<'static>> {
    let s = &m.status;
    let on = s.rgb_enabled;
    let ring_on = s.ring_enabled;
    let colour = m.colour;
    let effect = m.effect;
    let hex = colour.map_or(DASH.to_string(), intent::hex_of);
    let head_bind = lighting_bind(m);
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
            ]
            .into_iter()
            .chain((!m.saved.swatches.is_empty()).then(|| {
                row(
                    "Saved colours",
                    Ctl::Swatches {
                        colours: m.saved.swatches.clone(),
                        bind: live(Setting::Colour),
                    },
                )
                .help("Your own swatches, kept on this computer.")
                .item()
            }))
            .chain([Item::Inline(vec![
                (
                    String::new(),
                    Ctl::Button {
                        label: "Save colour".into(),
                        hit: Hit::Run(Job::SaveSwatch),
                    },
                ),
                (
                    String::new(),
                    Ctl::Button {
                        label: "Remove colour".into(),
                        hit: Hit::Run(Job::RemoveSwatch),
                    },
                ),
            ])])
            .collect(),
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
        lighting_profiles(m),
    ]
}

/// The lighting profiles kept on this computer (`g6_device::lighting_store`): each applied or deleted with a click,
/// and the lighting shown saved as a new one.
fn lighting_profiles(m: &Model) -> Card<'static> {
    let mut items: Vec<Item> = m
        .saved
        .profiles
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mut what = Vec::new();
            match (p.on, p.rgb) {
                (Some(false), _) => what.push("light off".to_string()),
                (_, Some(c)) => what.push(intent::hex_of(c)),
                _ => {}
            }
            if let Some(e) = &p.effect {
                what.push(e.clone());
            }
            if let Some(r) = p.ring {
                what.push(format!("ring {}", if r { "on" } else { "off" }));
            }
            Item::Inline(vec![
                (
                    format!("{} ({})", p.name, what.join(", ")),
                    Ctl::Button {
                        label: "Apply".into(),
                        hit: Hit::Run(Job::ApplyLighting(i as u8)),
                    },
                ),
                (
                    String::new(),
                    Ctl::Button {
                        label: "Delete".into(),
                        hit: Hit::Run(Job::DeleteLighting(i as u8)),
                    },
                ),
            ])
        })
        .collect();
    if items.is_empty() {
        items.push(Item::Note("No lighting profile saved yet.".into()));
    }
    items.push(Item::Inline(vec![(
        String::new(),
        Ctl::Button {
            label: "Save current lighting".into(),
            hit: Hit::Run(Job::SaveLighting),
        },
    )]));
    items.push(Item::Note(
        "Kept on this computer (shared with the g6 command's --lighting-profile), as SBC keeps its own; the G6 stores none.".into(),
    ));
    Card::new("Lighting profiles", items).span()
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

#[cfg(test)]
mod tests {
    use mdshared_ui::slider::Slider;

    fn band_at(pre: f64, start: f64, y: f32) -> Val {
        let col = handle_column(eq_plot(Rect::new(0.0, 0.0, 600.0, 150.0)), 4);
        let sl = Slider::new(EQ_GAIN_MIN_DB as f32, EQ_GAIN_MAX_DB as f32, start as f32)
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
                if (EQ_GAIN_MIN_DB..=EQ_GAIN_MAX_DB).contains(&(db + pre)) {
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
    fn the_curve_passes_through_each_handle_and_never_overshoots() {
        // Band heights in dB, the extremes and equal neighbours included.
        let dbs = [12.0, 12.0, -12.0, 0.0, 0.0, 6.0, -3.0, -12.0, -12.0, 12.0];
        let area = Rect::new(0.0, 0.0, 400.0, 134.0);
        let pts: Vec<(f32, f32)> = dbs
            .iter()
            .enumerate()
            .map(|(i, db)| (handle_x(area, i), handle_y(area, *db)))
            .collect();
        let steps = 12;
        let c = smooth_curve(&pts, steps);
        assert_eq!(c.len(), (pts.len() - 1) * steps + 1);
        for (k, pt) in pts.iter().enumerate() {
            let on = c[k * steps];
            assert!(
                (on.0 - pt.0).abs() < 1e-3 && (on.1 - pt.1).abs() < 1e-3,
                "band {k}"
            );
        }
        let (top, bottom) = (handle_y(area, 12.0), handle_y(area, -12.0));
        for (k, w) in pts.windows(2).enumerate() {
            let (lo, hi) = (w[0].1.min(w[1].1), w[0].1.max(w[1].1));
            for q in &c[k * steps..=(k + 1) * steps] {
                assert!(
                    q.1 >= lo - 1e-3 && q.1 <= hi + 1e-3,
                    "span {k} leaves its ends"
                );
                assert!(q.1 >= top - 1e-3 && q.1 <= bottom + 1e-3);
            }
        }
        // Equal neighbours stay flat between them.
        assert!(
            c[3 * steps..=4 * steps]
                .iter()
                .all(|q| (q.1 - pts[3].1).abs() < 1e-3)
        );
        assert_eq!(smooth_curve(&pts[..1], steps), pts[..1]);
    }

    #[test]
    fn audio_quality_says_why_it_cant_be_chosen() {
        use g6_osaudio::{DeviceFormat, FormatChoices, Probe, ProbeError};
        let s = Setting::PlaybackQuality;
        let cur = DeviceFormat::pcm(2, 24, 32, 48_000);
        let fc = |probe, supported: Vec<DeviceFormat>| FormatChoices {
            current: Some(cur),
            supported,
            probe,
            current_text: None,
        };
        assert_eq!(quality_bind(None, s), Err(Why::NoEndpoint));
        assert_eq!(
            quality_bind(Some(&fc(Probe::NotYet, vec![cur])), s),
            Err(Why::FormatsPending)
        );
        assert_eq!(
            quality_bind(
                Some(&fc(
                    Probe::Refused(ProbeError::ExclusiveNotAllowed),
                    vec![cur]
                )),
                s
            ),
            Err(Why::ExclusiveNotAllowed)
        );
        assert_eq!(
            quality_bind(
                Some(&fc(Probe::Refused(ProbeError::DeviceInUse), vec![cur])),
                s
            ),
            Err(Why::DeviceInUse)
        );
        assert_eq!(
            quality_bind(Some(&fc(Probe::Done, vec![])), s),
            Err(Why::NoFormats)
        );
        assert_eq!(quality_bind(Some(&fc(Probe::Done, vec![cur])), s), Ok(s));
    }

    #[test]
    fn every_page_has_cards_but_the_chain() {
        let m = Sample::Live.model();
        for page in Page::ALL {
            assert_eq!(
                cards(
                    page,
                    &m,
                    &Prefs::default(),
                    &Meters::none(),
                    Instant::now(),
                    None
                )
                .is_empty(),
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
