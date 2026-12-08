//! The Windows sound settings flags against a fake OS: what is called, what a dry run says, and that no G6 is opened
//! for them. Nothing here touches the real Windows settings.

use std::io::Write;
use std::path::PathBuf;

use g6_cli::env::Env;
use g6_cli::run::main_with;
use g6_cli::transport::{RecordingTransport, Transport};
use g6_cli::{CliError, Io};
use g6_osaudio::settings::{DefaultRole, EndpointDefaults, OsSettings, SpeakerSetup};
use g6_osaudio::{Flow, OS_NAME};
use g6_proto::status::DeviceStatus;

/// Records every OS call; any G6 access fails the test.
#[derive(Default)]
struct FakeOs {
    calls: Vec<String>,
    fail: bool,
    /// The G6 for the command lines that also write to it.
    device: Option<RecordingTransport>,
    /// The lighting store file.
    lighting: Option<PathBuf>,
}

impl FakeOs {
    fn result(&self) -> Result<(), String> {
        if self.fail {
            Err("Windows said no".into())
        } else {
            Ok(())
        }
    }
}

impl Env for FakeOs {
    fn open_device(
        &mut self,
        _dry_run: bool,
        _debug: bool,
        _out: &mut dyn Write,
    ) -> Result<Box<dyn Transport>, CliError> {
        match &self.device {
            Some(d) => Ok(Box::new(d.clone())),
            None => panic!("a Windows setting opens no G6"),
        }
    }
    /// A G6 that answers only the firmware query: a status with no answer at all fails.
    fn read_status(&mut self) -> Result<DeviceStatus, CliError> {
        Ok(DeviceStatus {
            firmware: Some("1.0".into()),
            ..DeviceStatus::default()
        })
    }
    fn read_os_settings(&mut self) -> Option<OsSettings> {
        Some(OsSettings {
            defaults: Some(vec![EndpointDefaults {
                name: "Speakers".into(),
                flow: Flow::Playback,
                default_device: true,
                default_communication: false,
            }]),
            balance: Some(vec![(Flow::Playback, "Speakers".into(), -20)]),
        })
    }
    fn set_default_endpoint(&mut self, endpoint: &str, role: DefaultRole) -> Result<(), String> {
        self.calls
            .push(format!("default {endpoint} {}", role.name()));
        self.result()
    }
    fn set_balance(
        &mut self,
        flow: Flow,
        endpoint: Option<&str>,
        balance: i64,
    ) -> Result<(), String> {
        self.calls
            .push(format!("balance {flow:?} {endpoint:?} {balance}"));
        self.result()
    }
    fn set_speaker_setup(&mut self, setup: SpeakerSetup) -> Result<(), String> {
        self.calls.push(format!("speakers {}", setup.name()));
        self.result()
    }
    fn speaker_test(
        &mut self,
        channel: Option<&str>,
        report: &mut dyn FnMut(&str),
    ) -> Result<(), String> {
        self.calls.push(format!("speaker test {channel:?}"));
        report("playing noise on front left (FL)");
        self.result()
    }
    fn voice_test(&mut self, seconds: f64, report: &mut dyn FnMut(&str)) -> Result<(), String> {
        self.calls.push(format!("voice test {seconds}"));
        report("recording 3 s from External Mic");
        self.result()
    }
    fn lighting_store_path(&self) -> Option<PathBuf> {
        self.lighting.clone()
    }
    fn toggle_state_path(&self) -> PathBuf {
        unreachable!()
    }
    fn monotonic(&mut self) -> f64 {
        0.0
    }
    fn sleep(&mut self, _seconds: f64) {}
    fn output_meter(&mut self) -> Option<Box<dyn FnMut() -> f64>> {
        None
    }
}

fn run(args: &[&str], env: &mut FakeOs) -> (Result<(), CliError>, String) {
    let argv: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let r = main_with(
        &argv,
        env,
        &mut Io {
            out: &mut out,
            err: &mut err,
        },
    );
    (r, String::from_utf8(out).unwrap())
}

