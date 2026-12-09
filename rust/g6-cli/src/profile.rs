//! Settings profiles: what the G6 reports, saved as a JSON map of CLI settings, and turned back into the same
//! command-line arguments when loaded. Only the settings in [`PROFILE_FLAGS`] are accepted, so
//! a profile can't switch the output, reload drivers or start an effect.

use std::path::Path;

use crate::pyval::{LoadError, PyVal, decode_text_file, dumps_indent2, loads};
use crate::{CliError, os_error};
use g6_proto::model::{DacFilter, MicEqPreset, SbxControl, VoiceMorphVoice};
use g6_proto::params::EQ_BAND_LABELS;
use g6_proto::status::DeviceStatus;

pub const PROFILE_VERSION: i64 = 1;

/// Every setting a profile may hold, in the order it is applied.
pub const PROFILE_FLAGS: [&str; 32] = [
    "playback-direct-mode",
    "playback-spdif-out-direct-mode",
    "playback-filter",
    "playback-line-out-headphone-virtualization",
    "decoder-mode",
    "sbx",
    "scout-mode",
    "sbx-surround",
    "sbx-surround-value",
    "sbx-crystalizer",
    "sbx-crystalizer-value",
    "sbx-bass",
    "sbx-bass-value",
    "sbx-smart-volume",
    "sbx-smart-volume-value",
    "sbx-dialog-plus",
    "sbx-dialog-plus-value",
    "sbx-smart-volume-special-value",
    "eq",
    "eq-preamp",
    "eq-band",
    "recording-mic-boost-db",
    "recording-voice-clarity",
    "recording-voice-clarity-noise-reduction",
    "recording-voice-clarity-aec",
    "recording-voice-clarity-smart-volume",
    "recording-voice-clarity-mic-eq",
    "recording-voice-clarity-mic-eq-preset",
    "recording-voice-morph",
    "recording-voice-morph-voice",
    "lighting-disable",
    "lighting-volume-ring",
];

/// Flags without a value.
const SWITCHES: [&str; 1] = ["lighting-disable"];

fn ed(v: bool) -> PyVal {
    PyVal::str(if v { "Enabled" } else { "Disabled" })
}

/// The CLI flag of an SBX effect ("sbx-smart-volume").
fn sbx_flag(effect: SbxControl) -> String {
    format!("sbx-{}", effect.key().replace('_', "-"))
}

