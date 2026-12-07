//! The Equalizer page: the response curve with its handles, the preamp and the ten bands, and Bass and Treble.

use super::prelude::*;

pub(crate) fn equalizer(m: &Model) -> Vec<Card<'static>> {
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
pub(crate) const TONE_ROW: f32 = 34.0;
pub(crate) const TONE_H: f32 = TONE_ROW * 2.0 + 8.0;

pub(crate) fn tone_sliders(
    p: &mut Painter,
    env: &mut Env,
    r: Rect,
    bands: [Option<f64>; 10],
    off: bool,
) {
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

pub(crate) fn db_frac(v: f64) -> f32 {
    ((v - EQ_GAIN_MIN_DB) / (EQ_GAIN_MAX_DB - EQ_GAIN_MIN_DB)).clamp(0.0, 1.0) as f32
}

pub(crate) fn eq_curve(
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

pub(crate) fn handle_x(area: Rect, band: usize) -> f32 {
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
pub(crate) fn segment(p: &mut Painter, a: (f32, f32), b: (f32, f32), half: f32, c: Rgb) {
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

pub(crate) fn eq_bands(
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