#[test]
fn set_default_endpoint_calls_windows() {
    let mut env = FakeOs::default();
    let (r, out) = run(&["--set-default-endpoint", "External Mic"], &mut env);
    assert!(r.is_ok());
    assert_eq!(env.calls, ["default External Mic Both"]);
    let what = if cfg!(target_os = "macos") {
        "default device\n"
    } else {
        "default device and default communication device\n"
    };
    assert!(
        out.contains(&format!("External Mic is now the {what}")),
        "{out}"
    );
    let (r, _) = run(
        &[
            "--set-default-endpoint",
            "Speakers",
            "--set-default-endpoint-role",
            "Communication",
        ],
        &mut env,
    );
    assert!(r.is_ok());
    assert_eq!(env.calls[1], "default Speakers Communication");
}

#[test]
fn a_dry_run_changes_nothing() {
    let mut env = FakeOs::default();
    let (r, out) = run(
        &["--dry-run", "--set-default-endpoint", "Line In"],
        &mut env,
    );
    assert!(r.is_ok());
    assert!(env.calls.is_empty());
    assert_eq!(
        out,
        if cfg!(target_os = "macos") {
            format!("dry run: would make Line In the {OS_NAME} default device\n")
        } else {
            format!(
                "dry run: would make Line In the {OS_NAME} default device and default communication device\n"
            )
        }
    );
}

#[test]
fn a_refusal_is_an_error() {
    let mut env = FakeOs {
        fail: true,
        ..FakeOs::default()
    };
    let (r, _) = run(&["--set-default-endpoint", "Speakers"], &mut env);
    assert!(matches!(r, Err(CliError::Msg(m)) if m == "Windows said no"));
}

#[test]
fn status_shows_the_defaults() {
    let mut env = FakeOs::default();
    let (_, text) = run(&["--status"], &mut env);
    assert!(
        text.contains("default device          playback Speakers; recording not a G6 endpoint"),
        "{text}"
    );
    let (_, json) = run(&["--status", "--json"], &mut env);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["windows"]["defaults"]["Speakers"]["default_device"], true);
    assert_eq!(v["windows"]["defaults"]["Speakers"]["flow"], "playback");
    assert_eq!(v["windows"]["balance"]["playback"]["Speakers"], -20);
    assert!(
        text.contains("balance                 Speakers -20"),
        "{text}"
    );
}

#[test]
fn balance_flags_set_each_endpoint() {
    let mut env = FakeOs::default();
    let (r, out) = run(
        &[
            "--playback-balance",
            "-30",
            "--mixer-recording-what-u-hear-balance",
            "100",
        ],
        &mut env,
    );
    assert!(r.is_ok(), "{out}");
    assert_eq!(
        env.calls,
        [
            "balance Playback None -30",
            "balance Recording Some(\"What U Hear\") 100"
        ]
    );
    let (r, _) = run(&["--playback-balance", "101"], &mut env);
    assert!(r.is_err());
    let (_, out) = run(
        &["--dry-run", "--mixer-recording-line-in-balance", "5"],
        &mut env,
    );
    assert_eq!(
        out,
        format!("dry run: would set the {OS_NAME} balance of Line In to +5\n")
    );
}

#[cfg(not(target_os = "macos"))]
#[test]
fn speaker_layout_sets_the_windows_speaker_setup() {
    // a speaker layout alone opens no G6 (FakeOs panics if one is opened)
    let mut env = FakeOs::default();
    let (r, out) = run(&["--dry-run", "--playback-speakers-to-7-1"], &mut env);
    assert!(r.is_ok());
    assert!(env.calls.is_empty());
    assert!(
        out.contains(&format!(
            "dry run: would set the {OS_NAME} speaker setup of the G6 playback endpoint to 7.1"
        )),
        "{out}"
    );
    let (r, out) = run(&["--playback-headphones-to-5-1"], &mut env);
    assert!(r.is_ok(), "{out}");
    assert_eq!(env.calls, ["speakers 5.1"]);
    assert!(out.contains(&format!("{OS_NAME}: speaker setup set to 5.1")));
    env.fail = true;
    let (r, _) = run(&["--playback-speakers-to-stereo"], &mut env);
    assert!(r.is_err());
}