/// The profile of what the G6 reported; values it couldn't read are left out.
pub fn profile_from_status(st: &DeviceStatus) -> PyVal {
    let mut s: Vec<(String, PyVal)> = Vec::new();
    let mut put = |flag: &str, v: PyVal| s.push((flag.to_string(), v));
    let put_bool = |put: &mut dyn FnMut(&str, PyVal), flag: &str, v: Option<bool>| {
        if let Some(v) = v {
            put(flag, ed(v));
        }
    };

    put_bool(&mut put, "playback-direct-mode", st.direct_mode);
    put_bool(&mut put, "playback-spdif-out-direct-mode", st.spdif_direct);
    if let Some(f) = st
        .dac_filter
        .as_deref()
        .filter(|f| DacFilter::from_name(f).is_some())
    {
        put("playback-filter", PyVal::str(f));
    }
    put_bool(
        &mut put,
        "playback-line-out-headphone-virtualization",
        st.line_out_headphone_virtualization,
    );
    if let Some(m) = st
        .decoder_mode
        .as_deref()
        .filter(|m| matches!(*m, "Normal" | "Full" | "Night"))
    {
        put("decoder-mode", PyVal::str(m));
    }
    put_bool(&mut put, "sbx", st.sbx_enabled);
    put_bool(&mut put, "scout-mode", st.scout_mode);
    if let Some(effects) = &st.sbx {
        for (effect, state) in SbxControl::ALL.into_iter().zip(effects) {
            let flag = sbx_flag(effect);
            put_bool(&mut put, &flag, state.enabled);
            if let Some(level) = state.level {
                put(&format!("{flag}-value"), PyVal::int(level));
            }
        }
    }
    // Normal writes a level of 50 %, which only the saved level then puts right: without one it is left out
    let level_known = st
        .sbx_control(SbxControl::SmartVolume)
        .is_some_and(|s| s.level.is_some());
    if let Some(m) = st.smart_volume_mode.as_deref().filter(|m| match *m {
        "Normal" => level_known,
        "Loud" | "Night" => true,
        _ => false,
    }) {
        put("sbx-smart-volume-special-value", PyVal::str(m));
    }
    put_bool(&mut put, "eq", st.eq_enabled);
    if let Some(db) = st.eq_preamp_db {
        put("eq-preamp", PyVal::Float(db));
    }
    if let Some(bands) = &st.eq_bands_db {
        let pairs = EQ_BAND_LABELS
            .iter()
            .zip(bands)
            .filter_map(|(f, db)| db.map(|db| PyVal::List(vec![PyVal::str(*f), PyVal::Float(db)])))
            .collect();
        put("eq-band", PyVal::List(pairs));
    }
    if let Some(db) = st.mic_boost_db.filter(|db| [0, 10, 20, 30].contains(db)) {
        put("recording-mic-boost-db", PyVal::int(db.into()));
    }
    let rec = st.recording.unwrap_or_default();
    // the option sets the noise reduction switch, so that is what is saved for it
    put_bool(&mut put, "recording-voice-clarity", rec.noise_reduction);
    if let Some(level) = rec
        .noise_reduction_level
        .filter(|l| (0..=100).contains(l) && l % 20 == 0)
    {
        put("recording-voice-clarity-noise-reduction", PyVal::int(level));
    }
    put_bool(
        &mut put,
        "recording-voice-clarity-aec",
        rec.acoustic_echo_cancellation,
    );
    put_bool(
        &mut put,
        "recording-voice-clarity-smart-volume",
        rec.smart_volume,
    );
    put_bool(&mut put, "recording-voice-clarity-mic-eq", rec.mic_eq);
    if let Some(p) = st
        .mic_eq_preset
        .as_deref()
        .filter(|p| MicEqPreset::from_name(p).is_some())
    {
        put("recording-voice-clarity-mic-eq-preset", PyVal::str(p));
    }
    put_bool(&mut put, "recording-voice-morph", rec.voice_morph);
    // the voice is saved only while it is heard: loading it writes the voice, which means nothing with Voice Morph off
    if let Some(v) = st
        .voice_morph_voice
        .as_deref()
        .filter(|v| rec.voice_morph == Some(true) && VoiceMorphVoice::from_name(v).is_some())
    {
        put("recording-voice-morph-voice", PyVal::str(v));
    }
    if st.rgb_enabled == Some(false) {
        put("lighting-disable", PyVal::Bool(true));
    }
    put_bool(&mut put, "lighting-volume-ring", st.ring_enabled);
    PyVal::Dict(vec![
        ("g6_profile".into(), PyVal::int(PROFILE_VERSION)),
        ("settings".into(), PyVal::Dict(s)),
    ])
}

/// The settings of a profile made by [`profile_from_status`].
pub fn settings_len(profile: &PyVal) -> usize {
    match profile.get("settings") {
        Some(PyVal::Dict(items)) => items.len(),
        _ => 0,
    }
}

/// CLI arguments that apply `profile`; an error for anything that isn't a profile setting.
pub fn profile_to_argv(profile: &PyVal) -> Result<Vec<String>, String> {
    let settings = match (profile, profile.get("g6_profile"), profile.get("settings")) {
        (PyVal::Dict(_), Some(version), Some(PyVal::Dict(settings))) if version.equals_one() => {
            settings
        }
        _ => {
            return Err(format!(
                "this is not a G6 profile file (it must be an object with \"g6_profile\": {PROFILE_VERSION} and a \
                 \"settings\" object)"
            ));
        }
    };
    let mut unknown: Vec<&str> = settings
        .iter()
        .map(|(k, _)| k.as_str())
        .filter(|k| !PROFILE_FLAGS.contains(k))
        .collect();
    if !unknown.is_empty() {
        unknown.sort_unstable();
        return Err(format!(
            "settings that a profile cannot hold: {}",
            unknown.join(", ")
        ));
    }
    let mut argv = Vec::new();
    for flag in PROFILE_FLAGS {
        let Some((_, value)) = settings.iter().find(|(k, _)| k == flag) else {
            continue;
        };
        if SWITCHES.contains(&flag) {
            match value {
                PyVal::Bool(true) => argv.push(format!("--{flag}")),
                PyVal::Bool(false) => {}
                v => {
                    return Err(format!(
                        "{flag}: expected true or false, found {}",
                        v.repr()
                    ));
                }
            }
        } else if flag == "eq-band" {
            let PyVal::List(pairs) = value else {
                return Err(format!(
                    "eq-band: expected a list of [band, dB] pairs, found {}",
                    value.repr()
                ));
            };
            for pair in pairs {
                match pair {
                    PyVal::List(p) if p.len() == 2 => {
                        argv.extend(["--eq-band".to_string(), p[0].py_str(), p[1].py_str()]);
                    }
                    _ => {
                        return Err(format!(
                            "eq-band: expected [band, dB], found {}",
                            pair.repr()
                        ));
                    }
                }
            }
        } else {
            match value {
                PyVal::Str(_) | PyVal::Int(_) | PyVal::Float(_) => {
                    argv.extend([format!("--{flag}"), value.py_str()]);
                }
                v => return Err(format!("{flag}: cannot use the value {}", v.repr())),
            }
        }
    }
    Ok(argv)
}

