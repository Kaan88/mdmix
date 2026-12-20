//! The Mixer page: Windows' playback, monitoring and recording levels of the G6 as groups of channel strips.

use super::prelude::*;

/// A strip of a mixer group: its name, what Windows says, and what its fader and Mute button write.
pub(crate) type MixStrip = (String, Option<Strip>, Bind, Bind);

pub(crate) fn mixer(m: &Model, meters: &Meters, now: Instant) -> Vec<Card<'static>> {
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
        // Where only the selected input has a volume (macOS), the others have no strip.
        .filter(|(_, st, ..)| !m.only_selected_input() || st.and_then(|x| x.volume).is_some())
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
        if let Some(h) = head.filter(|_| m.os.mute_mix) {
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
    let mut groups = vec![group("Playback", master, Some(mix_muted), true, level)];
    // The monitoring parts only where the system has them.
    if m.os.monitoring {
        groups.push(group("Monitoring", mon, None, false, None));
    }
    groups.push(group("Recording", rec, None, false, None));
    let mut bottom = vec![(
        "Output".into(),
        seg(
            &facts::OUTPUTS,
            facts::output_index(s),
            live(Setting::Output),
        ),
    )];
    if m.os.speaker_setup {
        bottom.push((
            "Speaker setup".into(),
            seg(
                &facts::LAYOUTS,
                mx.as_ref().and_then(MixerView::layout_index),
                Bind::Off(Why::SpeakerSetup),
            ),
        ));
    }
    groups
        .into_iter()
        .chain([Card::new(
            "",
            vec![
                Item::inline(
                    bottom
                        .into_iter()
                        .chain([
                            (
                                "Mic boost (dB)".into(),
                                seg(
                                    &facts::MIC_BOOSTS,
                                    facts::mic_boost_index(s),
                                    live(Setting::MicBoost),
                                ),
                            ),
                            (
                                "Direct mode".into(),
                                Ctl::Toggle(s.direct_mode, live(Setting::DirectMode)),
                            ),
                        ])
                        .collect(),
                ),
                Item::Note(mixer_note(m)),
            ],
        )
        .span()])
        .collect()
}

/// The note under the mixer: whose levels these are, in the system's words.
fn mixer_note(m: &Model) -> String {
    let os = m.os.name;
    let own = format!("{} own{}", m.os.owns(), m.os.api_note());
    if m.os.api.is_none() {
        return format!("This build reads no mixer of {os} yet, so every strip shows —.");
    }
    match (m.mixer.is_some(), m.os.monitoring, m.only_selected_input()) {
        (true, true, _) => format!(
            "Levels and mutes are {own} and are written from here. Monitoring strips have a fader only where {os} reports the part's range."
        ),
        (true, false, false) => format!("Levels and mutes are {own} and are written from here."),
        (true, false, true) => format!(
            "Levels and mutes are {own} and are written from here. {os} sets the volume of the selected input only, so Recording shows that one."
        ),
        (false, ..) => match &m.mixer_why {
            Some(why) => format!(
                "{os} gave no mixer ({why}), so every strip shows —. Levels and mutes are {own}."
            ),
            None => {
                format!("{os} gave no mixer, so every strip shows —. Levels and mutes are {own}.")
            }
        },
    }
}

/// How tall the words on a strip without a level are, logical px.
pub(crate) const NO_METER_H: f32 = 14.0;

