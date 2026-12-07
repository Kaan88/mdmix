//! The Playback page: the output and its volume, Windows' speaker setup, the signal path and the decoder.

use super::prelude::*;

/// What the speaker setup rows say about where their selection comes from.
pub(crate) fn layout_note(m: &Model) -> String {
    let layout = m.mixer.as_ref().and_then(|v| v.speaker_layout.as_deref());
    match layout {
        Some(l) if m.mixer.as_ref().and_then(MixerView::layout_index).is_none() => {
            format!("Windows has the output set to {l}, which is none of these.")
        }
        Some(_) => "Windows' speaker setup of the G6, set and read for the output in use (nothing is sent to the G6, as with SBC); the other output's isn't read.".into(),
        None => "The speaker setup is read from Windows; it isn't known here, so none is chosen.".into(),
    }
}

pub(crate) fn playback(m: &Model, gear: Option<u8>) -> Vec<Card<'static>> {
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
