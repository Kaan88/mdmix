//! Tests of `intent`.

use super::test_device::hex_reports;
use super::*;
use crate::sample::Sample;
use std::collections::HashSet;

fn writes() -> serde_json::Value {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/vectors/writes.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// Every value a control of the setting can ask for: both ways of a switch, each step of a slider, every
/// segment and every choice of a dropdown (for the colour: colours, which `writes.json` has cases for).
fn values(s: Setting) -> Vec<Val> {
    if s == Setting::Colour {
        return [
            [0, 0, 0],
            [12, 34, 56],
            [17, 34, 51],
            [255, 0, 0],
            [255, 255, 255],
        ]
        .map(rgb_val)
        .to_vec();
    }
    let mut m = Sample::Busy.model();
    m.colour = Some([255, 0, 0]);
    let mut v: Vec<Val> = if let Some((lo, hi, step)) = s.range_in(&m) {
        let n = ((hi - lo) / step).round() as i32;
        (0..=n).map(|k| s.val_of(lo + step * k as f32)).collect()
    } else if !s.options().is_empty() {
        s.options().into_iter().map(|(_, v)| v).collect()
    } else if matches!(
        s,
        Setting::SmartMode | Setting::Output | Setting::DecoderMode | Setting::MicBoost
    ) {
        (0..4).filter_map(|k| s.seg_val(k)).collect()
    } else {
        vec![Val::On(true), Val::On(false)]
    };
    v.retain(|x| s.target(*x, &m).is_ok());
    v
}

#[test]
fn every_hid_setting_has_its_own_flag() {
    let all = Setting::all();
    let hid: Vec<Setting> = all.iter().copied().filter(|s| !s.is_mixer()).collect();
    // The profile buttons are controls too: each is its own option, apart from every setting's.
    let mut flags: Vec<String> = hid.iter().filter_map(|s| s.flag()).collect();
    flags.extend(ProfileFile::ALL.map(|f| f.flag().to_string()));
    let unique: HashSet<&String> = flags.iter().collect();
    assert_eq!(unique.len(), hid.len() + ProfileFile::ALL.len());
    assert_eq!(flags.len(), unique.len());
    for s in hid {
        assert!(s.flag().unwrap().starts_with("--"), "{s:?}");
    }
    // Each profile button's option is one the command line has, taking a FILE.
    let cli = g6_cli::args::command();
    for f in ProfileFile::ALL {
        let long = f.flag().trim_start_matches("--");
        let arg = cli
            .get_arguments()
            .find(|a| a.get_long() == Some(long))
            .unwrap_or_else(|| panic!("{} is not a g6 option", f.flag()));
        assert_eq!(
            arg.get_value_names().map(|n| n.to_vec()),
            Some(vec!["FILE".into()]),
            "{}",
            f.flag()
        );
    }
    // The Windows mixer settings have no command line flag.
    assert!(
        all.iter()
            .filter(|s| s.is_mixer())
            .all(|s| s.flag().is_none())
    );
}

/// Each `writes.json` case that one setting stands for is sent byte for byte the same.
#[test]
fn the_reports_are_the_ones_the_cli_sends() {
    let mut m = Sample::Busy.model();
    m.colour = Some([255, 0, 0]);
    let cases = writes();
    let cases = cases["cases"].as_array().unwrap();
    let mut matched = 0;
    let mut missing = std::collections::BTreeSet::new();
    for out in [0, 1] {
        Setting::Output.put(Val::Int(out), &mut m);
        for s in Setting::all() {
            for v in values(s) {
                let Ok(args) = argv(s, v, &m) else {
                    continue;
                };
                let Some(case) = cases.iter().find(|c| {
                    c["argv"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|a| a.as_str().unwrap())
                        .eq(args.iter().map(String::as_str))
                }) else {
                    // a slider's values are sampled in writes.json, not listed in full; every switch and
                    // choice must have its case
                    if s.range_in(&m).is_none() {
                        missing.insert(args.join(" "));
                    }
                    continue;
                };
                let want: Vec<String> = case["hid"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|h| h.as_str().unwrap().trim_end_matches('0').to_string())
                    .collect();
                assert_eq!(hex_reports(s, v, &m), want, "{args:?}");
                matched += 1;
            }
        }
    }
    // Every HID case but --toggle-output and the combined Scout Mode case.
    assert!(matched >= 155, "{matched} cases matched");
    // Every switch and choice the window writes has a case in writes.json.
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn voices_are_offered_in_sbc_s_order_and_written_by_their_cli_names() {
    let m = Sample::Busy.model();
    let s = Setting::VoiceMorphVoice;
    let labels: Vec<String> = s.options().into_iter().map(|(l, _)| l).collect();
    assert_eq!(
        labels,
        [
            "Neutral",
            "Male",
            "Female",
            "Kid",
            "Elderly",
            "Deep Voice",
            "From Up North",
            "Unstable",
            "Emo",
            "Elf",
            "Dwarf",
            "Demon",
            "Infiltrator",
            "Brute",
            "Orc",
            "Marine",
            "Chipmunk",
            "Robot",
        ]
    );
    assert_eq!(
        argv(s, Val::Int(6), &m).unwrap(),
        ["--recording-voice-morph-voice", "FROM_UP_NORTH"]
    );
    assert_eq!(
        argv(Setting::VoiceMorph, Val::On(true), &m).unwrap(),
        ["--recording-voice-morph", "Enabled"]
    );
    // The busy sample has Deep Voice; values that are no voice show as Custom and select nothing.
    assert_eq!(s.current(&m), Some(Val::Int(5)));
    let mut c = m.clone();
    c.status.voice_morph_voice = Some("CUSTOM".into());
    assert_eq!(s.current(&c), None);
    assert_eq!(
        facts::voice_morph_label(&c.status).as_deref(),
        Some("Custom")
    );
}

#[test]
fn a_shown_value_reads_back_as_itself() {
    for s in Setting::all() {
        for v in values(s) {
            let mut m = Sample::Busy.model();
            m.colour = Some([255, 0, 0]);
            s.put(v, &mut m);
            if s == Setting::EqPreset || s == Setting::SbxProfile {
                assert_eq!(s.confirmed(v, &m), Some(true), "{s:?} {v:?}");
            } else if !s.unreadable() {
                assert_eq!(s.current(&m), Some(v), "{s:?} {v:?}");
            }
        }
    }
}

#[test]
fn a_monitoring_level_is_clamped_to_its_part_s_range() {
    let m = Sample::Busy.model();
    let s = Setting::MonitoringLevel(0);
    let range = m.mixer.as_ref().unwrap().monitoring[0].db_range.unwrap();
    let too_low = Val::Int((range.min_db * 10.0) as i64 - 100);
    let too_high = Val::Int((range.max_db * 10.0) as i64 + 100);
    for (v, want) in [(too_low, range.min_db), (too_high, range.max_db)] {
        let Target::Os(OsWrite::MonitoringLevel { db, .. }) = s.target(v, &m).unwrap() else {
            panic!("not an OS level write")
        };
        assert!((db - want).abs() < 1e-9, "{db} {want}");
    }
    // A model with no Windows range has no write and no slider.
    let mut m = Sample::Busy.model();
    m.mixer = None;
    assert!(s.target(Val::Int(-60), &m).is_err());
    assert_eq!(s.range_in(&m), None);
}

#[test]
fn normal_and_spdif_direct_show_their_side_effects_at_once() {
    let mut m = Sample::Live.model();
    Setting::SmartMode.put(Val::Int(0), &mut m);
    let sv = m.status.sbx_control(SbxControl::SmartVolume).unwrap();
    assert_eq!(sv.level, Some(50));
    m.status.direct_mode = Some(true);
    Setting::SpdifDirect.put(Val::On(true), &mut m);
    assert_eq!(m.status.direct_mode, Some(false));
    assert_eq!(m.status.spdif_direct, Some(true));
}

#[test]
fn smart_volume_normal_is_written_and_the_colour_is_needed_to_light_up() {
    let m = Sample::Live.model();
    assert_eq!(Setting::SmartMode.seg_val(0), Some(Val::Int(0)));
    assert_eq!(
        Setting::SmartMode.action(Val::Int(0), &m),
        Ok(A::SmartVolumeMode(SmartVolumeMode::Normal))
    );
    assert!(Setting::Lighting.action(Val::On(true), &m).is_err());
    assert!(Setting::Lighting.action(Val::On(false), &m).is_ok());
    assert_eq!(Setting::EffectLevel(0).text(Val::Int(62)), "62 %");
    assert_eq!(Setting::EffectLevel(0).label(), "SBX Surround");
    assert_eq!(Setting::EqBand(5).text(Val::Int(25)), "+2.5 dB");
}

/// The run for each effect: its own period, the window's colour where the effect takes one, and red when nothing
/// is known, as the CLI's defaults are.
#[test]
fn an_effect_runs_for_its_own_period_in_the_window_s_colour() {
    let mut m = Sample::Busy.model();
    m.effect = None;
    m.colour = Some([12, 34, 56]);
    for (effect, period, rgb) in [
        (Effect::Pulsate, 2.0, Some((12, 34, 56))),
        (Effect::Cycle, 6.0, None),
    ] {
        assert_eq!(
            effect_run(effect, &m),
            EffectRun {
                effect,
                period,
                rgb,
                restore: [12, 34, 56],
            },
            "{effect:?}"
        );
    }
    // Music cycles the wheel while its switch is on, and keeps the colour with it off.
    assert!(m.music_wheel);
    assert_eq!(effect_run(Effect::Music, &m).rgb, None);
    assert_eq!(effect_run(Effect::Music, &m).period, 12.0);
    m.music_wheel = false;
    assert_eq!(effect_run(Effect::Music, &m).rgb, Some((12, 34, 56)));
    // No colour set from here: pulsate falls back to red inside the frame, and the colour put back is the CLI's
    // red, not a guess at the G6's.
    m.colour = None;
    assert_eq!(effect_run(Effect::Pulsate, &m).rgb, None);
    for effect in Effect::ALL {
        assert_eq!(effect_run(effect, &m).restore, [255, 0, 0], "{effect:?}");
    }
}

/// Choosing an effect is one command to the worker's stream and nothing to HID; choosing the one already running,
/// or Off when none runs, sends nothing at all.
#[test]
fn choosing_an_effect_streams_one_run_and_sends_no_hid_write() {
    let mut m = Sample::Busy.model();
    m.effect = None;
    m.colour = Some([1, 2, 3]);
    for (k, effect) in [(1, Effect::Pulsate), (2, Effect::Cycle), (3, Effect::Music)] {
        let cmds = effect_cmds(&mut m, Setting::Effect, Val::Int(k));
        assert_eq!(cmds, [Cmd::Effect(effect_run(effect, &m))]);
        assert!(cmds.iter().all(|c| !matches!(c, Cmd::Write(_))));
        assert_eq!(m.effect, Some(effect));
        assert_eq!(Setting::Effect.current(&m), Some(Val::Int(k)));
    }
    // The effect already running: the segment is on it, and nothing goes.
    assert!(effect_cmds(&mut m, Setting::Effect, Val::Int(3)).is_empty());
    // Off stops it, putting the run's colour back as the CLI does, and says nothing the second time.
    assert_eq!(
        effect_cmds(&mut m, Setting::Effect, Val::Int(0)),
        [Cmd::StopEffect { restore: true }]
    );
    assert_eq!(m.effect, None);
    assert!(effect_cmds(&mut m, Setting::Effect, Val::Int(0)).is_empty());
    assert_eq!(Setting::Effect.current(&m), Some(Val::Int(0)));
}

#[test]
fn starting_an_effect_with_the_light_off_shows_the_light_on() {
    let mut m = Sample::Busy.model();
    m.effect = None;
    m.status.rgb_enabled = Some(false);
    effect_cmds(&mut m, Setting::Effect, Val::Int(1));
    assert_eq!(Setting::Lighting.current(&m), Some(Val::On(true)));
}

#[test]
fn a_mixer_write_is_confirmed_within_what_windows_quantises() {
    let m = Sample::Busy.model();
    let mut m = m;
    m.mixer.as_mut().unwrap().master.volume = Some(36);
    assert_eq!(
        Setting::MasterVolume.confirmed(Val::Int(37), &m),
        Some(true)
    );
    assert_eq!(
        Setting::MasterVolume.confirmed(Val::Int(40), &m),
        Some(false)
    );
    let s = Setting::MonitoringLevel(0);
    let step = m.mixer.as_ref().unwrap().monitoring[0]
        .db_range
        .unwrap()
        .step_db;
    let half = (step * 10.0 / 2.0).ceil() as i64;
    m.mixer.as_mut().unwrap().monitoring[0].db = Some(-30.0);
    assert_eq!(s.confirmed(Val::Int(-300 + half), &m), Some(true));
    assert_eq!(s.confirmed(Val::Int(-300 + half + 5), &m), Some(false));
}

/// A static colour, or the light going off, ends a running effect before the desk's own write, and puts no colour
/// back; turning the light on leaves the effect alone.
#[test]
fn a_static_colour_ends_the_effect_before_its_own_write() {
    let mut m = Sample::Busy.model();
    assert_eq!(m.effect, Some(Effect::Music));
    assert_eq!(
        effect_cmds(&mut m, Setting::Colour, rgb_val([1, 2, 3])),
        [Cmd::StopEffect { restore: false }]
    );
    assert_eq!(m.effect, None);
    // Nothing runs: a colour has nothing to stop.
    assert!(effect_cmds(&mut m, Setting::Colour, rgb_val([1, 2, 3])).is_empty());
    m.effect = Some(Effect::Pulsate);
    assert!(effect_cmds(&mut m, Setting::Lighting, Val::On(true)).is_empty());
    assert_eq!(m.effect, Some(Effect::Pulsate));
    assert_eq!(
        effect_cmds(&mut m, Setting::Lighting, Val::On(false)),
        [Cmd::StopEffect { restore: false }]
    );
    assert_eq!(m.effect, None);
}

/// A new run takes the colour the window shows, a pick still pending included, not the model's older one; and Off
/// leaves the model with the colour the worker puts back, lit, as a colour write's read-back would.
#[test]
fn a_run_takes_the_shown_colour_and_off_leaves_the_put_back_colour_lit() {
    let mut m = Sample::Busy.model();
    m.effect = None;
    m.colour = Some([1, 2, 3]);
    let cmds = effect_cmds_in(&mut m, Some([4, 5, 6]), Setting::Effect, Val::Int(1));
    let Cmd::Effect(run) = cmds[0] else {
        panic!("{cmds:?}")
    };
    assert_eq!((run.rgb, run.restore), (Some((4, 5, 6)), [4, 5, 6]));
    // Nothing set from here and the light off: Off puts the CLI's red back, and the model says so.
    m.colour = None;
    m.status.rgb_enabled = Some(false);
    assert_eq!(
        effect_cmds_in(&mut m, None, Setting::Effect, Val::Int(0)),
        [Cmd::StopEffect { restore: true }]
    );
    assert_eq!(m.colour, Some(RESTORE_DEFAULT));
    assert_eq!(m.status.rgb_enabled, Some(true));
}

/// Music's switch restarts Music in the new colour source, is kept for a later Music, and neither effect setting
/// has a single write of its own.
#[test]
fn music_s_colour_switch_restarts_music_and_waits_for_it() {
    let mut m = Sample::Busy.model();
    m.colour = Some([9, 8, 7]);
    assert_eq!(m.effect, Some(Effect::Music));
    assert!(m.music_wheel);
    assert_eq!(
        effect_cmds(&mut m, Setting::MusicWheel, Val::On(false)),
        [Cmd::Effect(effect_run(Effect::Music, &m))]
    );
    assert!(!m.music_wheel);
    assert_eq!(effect_run(Effect::Music, &m).rgb, Some((9, 8, 7)));
    // The same choice again sends nothing.
    assert!(effect_cmds(&mut m, Setting::MusicWheel, Val::On(false)).is_empty());
    // Another effect runs: the choice is kept, but nothing starts or restarts.
    m.effect = Some(Effect::Cycle);
    assert!(effect_cmds(&mut m, Setting::MusicWheel, Val::On(true)).is_empty());
    assert!(m.music_wheel);
    assert_eq!(Setting::MusicWheel.current(&m), Some(Val::On(true)));
    for s in [Setting::Effect, Setting::MusicWheel] {
        assert!(s.action(Val::Int(1), &m).is_err(), "{s:?}");
        assert!(s.target(Val::Int(1), &m).is_err(), "{s:?}");
        assert!(s.flag().is_some(), "{s:?}");
        assert!(!s.label().is_empty(), "{s:?}");
    }
    assert_eq!(Setting::Effect.text(Val::Int(2)), "Cycle");
    assert_eq!(Setting::Effect.text(Val::Int(0)), "Off");
}

/// Item 1: Faster halves and Slower doubles the period of Pulsate and Cycle, from the CLI's own default, and the
/// run goes to the worker with it. Music, and no effect at all, take no period.
#[test]
fn faster_and_slower_halve_and_double_the_period_from_the_cli_s_default() {
    let mut m = Sample::Busy.model();
    m.effect = None;
    m.colour = Some([1, 2, 3]);
    for (k, effect, default) in [(1, Effect::Pulsate, 2.0), (2, Effect::Cycle, 6.0)] {
        effect_cmds(&mut m, Setting::Effect, Val::Int(k));
        assert_eq!(m.period_of(effect), default);
        let cmds = effect_cmds(&mut m, Setting::EffectPeriod, Val::Int(0));
        assert_eq!(cmds.len(), 1);
        let Cmd::Effect(run) = cmds[0] else {
            panic!("not a run")
        };
        assert_eq!((run.effect, run.period), (effect, default / 2.0));
        assert_eq!(m.effect_period, Some(default / 2.0));
        for want in [default, default * 2.0, default * 4.0] {
            let Cmd::Effect(run) = effect_cmds(&mut m, Setting::EffectPeriod, Val::Int(1))[0]
            else {
                panic!("not a run")
            };
            assert_eq!(run.period, want);
        }
        // A different effect starts on its own default again.
        effect_cmds(
            &mut m,
            Setting::Effect,
            Val::Int(if k == 1 { 2 } else { 1 }),
        );
        assert_eq!(m.effect_period, None);
    }
    // Music keeps 12 s, and with nothing running there is nothing to change.
    effect_cmds(&mut m, Setting::Effect, Val::Int(3));
    assert!(effect_cmds(&mut m, Setting::EffectPeriod, Val::Int(0)).is_empty());
    assert_eq!(m.period_of(Effect::Music), 12.0);
    m.effect = None;
    assert!(effect_cmds(&mut m, Setting::EffectPeriod, Val::Int(1)).is_empty());
    // The range is the CLI's: finite and above 0. A step out of it is refused and nothing moves.
    m.effect = Some(Effect::Cycle);
    m.effect_period = Some(f64::MAX);
    assert!(effect_cmds(&mut m, Setting::EffectPeriod, Val::Int(1)).is_empty());
    assert_eq!(m.effect_period, Some(f64::MAX));
    m.effect_period = Some(f64::from_bits(1));
    assert!(effect_cmds(&mut m, Setting::EffectPeriod, Val::Int(0)).is_empty());
    assert_eq!(
        Setting::EffectPeriod.flag().unwrap(),
        "--lighting-effect-period"
    );
}

/// Item 2: only a static colour, Off (and the light switched off, as before) end an effect. The volume ring,
/// the light switched on, the period, Music's colour source and a click on the same effect leave it running.
#[test]
fn only_a_static_colour_and_off_stop_an_effect() {
    let stops = |m: &Model| m.effect.is_none();
    for (s, v, ends) in [
        (Setting::VolumeRing, Val::On(true), false),
        (Setting::VolumeRing, Val::On(false), false),
        (Setting::Lighting, Val::On(true), false),
        (Setting::EffectPeriod, Val::Int(0), false),
        (Setting::MusicWheel, Val::On(false), false),
        (Setting::Effect, Val::Int(1), false),
        (Setting::Colour, rgb_val([4, 5, 6]), true),
        (Setting::Effect, Val::Int(0), true),
        (Setting::Lighting, Val::On(false), true),
    ] {
        let mut m = Sample::Busy.model();
        m.effect = Some(Effect::Pulsate);
        m.colour = Some([1, 2, 3]);
        let cmds = effect_cmds(&mut m, s, v);
        assert_eq!(stops(&m), ends, "{s:?} {v:?}");
        let stop = cmds.iter().any(|c| matches!(c, Cmd::StopEffect { .. }));
        assert_eq!(stop, ends, "{s:?} {v:?}");
    }
    // Other settings never touch the effect.
    for s in Setting::all() {
        if matches!(s, Setting::Colour | Setting::Lighting | Setting::Effect) {
            continue;
        }
        let mut m = Sample::Busy.model();
        m.effect = Some(Effect::Cycle);
        effect_cmds(&mut m, s, Val::On(true));
        assert_eq!(m.effect, Some(Effect::Cycle), "{s:?}");
    }
}

/// Item 3: what the prefs remember. A choice or period change keeps the running effect with the colour the window
/// shows and Music's colour source; a static colour, Off and the light off clear it; the ring, the light on and
/// a read that found the G6 gone leave it as it was.
#[test]
fn the_prefs_remember_the_running_effect_until_a_colour_or_off() {
    let mut m = Sample::Busy.model();
    m.effect = None;
    m.colour = Some([1, 2, 3]);
    let mut pref = None;
    let act = |m: &mut Model, pref: &mut Option<SavedEffect>, s, v| {
        let colour = m.colour;
        effect_cmds(m, s, v);
        *pref = effect_pref_after(*pref, m, colour, s, v);
    };
    let saved = |effect, period, colour, wheel| {
        Some(SavedEffect {
            effect,
            period,
            colour,
            wheel,
        })
    };
    act(&mut m, &mut pref, Setting::Effect, Val::Int(1));
    assert_eq!(pref, saved(Effect::Pulsate, 2.0, Some([1, 2, 3]), true));
    act(&mut m, &mut pref, Setting::EffectPeriod, Val::Int(0));
    assert_eq!(pref, saved(Effect::Pulsate, 1.0, Some([1, 2, 3]), true));
    act(&mut m, &mut pref, Setting::VolumeRing, Val::On(false));
    act(&mut m, &mut pref, Setting::Lighting, Val::On(true));
    assert_eq!(pref, saved(Effect::Pulsate, 1.0, Some([1, 2, 3]), true));
    // Music's colour source goes along with a remembered effect.
    act(&mut m, &mut pref, Setting::MusicWheel, Val::On(false));
    assert_eq!(pref, saved(Effect::Pulsate, 1.0, Some([1, 2, 3]), false));
    act(&mut m, &mut pref, Setting::Effect, Val::Int(2));
    assert_eq!(pref, saved(Effect::Cycle, 6.0, Some([1, 2, 3]), false));
    act(&mut m, &mut pref, Setting::Effect, Val::Int(0));
    assert_eq!(pref, None);
    // No remembered effect: the colour source alone remembers nothing.
    act(&mut m, &mut pref, Setting::MusicWheel, Val::On(true));
    assert_eq!(pref, None);
    act(&mut m, &mut pref, Setting::Effect, Val::Int(3));
    assert_eq!(pref, saved(Effect::Music, 12.0, Some([1, 2, 3]), true));
    act(&mut m, &mut pref, Setting::Colour, rgb_val([1, 2, 3]));
    assert_eq!(pref, None);
    act(&mut m, &mut pref, Setting::Effect, Val::Int(1));
    act(&mut m, &mut pref, Setting::Lighting, Val::On(false));
    assert_eq!(pref, None);
    // With no colour set the effect is saved without one.
    let mut m = Sample::Busy.model();
    m.effect = None;
    m.colour = None;
    act(&mut m, &mut pref, Setting::Effect, Val::Int(1));
    assert_eq!(pref, saved(Effect::Pulsate, 2.0, None, true));
    // An unplug takes the effect out of the model (App does that in `effect_after_read`), not out of the prefs:
    // no setting is changed, so nothing is asked.
    m.effect = None;
    assert_eq!(
        effect_pref_after(pref, &m, None, Setting::VolumeRing, Val::On(true)),
        pref
    );
}

/// Item 3: opening on a G6 starts the remembered effect with its kind, period, colour and Music colour source, and
/// the colour put back at the end is that colour, not red; a model that already runs one, or a period the CLI
/// would refuse, starts nothing.
#[test]
fn a_remembered_effect_starts_again_with_its_period_and_colours() {
    let mut m = Sample::Live.model();
    m.os = crate::os::Os::WINDOWS;
    assert_eq!(m.effect, None);
    m.status.rgb_enabled = Some(true);
    let saved = SavedEffect {
        effect: Effect::Pulsate,
        period: 0.5,
        colour: Some([12, 34, 56]),
        wheel: false,
    };
    assert_eq!(
        resume_cmds(&mut m, saved),
        [Cmd::Effect(EffectRun {
            effect: Effect::Pulsate,
            period: 0.5,
            rgb: Some((12, 34, 56)),
            restore: [12, 34, 56],
        })]
    );
    assert_eq!(m.effect, Some(Effect::Pulsate));
    assert_eq!(m.period_of(Effect::Pulsate), 0.5);
    assert_eq!(m.colour, Some([12, 34, 56]));
    assert!(!m.music_wheel);
    // Music with its colour source off keeps the colour; on, it cycles the wheel and still puts the colour back.
    for (wheel, rgb) in [(false, Some((7, 8, 9))), (true, None)] {
        let mut m = Sample::Live.model();
        m.os = crate::os::Os::WINDOWS;
        let music = SavedEffect {
            effect: Effect::Music,
            period: 12.0,
            colour: Some([7, 8, 9]),
            wheel,
        };
        assert_eq!(
            resume_cmds(&mut m, music),
            [Cmd::Effect(EffectRun {
                effect: Effect::Music,
                period: 12.0,
                rgb,
                restore: [7, 8, 9],
            })]
        );
    }
    // No colour was set: the CLI's red, as for a first choice.
    let mut m = Sample::Live.model();
    let plain = SavedEffect {
        colour: None,
        ..saved
    };
    let Cmd::Effect(run) = resume_cmds(&mut m, plain)[0] else {
        panic!("not a run")
    };
    assert_eq!((run.rgb, run.restore), (None, RESTORE_DEFAULT));
    assert!(resume_cmds(&mut m, saved).is_empty());
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let mut m = Sample::Live.model();
        m.os = crate::os::Os::WINDOWS;
        let s = SavedEffect {
            period: bad,
            ..saved
        };
        assert!(resume_cmds(&mut m, s).is_empty(), "{bad}");
        assert_eq!(m.effect, None);
    }
}

/// A key's move: one step, a page of a tenth of the travel, the ends; clamped, and nothing at an end.
#[test]
fn keys_nudge_a_slider_by_steps_pages_and_ends() {
    use Nudge as N;
    let m = Sample::Busy.model();
    let lvl = Setting::EffectLevel(0);
    let at = |s: Setting, n: i64, by| s.nudged(&m, Val::Int(n), by);
    assert_eq!(at(lvl, 50, N::Up), Some(Val::Int(51)));
    assert_eq!(at(lvl, 50, N::Down), Some(Val::Int(49)));
    assert_eq!(at(lvl, 50, N::PageUp), Some(Val::Int(60)));
    assert_eq!(at(lvl, 50, N::PageDown), Some(Val::Int(40)));
    assert_eq!(at(lvl, 50, N::Min), Some(Val::Int(0)));
    assert_eq!(at(lvl, 50, N::Max), Some(Val::Int(100)));
    // Clamped to the range, and no write where nothing moves.
    assert_eq!(at(lvl, 95, N::PageUp), Some(Val::Int(100)));
    assert_eq!(at(lvl, 4, N::PageDown), Some(Val::Int(0)));
    assert_eq!(at(lvl, 100, N::Up), None);
    assert_eq!(at(lvl, 100, N::Max), None);
    assert_eq!(at(lvl, 0, N::Down), None);
    assert_eq!(at(lvl, 0, N::Min), None);
    // A coarse slider keeps its own step (noise reduction moves by 20), and a page is never less than a step.
    let nr = Setting::NoiseReduction;
    assert_eq!(at(nr, 40, N::Up), Some(Val::Int(60)));
    assert_eq!(at(nr, 40, N::PageDown), Some(Val::Int(20)));
    // The EQ is in tenths of a dB: half a dB a step, the ends are the EQ's.
    let band = Setting::EqBand(3);
    assert_eq!(at(band, 0, N::Up), Some(Val::Int(5)));
    assert_eq!(at(band, 0, N::Down), Some(Val::Int(-5)));
    let (lo, hi, _) = band.range().unwrap();
    assert_eq!(at(band, 0, N::Max), Some(band.val_of(hi)));
    assert_eq!(at(band, 0, N::Min), Some(band.val_of(lo)));
    assert_eq!(band.nudged(&m, band.val_of(hi), N::Up), None);
    // A monitoring level with a step finer than a tenth still moves by a tenth.
    let mut fine = Sample::Busy.model();
    if let Some(r) = fine
        .mixer
        .as_mut()
        .and_then(|x| x.monitoring.get_mut(0))
        .and_then(|x| x.db_range.as_mut())
    {
        r.step_db = 0.01;
        assert_eq!(
            Setting::MonitoringLevel(0).nudged(&fine, Val::Int(-100), N::Up),
            Some(Val::Int(-99))
        );
    }
    // A setting with no slider has no nudge.
    assert_eq!(Setting::Colour.nudged(&m, Val::Int(0), N::Up), None);
}

/// The Lighting page drops Music by showing every effect label but the last, so Music has to be the last.
#[test]
fn music_is_the_last_effect_so_leaving_it_out_keeps_the_others_indexes() {
    assert_eq!(effect_index(Some(Effect::Music)), EFFECT_LABELS.len() - 1);
    assert_eq!(EFFECT_LABELS[EFFECT_LABELS.len() - 1], "Music");
}

/// Without a meter a saved profile's Music applies as Off and a remembered Music isn't started again.
#[test]
fn without_a_meter_music_is_neither_applied_nor_resumed() {
    let p = g6_device::lighting_store::LightingProfile {
        name: "A".into(),
        rgb: Some([1, 2, 3]),
        effect: Some("music".into()),
        ..Default::default()
    };
    let effect_of = |meter| {
        lighting_profile_intents(&p, meter)
            .into_iter()
            .find(|(s, _)| *s == Setting::Effect)
            .map(|(_, v)| v)
    };
    assert_eq!(effect_of(true), Some(Val::Int(3)));
    assert_eq!(effect_of(false), Some(Val::Int(0)));
    let mut m = Sample::Live.model();
    m.os = crate::os::Os::MACOS;
    m.status.rgb_enabled = Some(true);
    let saved = SavedEffect {
        effect: Effect::Music,
        period: Effect::Music.default_period(),
        colour: None,
        wheel: false,
    };
    assert!(resume_cmds(&mut m, saved).is_empty());
    assert_eq!(m.effect, None);
}

/// A saved profile's effect starts at its saved period; a period the CLI wouldn't take starts the effect's default,
/// and the same effect already running at that period starts nothing.
#[test]
fn a_profile_effect_starts_at_its_saved_period() {
    let mut m = Sample::Live.model();
    m.effect = None;
    let pulsate = Val::Int(effect_index(Some(Effect::Pulsate)) as i64);
    let period_of = |cmds: &[Cmd]| match cmds {
        [Cmd::Effect(r)] => r.period,
        other => panic!("one run: {other:?}"),
    };
    let cmds = effect_cmds_at(&mut m, Some([1, 2, 3]), pulsate, Some(0.75));
    assert_eq!(period_of(&cmds), 0.75);
    assert_eq!(m.effect_period, Some(0.75));
    assert!(effect_cmds_at(&mut m, Some([1, 2, 3]), pulsate, Some(0.75)).is_empty());
    let cmds = effect_cmds_at(&mut m, Some([1, 2, 3]), pulsate, Some(3.0));
    assert_eq!(period_of(&cmds), 3.0);
    m.effect = None;
    let cmds = effect_cmds_at(&mut m, Some([1, 2, 3]), pulsate, Some(f64::NAN));
    assert_eq!(period_of(&cmds), Effect::Pulsate.default_period());
    assert_eq!(m.effect_period, None);
    // No period is the default: the same effect at another speed starts again at it, and at it starts nothing.
    m.effect_period = Some(3.0);
    let cmds = effect_cmds_at(&mut m, Some([1, 2, 3]), pulsate, None);
    assert_eq!(period_of(&cmds), Effect::Pulsate.default_period());
    assert_eq!(m.effect_period, None);
    assert!(effect_cmds_at(&mut m, Some([1, 2, 3]), pulsate, None).is_empty());
}

/// A stepped volume (Linux's capture volume: 1 dB steps, about 4 % apart at the top) that reads back a step's
/// half away still counts as taken; elsewhere one percent does.
#[test]
fn a_stepped_volume_is_judged_by_its_slack() {
    let mut m = Sample::Busy.model();
    let mx = m.mixer.as_mut().unwrap();
    mx.recording[0].slack = None;
    mx.master.slack = Some(2);
    let s = Setting::RecordingVolume(0);
    assert!(mixer_close(s, Val::Int(99), Val::Int(98), &m));
    assert!(!mixer_close(s, Val::Int(100), Val::Int(98), &m));
    m.mixer.as_mut().unwrap().recording[0].slack = Some(3);
    assert!(mixer_close(s, Val::Int(100), Val::Int(98), &m));
    assert!(mixer_close(s, Val::Int(92), Val::Int(90), &m));
    assert!(!mixer_close(s, Val::Int(94), Val::Int(90), &m));
    assert!(mixer_close(
        Setting::MasterVolume,
        Val::Int(52),
        Val::Int(50),
        &m
    ));
}

/// Every setting a profile may hold comes back as the window's setting whose write sends the command line's very
/// reports; a value no control of the window can send refuses the whole profile.
#[test]
fn a_profile_s_actions_are_the_window_s_own_writes() {
    let m = Sample::Busy.model();
    let st = m.status.clone();
    let profile = g6_cli::profile::profile_from_status(&st);
    let argv = g6_cli::profile::profile_to_argv(&profile).unwrap();
    let actions = g6_cli::profile::profile_argv_actions(&argv).unwrap();
    assert!(actions.len() > 20, "the busy sample has most settings");
    let values = profile_intents(&actions, &m).unwrap();
    assert_eq!(values.len(), actions.len());
    for ((s, v), a) in values.iter().zip(&actions) {
        assert!(s.action(*v, &m).unwrap().check().is_ok(), "{a:?}");
        assert_eq!(setting_of(a), Some((*s, *v)));
    }
    // A gain the window can't set (it sets tenths of a dB) is refused, not rounded.
    let odd = [Action::EqBand("1k".into(), "3.25".into())];
    assert!(profile_intents(&odd, &m).is_err());
    // An action no control stands for (a volume is Windows', not a profile's).
    let volume = [Action::PlaybackMute(true)];
    assert!(profile_intents(&volume, &m).is_err());
}