/// The file text of a profile: JSON indented by two spaces and a final newline, with CRLF line ends on
/// Windows.
pub fn profile_file_text(profile: &PyVal) -> String {
    let text = dumps_indent2(profile) + "\n";
    if cfg!(windows) {
        text.replace('\n', "\r\n")
    } else {
        text
    }
}

/// Write the profile of `status` to `path`; returns it. The file is replaced whole, so a save that fails leaves the
/// old profile as it was. The folder must exist.
pub fn save_profile(path: &str, status: &DeviceStatus) -> Result<PyVal, CliError> {
    let profile = profile_to_save(status)?;
    write_profile(path, &profile)?;
    Ok(profile)
}

/// The profile of `status`, refused when the G6 reported no settings. Nothing is written.
pub fn profile_to_save(status: &DeviceStatus) -> Result<PyVal, CliError> {
    let profile = profile_from_status(status);
    if settings_len(&profile) == 0 {
        return Err(CliError::msg(
            "the G6 reported no settings, so there is nothing to save",
        ));
    }
    Ok(profile)
}

/// Writes `profile` to `path`, replacing the file whole.
pub fn write_profile(path: &str, profile: &PyVal) -> Result<(), CliError> {
    g6_device::replace_file(Path::new(path), &profile_file_text(profile))
        .map_err(|e| os_error(&e, path))
}

/// The CLI arguments of the profile in `path`.
pub fn load_profile_argv(path: &str) -> Result<Vec<String>, CliError> {
    let bytes = std::fs::read(Path::new(path)).map_err(|e| os_error(&e, path))?;
    let text = decode_text_file(&bytes).map_err(CliError::Msg)?;
    let profile = match loads(&text) {
        Ok(p) => p,
        Err(LoadError::Decode(e)) => {
            return Err(CliError::Msg(format!("{path}: not valid JSON ({e})")));
        }
        Err(LoadError::Value(e)) => return Err(CliError::Msg(e)),
    };
    profile_to_argv(&profile).map_err(CliError::Msg)
}

/// Both Direct modes on in one profile: the G6 can't have had both, so the S/PDIF one is kept and Direct mode, which
/// it turns off, is left alone (as `g6 --profile-load` does when neither came from the command line).
pub fn settle_direct_modes(cli: &mut crate::args::Cli) {
    if cli.to_request().conflict().is_some() {
        cli.playback_direct_mode = None;
    }
}

/// The writes `g6 --profile-load FILE` makes, in its order, each value checked as the command line checks it (the
/// file, the settings a profile may hold, the option parser, then every action's own values). Nothing is sent. For
/// the window, which sends them through its own write path; an error says why the file is refused.
pub fn load_profile_actions(path: &str) -> Result<Vec<g6_proto::plan::Action>, String> {
    let argv = load_profile_argv(path).map_err(|e| e.to_string())?;
    profile_argv_actions(&argv)
}