#[test]
fn a_speaker_layout_with_a_g6_setting_still_opens_the_g6() {
    let rec = RecordingTransport::default();
    let mut env = FakeOs {
        device: Some(rec.clone()),
        ..FakeOs::default()
    };
    let (r, out) = run(&["--playback-speakers-to-5-1", "--eq", "Enabled"], &mut env);
    assert!(r.is_ok(), "{out}");
    // macOS has no speaker setup to set (see speaker_layout_has_no_speaker_setup_on_macos)
    let want: &[&str] = if cfg!(target_os = "macos") {
        &[]
    } else {
        &["speakers 5.1"]
    };
    assert_eq!(env.calls, want);
    assert!(!rec.log.borrow().hid.is_empty());
}

#[test]
fn speaker_test_plays_through_windows() {
    let mut env = FakeOs::default();
    let (r, out) = run(&["--playback-speaker-test", "all"], &mut env);
    assert!(r.is_ok());
    assert_eq!(env.calls, ["speaker test None"]);
    assert_eq!(
        out,
        "speaker test: playing noise on front left (FL)
"
    );
    let (r, _) = run(&["--playback-speaker-test", "SR"], &mut env);
    assert!(r.is_ok());
    assert_eq!(env.calls[1], "speaker test Some(\"SR\")");
    let (_, out) = run(&["--dry-run", "--playback-speaker-test", "C"], &mut env);
    assert_eq!(
        out,
        "dry run: would play the speaker test (C) on the G6
"
    );
    assert_eq!(env.calls.len(), 2);
}

#[test]
fn voice_morph_test_records_then_plays() {
    let mut env = FakeOs::default();
    let (r, out) = run(&["--recording-voice-morph-test"], &mut env);
    assert!(r.is_ok());
    assert_eq!(env.calls, ["voice test 3"]);
    assert_eq!(
        out,
        "voice test: recording 3 s from External Mic
"
    );
    let (_, out) = run(&["--dry-run", "--recording-voice-morph-test"], &mut env);
    assert_eq!(
        out,
        "dry run: would record 3 s from the G6's External Mic and play it back
"
    );
    assert_eq!(env.calls.len(), 1);
}

