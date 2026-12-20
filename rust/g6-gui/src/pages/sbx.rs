//! The SBX Acoustic Engine page: Scout Mode, and the five effects as dials with their switches.

use super::prelude::*;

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

/// The G6 turns the EQ off itself when SBX goes off (`doc/protocol.md`, "SBX and the EQ").
pub(crate) const SBX_LINK: &str =
    "Turning SBX off also turns EQ off. The G6 runs EQ on the SBX processor.";

pub(crate) fn sbx(m: &Model) -> Vec<Card<'static>> {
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
    let mode = smart_mode(m);
    out.push(
        Card::new("Acoustic Engine", vec![Item::Note(SBX_LINK.into())])
            .head(s.sbx_enabled, live(Setting::Sbx))
            .then(Part::Draw(Draw {
                h: DIALS_H,
                f: Box::new(move |p, env, r| sbx_dials(p, env, r, &dials, effects_off, &mode)),
            }))
            .then(Part::Items(vec![profile_row(m)]))
            .span()
            .off(bypassed),
    );
    out
}

/// The Smart Volume mode's dropdown under the Smart Vol dial, as SoundBlaster Command has it: what it shows and
/// what a click does (out of use while Smart Vol is off).
pub(crate) fn smart_mode(m: &Model) -> (String, Bind) {
    let s = &m.status;
    let text = s
        .smart_volume_mode
        .clone()
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| DASH.to_string());
    let on = s
        .sbx_control(SbxControl::SmartVolume)
        .and_then(|e| e.enabled);
    let bind = if on == Some(false) {
        Bind::Off(Why::NeedsSmartVolume)
    } else {
        live(Setting::SmartMode)
    };
    (text, bind)
}

/// SBC's SBX profiles (Gaming, Music, Movie, ...) as a dropdown: the one whose settings are on the G6 for the
/// output in use, or "Custom".
pub(crate) fn profile_row(m: &Model) -> Item {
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

/// The height of the row of SBX dials: the dial, its switch, its name, and under Smart Vol its mode's dropdown.
pub(crate) const DIALS_H: f32 = 168.0 + MODE_GAP + kit::CTL_H;
/// The room between the Smart Vol name and its mode's dropdown.
const MODE_GAP: f32 = 6.0;

/// The five SBX dials side by side in `r`, each with its switch and name under it.
pub(crate) fn sbx_dials(
    p: &mut Painter,
    env: &mut Env,
    r: Rect,
    dials: &[(Option<i64>, Option<bool>, &'static str, u8)],
    effects_off: bool,
    mode: &(String, Bind),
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
        let (_, full, help) = EFFECTS[usize::from(*i)];
        dial::draw(
            p,
            env,
            dial_r,
            frac(*level, 100.0),
            &level.map_or(DASH.to_string(), |v| v.to_string()),
            lit,
            live(Setting::EffectLevel(*i)),
        );
        env.hits.describe(|| {
            (
                format!("{full} level"),
                crate::access::Kind::Slider(
                    level.map_or_else(|| DASH.into(), |v| format!("{v} %")),
                ),
            )
        });
        let sw = Rect::new(
            cx - kit::TOGGLE_W / 2.0,
            (dial_r.bottom() + 10.0).round(),
            kit::TOGGLE_W,
            kit::TOGGLE_H,
        );
        let hit = env.toggle_hit(*on, live(Setting::EffectOn(*i)));
        widgets::switch(p, env, &pal, sw, *on, hit);
        env.hits.add(hit, sw);
        // What the effect does is the tip of its name and its switch, not a paragraph under the dials.
        env.hits
            .describe(|| (full.to_owned(), crate::access::Kind::Switch(*on)));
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
        // Smart Vol's mode, under its name: a compact dropdown no wider than the dial's column.
        if EFFECTS[usize::from(*i)].0 == SbxControl::SmartVolume {
            let own = widgets::dropdown_w(p, &mode.0);
            let widest = facts::SMART_MODES
                .iter()
                .map(|t| widgets::dropdown_w(p, t))
                .fold(own, f32::max);
            let w = widest.min(col_w - 4.0).floor();
            let dr = Rect::new(
                (cx - w / 2.0).round(),
                (label.bottom() + MODE_GAP).round(),
                w,
                kit::CTL_H,
            );
            let hit = env.open_hit(mode.1);
            widgets::dropdown(p, env, &pal, dr, &mode.0, hit);
            env.hits.add(hit, dr);
            env.hits.describe(|| {
                (
                    "Smart Volume mode".into(),
                    crate::access::Kind::Popup(mode.0.clone()),
                )
            });
            env.hits.add_tip(
                dr,
                "Smart Volume mode: Normal, Loud or Night. Needs Smart Vol on.",
            );
        }
    }
}