/// [`load_profile_actions`] after the file is read: the profile's command-line arguments to checked actions.
pub fn profile_argv_actions(argv: &[String]) -> Result<Vec<g6_proto::plan::Action>, String> {
    if argv.is_empty() {
        return Err("the profile holds no settings".into());
    }
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let parsed = crate::run::parse_cli_args(
        argv,
        &mut crate::Io {
            out: &mut out,
            err: &mut err,
        },
    );
    let mut cli = match parsed {
        Ok(cli) => cli,
        Err(CliError::Msg(m)) => return Err(m),
        // A usage error was written as the command line says it: its first line, without "error: ".
        Err(CliError::Exit(_)) => {
            let text = String::from_utf8_lossy(&err);
            let line = text.lines().next().unwrap_or("the profile was refused");
            return Err(line.strip_prefix("error: ").unwrap_or(line).to_string());
        }
    };
    settle_direct_modes(&mut cli);
    let actions = cli.to_request().actions();
    for a in &actions {
        a.check().map_err(|e| e.0)?;
    }
    Ok(actions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use g6_proto::status::RecordingStatus;

    fn settings(st: &DeviceStatus) -> Vec<(String, PyVal)> {
        let PyVal::Dict(top) = profile_from_status(st) else {
            panic!("not a dict")
        };
        let Some((_, PyVal::Dict(s))) = top.into_iter().find(|(k, _)| k == "settings") else {
            panic!("no settings")
        };
        s
    }

    fn get<'a>(s: &'a [(String, PyVal)], k: &str) -> Option<&'a PyVal> {
        s.iter().find(|(n, _)| n == k).map(|(_, v)| v)
    }

    #[test]
    fn smart_volume_normal_is_saved_only_with_its_level() {
        let key = "sbx-smart-volume-special-value";
        let with_level = |level| {
            let mut sbx = [g6_proto::status::SbxState::default(); 5];
            sbx[SbxControl::SmartVolume.index()].level = level;
            DeviceStatus {
                sbx: Some(sbx),
                smart_volume_mode: Some("Normal".into()),
                ..DeviceStatus::default()
            }
        };
        assert!(get(&settings(&with_level(Some(70))), key).is_some());
        assert!(get(&settings(&with_level(None)), key).is_none());
        let mut night = with_level(None);
        night.smart_volume_mode = Some("Night".into());
        assert!(get(&settings(&night), key).is_some());
    }

    #[test]
    fn voice_morph_and_its_voice_are_saved_while_on() {
        let mut st = DeviceStatus {
            recording: Some(RecordingStatus {
                voice_morph: Some(true),
                ..RecordingStatus::default()
            }),
            voice_morph_voice: Some("DEEP_VOICE".into()),
            ..DeviceStatus::default()
        };
        let s = settings(&st);
        assert_eq!(
            get(&s, "recording-voice-morph"),
            Some(&PyVal::str("Enabled"))
        );
        assert_eq!(
            get(&s, "recording-voice-morph-voice"),
            Some(&PyVal::str("DEEP_VOICE"))
        );
        assert_eq!(
            profile_to_argv(&profile_from_status(&st)).unwrap(),
            [
                "--recording-voice-morph",
                "Enabled",
                "--recording-voice-morph-voice",
                "DEEP_VOICE"
            ]
        );
        // values that are no voice are left out
        st.voice_morph_voice = Some("CUSTOM".into());
        assert_eq!(get(&settings(&st), "recording-voice-morph-voice"), None);
        // with Voice Morph off only the switch is saved
        st.voice_morph_voice = Some("ROBOT".into());
        st.recording = Some(RecordingStatus {
            voice_morph: Some(false),
            ..RecordingStatus::default()
        });
        let s = settings(&st);
        assert_eq!(
            get(&s, "recording-voice-morph"),
            Some(&PyVal::str("Disabled"))
        );
        assert_eq!(get(&s, "recording-voice-morph-voice"), None);
    }

    /// The window's loader: every value checked as the command line checks it, nothing sent; both Direct modes on
    /// keep the S/PDIF one, as `g6 --profile-load` does.
    #[test]
    fn profile_actions_are_checked_and_ordered_as_the_command_line_s() {
        use g6_proto::plan::Action;
        let argv = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let a = profile_argv_actions(&argv(&[
            "--sbx",
            "Enabled",
            "--playback-direct-mode",
            "Enabled",
            "--playback-spdif-out-direct-mode",
            "Enabled",
        ]))
        .unwrap();
        assert!(a.contains(&Action::SpdifOutDirectMode(true)));
        assert!(!a.iter().any(|x| matches!(x, Action::DirectMode(_))));
        assert!(profile_argv_actions(&[]).is_err());
        let e = profile_argv_actions(&argv(&["--sbx-surround-value", "500"])).unwrap_err();
        assert!(e.contains("500"), "{e}");
        let e = profile_argv_actions(&argv(&["--eq-band", "3k", "2"])).unwrap_err();
        assert!(e.contains("3k"), "{e}");
    }
}