#[test]
fn lighting_profiles_save_apply_list_delete() {
    let dir = std::env::temp_dir().join(format!("g6-cli-lighting-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let rec = RecordingTransport::default();
    let mut env = FakeOs {
        device: Some(rec.clone()),
        lighting: Some(dir.join("lighting.txt")),
        ..FakeOs::default()
    };
    // a dry run saves nothing
    let (r, out) = run(
        &[
            "--dry-run",
            "--lighting-profile-save",
            "Blue",
            "--lighting-rgb",
            "0",
            "0",
            "255",
        ],
        &mut env,
    );
    assert!(r.is_ok(), "{out}");
    assert!(out.contains("dry run: would save lighting profile Blue: --lighting-rgb 0 0 255"));
    assert!(!dir.join("lighting.txt").exists());
    let before = rec.log.borrow().hid.len();
    let (r, out) = run(
        &[
            "--lighting-profile-save",
            "Blue",
            "--lighting-rgb",
            "0",
            "0",
            "255",
            "--lighting-volume-ring",
            "Disabled",
        ],
        &mut env,
    );
    assert!(r.is_ok(), "{out}");
    let sent = rec.log.borrow().hid.len();
    assert!(sent > before, "the options are applied too");
    let (_, out) = run(&["--lighting-profile-list"], &mut env);
    assert_eq!(
        out,
        "lighting profile Blue: --lighting-rgb 0 0 255 --lighting-volume-ring Disabled
"
    );
    // applying sends the same as the options themselves
    let (r, out) = run(&["--lighting-profile", "blue"], &mut env);
    assert!(r.is_ok(), "{out}");
    let log = rec.log.borrow().hid.clone();
    assert_eq!(log[sent..], log[before..sent]);
    // the command line's --lighting-disable wins over the profile's colour
    let before_off = rec.log.borrow().hid.len();
    let (r, out) = run(
        &["--lighting-profile", "Blue", "--lighting-disable"],
        &mut env,
    );
    assert!(r.is_ok(), "{out}");
    let off: Vec<_> = rec.log.borrow().hid[before_off..].to_vec();
    let (_, _) = run(
        &["--lighting-disable", "--lighting-volume-ring", "Disabled"],
        &mut env,
    );
    let alone: Vec<_> = rec.log.borrow().hid[before_off + off.len()..].to_vec();
    assert_eq!(off, alone);
    let (r, _) = run(&["--lighting-profile", "Red"], &mut env);
    assert!(matches!(r, Err(CliError::Msg(m)) if m.contains("expected one of Blue")));
    let (r, _) = run(&["--lighting-profile-save", "Empty"], &mut env);
    assert!(r.is_err());
    let (r, _) = run(&["--lighting-profile-delete", "Blue"], &mut env);
    assert!(r.is_ok());
    let (_, out) = run(&["--lighting-profile-list"], &mut env);
    assert_eq!(
        out,
        "no lighting profiles saved
"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_lighting_profile_name_is_checked_before_any_write() {
    let dir = std::env::temp_dir().join(format!("g6-cli-lighting-pre-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let rec = RecordingTransport::default();
    let mut env = FakeOs {
        device: Some(rec.clone()),
        lighting: Some(dir.join("lighting.txt")),
        ..FakeOs::default()
    };
    for args in [
        &[
            "--lighting-rgb",
            "0",
            "0",
            "255",
            "--set-default-endpoint",
            "Speakers",
            "--lighting-profile-delete",
            "Nope",
        ][..],
        &[
            "--lighting-rgb",
            "0",
            "0",
            "255",
            "--set-default-endpoint",
            "Speakers",
            "--lighting-profile-save",
            " Blue",
        ][..],
    ] {
        let (r, out) = run(args, &mut env);
        assert!(r.is_err(), "{args:?}: {out}");
        assert!(rec.log.borrow().hid.is_empty(), "{args:?}");
        assert!(env.calls.is_empty(), "{args:?}: {:?}", env.calls);
        assert!(!dir.join("lighting.txt").exists());
    }
    // a profile saved by the same command line can be deleted by it
    let (r, out) = run(
        &[
            "--lighting-rgb",
            "0",
            "0",
            "255",
            "--lighting-profile-save",
            "Blue",
            "--lighting-profile-delete",
            "blue",
        ],
        &mut env,
    );
    assert!(r.is_ok(), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn lighting_disable_drops_the_profile_s_effect() {
    let dir = std::env::temp_dir().join(format!("g6-cli-lighting-fx-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let rec = RecordingTransport::default();
    let mut env = FakeOs {
        device: Some(rec.clone()),
        lighting: Some(dir.join("lighting.txt")),
        ..FakeOs::default()
    };
    let (r, out) = run(
        &[
            "--lighting-profile-save",
            "Pulse",
            "--lighting-effect",
            "pulsate",
            "--lighting-effect-period",
            "2",
            "--lighting-effect-duration",
            "0",
        ],
        &mut env,
    );
    assert!(r.is_ok(), "{out}");
    let (_, out) = run(&["--lighting-profile-list"], &mut env);
    assert!(out.contains("--lighting-effect pulsate"), "{out}");
    let before = rec.log.borrow().hid.len();
    let (r, out) = run(
        &[
            "--dry-run",
            "--lighting-profile",
            "Pulse",
            "--lighting-disable",
        ],
        &mut env,
    );
    assert!(r.is_ok(), "{out}");
    let with_profile: Vec<_> = rec.log.borrow().hid[before..].to_vec();
    let (r, _) = run(&["--dry-run", "--lighting-disable"], &mut env);
    assert!(r.is_ok());
    let alone: Vec<_> = rec.log.borrow().hid[before + with_profile.len()..].to_vec();
    assert_eq!(
        with_profile, alone,
        "no effect frames after --lighting-disable"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// macOS shows the G6 as stereo: a speaker layout option says so, writes nothing and the run goes on.
#[cfg(target_os = "macos")]
#[test]
fn speaker_layout_has_no_speaker_setup_on_macos() {
    for dry in [true, false] {
        let mut env = FakeOs::default();
        let mut args = vec!["--playback-speakers-to-7-1"];
        if dry {
            args.insert(0, "--dry-run");
        }
        let (r, out) = run(&args, &mut env);
        assert!(r.is_ok(), "{out}");
        assert!(env.calls.is_empty());
        assert!(
            out.contains(g6_cli::os_settings::MAC_NO_SPEAKER_SETUP),
            "{out}"
        );
    }
}
