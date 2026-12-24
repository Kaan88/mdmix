//! The Lighting page: the light's switch, colour and effect, the saved colours and the saved lighting profiles.

use super::prelude::*;

/// The Lighting switch: turning the light on sends a colour; with none set from here, there is none to send.
pub(crate) fn lighting_bind(m: &Model) -> Bind {
    if m.status.rgb_enabled != Some(true) && m.colour.is_none() {
        Bind::Off(Why::NoColour)
    } else {
        live(Setting::Lighting)
    }
}

pub(crate) fn lighting(m: &Model) -> Vec<Card<'static>> {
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
                // The G6 has it apart from the RGB light, which the card's switch is for.
                toggle_row("Volume ring light", ring_on, live(Setting::VolumeRing))
                    .help("The LED indicator round the knob. Off also stops the Scout Mode button's light from flashing in Direct Mode.")
                    .own()
                    .item(),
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
            .chain([Item::inline(vec![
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
        effects_card(m, effect, period, period_bind, wheel_bind),
        lighting_profiles(m),
    ]
}

/// The host-side effects. Music follows the playback meter, so a system without one (macOS) has no Music: its
/// segment, switch and words are left out. Music is the last segment, so the others keep their indexes.
fn effects_card(
    m: &Model,
    effect: Option<g6_proto::effects::Effect>,
    period: String,
    period_bind: Bind,
    wheel_bind: Bind,
) -> Card<'static> {
    let music = m.os.meter;
    let labels = if music {
        &intent::EFFECT_LABELS[..]
    } else {
        &intent::EFFECT_LABELS[..intent::EFFECT_LABELS.len() - 1]
    };
    let at = intent::effect_index(effect);
    let mut items = vec![
                row(
                    "Effect",
                    seg(
                        labels,
                        (at < labels.len()).then_some(at),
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
    ];
    let note = "Host-side effects: they run while this window is open and stop when it closes or a colour (or Off) is chosen; nothing is read back. A running one starts again when the window next opens and finds the G6, until a colour or Off is chosen. While one runs the window skips its quiet re-reads.";
    if music {
        items.push(
            toggle_row("Music: cycle colours", Some(m.music_wheel), wheel_bind)
                .help(&format!("Music follows the playback level ({}), in the wheel's colours or in the colour above.", m.os.name))
                .item(),
        );
        items.push(Item::Note(format!(
            "{note} Music follows the playback level ({}).",
            m.os.name
        )));
    } else {
        items.push(Item::Note(note.into()));
    }
    Card::new("Effects", items)
}

/// The lighting profiles kept on this computer (`g6_device::lighting_store`): each applied or deleted with a click,
/// and the lighting shown saved as a new one.
pub(crate) fn lighting_profiles(m: &Model) -> Card<'static> {
    let mut items: Vec<Item> = m
        .saved
        .profiles
        .iter()
        .map(|p| {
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
            Item::inline(vec![
                (
                    format!("{} ({})", p.name, what.join(", ")),
                    Ctl::Button {
                        label: "Apply".into(),
                        hit: Hit::Run(Job::ApplyLighting(Saved::of(&p.name))),
                    },
                ),
                (
                    String::new(),
                    Ctl::Button {
                        label: "Delete".into(),
                        hit: Hit::Run(Job::DeleteLighting(Saved::of(&p.name))),
                    },
                ),
            ])
        })
        .collect();
    if items.is_empty() {
        items.push(Item::Note("No lighting profile saved yet.".into()));
    }
    items.push(Item::inline(vec![(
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

pub(crate) fn light_ring(
    p: &mut Painter,
    env: &mut Env,
    r: Rect,
    on: Option<bool>,
    colour: Option<[u8; 3]>,
) {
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
    let w = r.w - 120.0;
    let h = p.paragraph_height(Face::Ui, kit::SIZE_SMALL, w, text);
    env.hits
        .access_text(Rect::new(r.x + 120.0, c.1 - h / 2.0, w, h), || text.into());
    p.paragraph(
        Face::Ui,
        kit::SIZE_SMALL,
        r.x + 120.0,
        c.1 - h / 2.0,
        w,
        text,
        dim.muted,
    );
}