/// A group's channel strips (the mockup's `.strips`): name, meter and fader, reading, Mute. Left aligned, each as wide
/// as the widest name needs on one line. A `level` (left, right, the frame's time) is the live playback meter; without
/// it the strip's tracks stay flat and say [`NO_METER`].
pub(crate) fn strips_rack(
    p: &mut Painter,
    env: &mut Env,
    r: Rect,
    strips: &[MixStrip],
    names: &[String],
    wide: bool,
    level: Option<(&LevelMeter, &LevelMeter, Instant)>,
) {
    let pal = env.pal;
    let widths = kit::strip_widths(p, names, wide, r.w);
    let mut left = r.x;
    for (i, (name, st, fader_bind, mute_bind)) in strips.iter().enumerate() {
        let w = widths[i];
        let col = Rect::new(left, r.y, w, r.h);
        left += w;
        if i > 0 {
            widgets::vline(p, &pal, col.x, col.y, col.h);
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
        // The fader stops above the "no meter" line, so no track runs through the words.
        let fader_h = fd.h
            - if level.is_none() {
                NO_METER_H + 7.0
            } else {
                0.0
            };
        let fader = Rect::new(x, fd.y, fader_w, fader_h);
        let fader_hit = env.slide_hit(*fader_bind, frac.is_some(), Hit::Slide);
        widgets::slide(p, env, &pal, fader, frac, SliderKind::UPRIGHT, fader_hit);
        env.hits.add(fader_hit, fader);
        // Opening or losing the meter does not change the accessible portion of the fader.
        env.hits
            .access_bounds(Rect::new(fader.x, fader.y, fader.w, fd.h - NO_METER_H));
        let reading = match (vol, db) {
            (Some(v), _) => v.to_string(),
            (None, Some(d)) => facts::db_short(d),
            (None, None) => DASH.to_string(),
        };
        env.hits.describe(|| {
            (
                format!("{name} level"),
                crate::access::Kind::Slider(match (vol, db) {
                    (Some(v), _) => format!("{v} %"),
                    (_, Some(v)) => facts::db(v),
                    _ => DASH.into(),
                }),
            )
        });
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
        let mute_hit = match (env.gate(*mute_bind), muted) {
            (Err(why), _) => Hit::Inert(why),
            (Ok(_), Some(m)) => Hit::Set(mute_bind_setting(*mute_bind), Val::On(!m)),
            (Ok(_), None) => Hit::Inert(Why::NotRead),
        };
        // The toolkit has no toggle button: a strip that is muted has the primary (accent) button, one that
        // sounds the secondary.
        let kind = if muted == Some(true) {
            Kind::Primary
        } else {
            Kind::Secondary
        };
        widgets::button(p, env, &pal, btn, "Mute", kind, mute_hit);
        env.hits.add(mute_hit, btn);
        env.hits
            .describe(|| (format!("{name} mute"), crate::access::Kind::Switch(muted)));
    }
}

/// The setting of a bound control. A strip's Mute region is only ever made from a `Live` binding.
pub(crate) fn mute_bind_setting(bind: Bind) -> Setting {
    match bind {
        Bind::Live(s) => s,
        Bind::Off(_) => unreachable!("a mute region is only made for a live binding"),
    }
}

pub(crate) fn strip_slider(st: Option<Strip>, bind: Bind) -> Ctl {
    let v = st.and_then(|s| s.volume);
    Ctl::Slider {
        frac: v.map(|v| f32::from(v) / 100.0),
        reading: v.map_or(DASH.into(), |v| v.to_string()),
        from_middle: false,
        bind,
    }
}

/// A monitoring level is in dB; its slider has a position only where Windows reports the part's range.
pub(crate) fn db_slider(st: Option<Strip>, bind: Bind) -> Ctl {
    Ctl::Slider {
        frac: st
            .and_then(|s| s.db.zip(s.db_range))
            .map(|(d, r)| g6_osaudio::db_fraction(d, r)),
        reading: st.and_then(|s| s.db).map_or(DASH.into(), facts::db),
        from_middle: false,
        bind,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No mixer: the note says why where the system told (Linux: amixer missing, no G6 card).
    #[test]
    fn no_mixer_says_why() {
        let mut m = crate::sample::Sample::Busy.model();
        m.os = crate::os::Os::LINUX;
        m.mixer = None;
        m.mixer_why = Some("`amixer` was not found (install alsa-utils)".into());
        let note = mixer_note(&m);
        assert!(
            note.starts_with(
                "Linux gave no mixer (`amixer` was not found (install alsa-utils)), so every strip shows —."
            ),
            "{note}"
        );
        m.mixer_why = None;
        assert!(mixer_note(&m).starts_with("Linux gave no mixer, so"));
    }
}
