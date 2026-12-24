//! The Recording page: one row per input with its gear, the microphone's processing, and Voice Morph.

use super::prelude::*;

pub(crate) fn microphone(m: &Model, gear: Option<u8>) -> Vec<Card<'static>> {
    let s = &m.status;
    let rec = s.recording.unwrap_or_default();
    let mic_eq = rec.mic_eq;
    let rec_mic = m.mixer.as_ref().map(|v| v.recording[1]);
    // Where only the selected input has a volume (macOS), an input without one shows that it isn't selected; its
    // gear can still make it the default (and so the selected) input.
    let input_row = |label: &str, st: Option<Strip>, vol: Bind, mute: Bind| {
        if !m.only_selected_input() || st.and_then(|s| s.volume).is_some() {
            row(label, strip_slider(st, vol)).mute(st.and_then(|s| s.muted), mute)
        } else {
            row(label, value("Not selected")).help(&format!(
                "{} sets the volume of the selected input only.",
                m.os.name
            ))
        }
    };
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
        // An input the system doesn't list has no row (macOS lists no plain "Mic").
        if m.os.selected_input_only
            && m.mixer
                .as_ref()
                .is_some_and(|v| v.defaults[i + 1].is_none())
            && st.and_then(|s| s.volume).is_none()
        {
            continue;
        }
        let vol = mixer_volume_bind(st.and_then(|s| s.volume), Setting::RecordingVolume(i as u8));
        let mute = mixer_mute_bind(st.and_then(|s| s.muted), Setting::RecordingMute(i as u8));
        other_input.extend(with_gear(
            m,
            input_row(RECORDING[i], st, vol, mute),
            i as u8 + 1,
            gear,
        ));
    }
    // Direct mode stops recording: every card is out of use (its controls say why, `Env::gate`).
    let direct = m.direct();
    vec![
        Card::new(
            "Microphone",
            vec![]
                .into_iter()
                .chain(with_gear(
                    m,
                    input_row("Mic recording volume", rec_mic, rec_vol, rec_mute),
                    2,
                    gear,
                ))
                .chain([row(
                    "Microphone boost (dB)",
                    seg(
                        &facts::MIC_BOOSTS,
                        facts::mic_boost_index(s),
                        live(Setting::MicBoost),
                    ),
                )
                .item()])
                // Monitoring only where the system has the part.
                .chain(m.os.monitoring.then(|| {
                    row("Mic monitoring volume", db_slider(mon_mic, mon_level))
                        .mute(mon_mic.and_then(|s| s.muted), mon_mute)
                        .help(&format!(
                            "Plays the microphone back on the output ({} External Mic monitoring).",
                            m.os.owns()
                        ))
                        // Still in use in Direct mode.
                        .own()
                        .item()
                }))
                .collect(),
        )
        .off(direct),
        Card::new(
            "Voice Clarity",
            vec![
                toggle_row(
                    "Noise reduction",
                    rec.noise_reduction,
                    live(Setting::NoiseReductionSwitch),
                )
                .item(),
                nr_level_row.item(),
                toggle_row(
                    "Acoustic echo cancellation",
                    rec.acoustic_echo_cancellation,
                    live(Setting::Aec),
                )
                .item(),
                toggle_row(
                    "Smart Volume",
                    rec.smart_volume,
                    live(Setting::MicSmartVolume),
                )
                .item(),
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
        )
        .off(direct),
        voice_morph(m).off(direct),
        Card::new("Other Input", other_input).span().off(direct),
    ]
}

/// Voice Morph as SBC lays it out: the switch in the header, the voice under it. A voice is picked only while the
/// switch is on.
pub(crate) fn voice_morph(m: &Model) -> Card<'static> {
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
    let mut items = vec![voice.item()];
    // The Test records and plays through the system's audio; where it can't, there is no button.
    if m.os.voice_test {
        items.push(Item::inline(vec![(
            String::new(),
            Ctl::Button {
                label: "Test".into(),
                hit: if m.direct() {
                    Hit::Inert(Why::DirectMode)
                } else {
                    Hit::Run(Job::VoiceTest)
                },
            },
        )]));
        items.push(Item::Note(format!("Test records 3 s from the External Mic and plays it back here, with the G6's effects on it ({}).", m.os.name)));
    }
    items.push(Item::Note(
        "A running Sound Blaster Command can turn Voice Morph back on.".into(),
    ));
    Card::new("Voice Morph", items).head(on, live(Setting::VoiceMorph))
}
