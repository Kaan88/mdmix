//! Linux's ALSA clock source following Direct mode, against a fake system: what is written, what a dry run says,
//! what `--status` shows, and the error when the clock source does not follow. Nothing here touches ALSA.

use std::io::Write;
use std::path::PathBuf;

use g6_cli::env::Env;
use g6_cli::run::main_with;
use g6_cli::transport::{RecordingTransport, Transport};
use g6_cli::{CliError, Io};
use g6_osaudio::OS_NAME;
use g6_osaudio::clock::{ClockError, ClockSource};
use g6_proto::commands;
use g6_proto::status::DeviceStatus;

#[test]
fn a_clock_source_failure_names_the_options_not_sent() {
    let mut env = FakeClock::on("DSP Clock");
    env.fail = Some("busy".into());
    let e = message(
        run(
            &[
                "--playback-direct-mode",
                "Enabled",
                "--eq",
                "Enabled",
                "--sbx-surround",
                "Enabled",
                "--sbx-surround-value",
                "40",
                "--mixer-recording-line-in-volume",
                "30",
                "--playback-balance",
                "10",
            ],
            &mut env,
        )
        .0,
    );
    assert!(
        e.ends_with(
            "Not sent: --mixer-recording-line-in-volume, --sbx-surround, --sbx-surround-value, --eq, --playback-balance."
        ),
        "{e}"
    );
    // only Direct mode went to the G6
    assert_eq!(env.device.log.borrow().hid, commands::direct_mode(true));
    let mut env = FakeClock::on("DSP Clock");
    env.fail = Some("busy".into());
    let e = message(run(&["--playback-direct-mode", "Enabled"], &mut env).0);
    assert!(e.ends_with("Nothing after it was left to send."), "{e}");
}

/// Every action of a broad command line maps to an option `--help` lists.
#[test]
fn every_action_names_a_real_option() {
    let argv: Vec<String> = [
        "--set-output Speakers --playback-mute Enabled --playback-volume 10 --playback-speakers-to-stereo",
        "--playback-headphones-to-7-1 --playback-direct-mode Enabled --playback-spdif-out-direct-mode Disabled",
        "--decoder-mode Normal --lighting-disable --lighting-rgb 1 2 3 --lighting-volume-ring Enabled",
        "--mixer-playback-mute Enabled --mixer-monitoring-line-in-mute Enabled --mixer-monitoring-spdif-in-volume 10",
        "--mixer-recording-what-u-hear-volume 10 --recording-mute Enabled --recording-mic-recording-volume 10",
        "--recording-mic-boost-db 10 --recording-mic-monitoring-mute Enabled --recording-mic-monitoring-volume 10",
        "--recording-voice-clarity Enabled --recording-voice-clarity-noise-reduction 20",
        "--recording-voice-clarity-aec Enabled --recording-voice-clarity-smart-volume Enabled",
        "--recording-voice-clarity-mic-eq Enabled --recording-voice-morph Enabled --sbx-dialog-plus Enabled",
        "--sbx-smart-volume-value 20 --sbx-smart-volume-special-value Loud --sbx Enabled --scout-mode Disabled",
        "--eq Enabled --eq-preamp 1 --eq-band 1k 2 --playback-line-out-headphone-virtualization Enabled",
    ]
    .join(" ")
    .split_whitespace()
    .map(String::from)
    .collect();
    let cli = g6_cli::args::parse(&argv).expect("the command line parses");
    let help = g6_cli::args::render_help();
    let actions = cli.to_request().actions();
    assert!(actions.len() > 30, "{}", actions.len());
    for a in &actions {
        let flag = g6_cli::run::option_of(a);
        assert!(
            help.contains(&format!("{flag} ")) || help.contains(&format!("{flag}\n")),
            "{a:?} -> {flag}"
        );
    }
}

/// A G6 on ALSA card 3 whose clock source is `item` (`None`: no clock source to follow, as on Windows).
struct FakeClock {
    item: Option<Result<String, String>>,
    /// The next follow fails with this.
    fail: Option<String>,
    follows: Vec<bool>,
    direct: Option<bool>,
    /// What the one-query Direct mode read answers after the write (`None`: no answer), once
    /// `direct_reads` (answered first, in order) has run out.
    direct_now: Option<bool>,
    direct_reads: Vec<Option<bool>>,
    /// With nothing else to answer, the Direct mode just sent (a G6 that took it); off: no answer.
    echo: bool,
    /// How many times it was asked.
    asked: usize,
    /// How many G6s HID lists (`None`: not told).
    g6s: Option<usize>,
    device: RecordingTransport,
}

impl FakeClock {
    fn on(item: &str) -> FakeClock {
        FakeClock {
            item: Some(Ok(item.into())),
            fail: None,
            follows: Vec::new(),
            direct: Some(false),
            direct_now: None,
            echo: true,
            direct_reads: Vec::new(),
            asked: 0,
            g6s: Some(1),
            device: RecordingTransport::default(),
        }
    }
}

impl Env for FakeClock {
    fn open_device(
        &mut self,
        _dry_run: bool,
        _debug: bool,
        _out: &mut dyn Write,
    ) -> Result<Box<dyn Transport>, CliError> {
        Ok(Box::new(self.device.clone()))
    }
    fn read_status(&mut self) -> Result<DeviceStatus, CliError> {
        Ok(DeviceStatus {
            firmware: Some("2.1.250903.1324".into()),
            direct_mode: self.direct,
            ..DeviceStatus::default()
        })
    }
    fn read_clock_source(&mut self) -> Option<Result<ClockSource, String>> {
        self.item
            .clone()
            .map(|r| r.map(|item| ClockSource { card: 3, item }))
    }
    fn read_direct_mode(&mut self) -> Result<Option<bool>, CliError> {
        self.asked += 1;
        if !self.direct_reads.is_empty() {
            return Ok(self.direct_reads.remove(0));
        }
        if self.direct_now.is_some() || !self.echo {
            return Ok(self.direct_now);
        }
        // a G6 that took what it was sent: the last Direct mode reports in the device's log
        let hid = self.device.log.borrow().hid.clone();
        Ok(if hid.ends_with(&commands::direct_mode(true)) {
            Some(true)
        } else if hid.ends_with(&commands::direct_mode(false)) {
            Some(false)
        } else {
            self.direct
        })
    }
    fn hid_g6_count(&mut self) -> Option<usize> {
        self.g6s
    }
    fn follow_clock_source(&mut self, direct: bool) -> Result<Option<u32>, ClockError> {
        self.follows.push(direct);
        if let Some(e) = self.fail.take() {
            return Err(ClockError::not_set(e));
        }
        let want = g6_osaudio::clock::item_for(direct);
        if self.item == Some(Ok(want.into())) {
            return Ok(None);
        }
        self.item = Some(Ok(want.into()));
        Ok(Some(3))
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

fn run(args: &[&str], env: &mut FakeClock) -> (Result<(), CliError>, String) {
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

fn message(r: Result<(), CliError>) -> String {
    match r {
        Err(CliError::Msg(m)) => m,
        other => panic!("not an error message: {other:?}"),
    }
}

#[test]
fn direct_mode_on_sets_stereo_direct_after_the_g6() {
    let mut env = FakeClock::on("DSP Clock");
    let (r, out) = run(&["--playback-direct-mode", "Enabled"], &mut env);
    assert!(r.is_ok(), "{out}");
    assert_eq!(env.device.log.borrow().hid, commands::direct_mode(true));
    assert_eq!(env.follows, [true]);
    assert!(
        out.ends_with(&format!(
            "{OS_NAME}: clock source set to 'Stereo Direct' (amixer -c 3 cset iface=MIXER,name='Speaker Clock Source' 'Stereo Direct')\n"
        )),
        "{out}"
    );
}

#[test]
fn direct_mode_off_sets_dsp_clock_and_a_right_one_is_left() {
    let mut env = FakeClock::on("Stereo Direct");
    let (r, out) = run(&["--playback-direct-mode", "Disabled"], &mut env);
    assert!(r.is_ok(), "{out}");
    assert_eq!(env.item, Some(Ok("DSP Clock".into())));
    let (r, out) = run(&["--playback-direct-mode", "Disabled"], &mut env);
    assert!(r.is_ok(), "{out}");
    assert!(
        out.ends_with(&format!("{OS_NAME}: clock source already 'DSP Clock'\n")),
        "{out}"
    );
}

#[test]
fn a_dry_run_prints_the_amixer_step_and_writes_nothing() {
    let mut env = FakeClock::on("DSP Clock");
    let (r, out) = run(
        &["--dry-run", "--playback-direct-mode", "Enabled"],
        &mut env,
    );
    assert!(r.is_ok(), "{out}");
    assert!(env.follows.is_empty());
    assert!(
        out.contains(
            "dry run: would run amixer -c 3 cset iface=MIXER,name='Speaker Clock Source' 'Stereo Direct'\n"
        ),
        "{out}"
    );
    let (_, out) = run(
        &["--dry-run", "--playback-direct-mode", "Disabled"],
        &mut env,
    );
    assert!(
        out.contains("dry run: the clock source (Speaker Clock Source) is already 'DSP Clock'\n"),
        "{out}"
    );
    assert!(env.follows.is_empty());
}

#[test]
fn a_clock_source_that_does_not_follow_is_an_error_after_the_g6() {
    let mut env = FakeClock::on("DSP Clock");
    env.fail = Some("`amixer ...` failed: Device or resource busy".into());
    let (r, _) = run(&["--playback-direct-mode", "Enabled"], &mut env);
    let e = message(r);
    assert!(
        e.starts_with("Direct mode was turned on on the G6, but the clock source was not set to 'Stereo Direct' (`amixer ...` failed: Device or resource busy)."),
        "{e}"
    );
    // the G6 got its write first
    assert_eq!(env.device.log.borrow().hid, commands::direct_mode(true));
    // a missing control: the read says why, nothing is written
    let mut env = FakeClock::on("DSP Clock");
    env.item = Some(Err(
        "the G6's ALSA card 3 has no 'Speaker Clock Source' control".into(),
    ));
    let e = message(run(&["--playback-direct-mode", "Enabled"], &mut env).0);
    assert!(e.contains("has no 'Speaker Clock Source' control"), "{e}");
    assert!(env.follows.is_empty());
}

#[test]
fn two_g6s_or_a_direct_mode_that_did_not_take_leave_the_clock_alone() {
    let mut env = FakeClock::on("DSP Clock");
    env.g6s = Some(2);
    let e = message(run(&["--playback-direct-mode", "Enabled"], &mut env).0);
    assert!(e.contains("2 G6s are connected"), "{e}");
    assert!(env.follows.is_empty());
    // the HID change itself went ahead
    assert_eq!(env.device.log.borrow().hid, commands::direct_mode(true));
    // still the old value after every ask: left alone
    let mut env = FakeClock::on("DSP Clock");
    env.direct_now = Some(false);
    let e = message(run(&["--playback-direct-mode", "Enabled"], &mut env).0);
    assert!(
        e.contains("the G6 reads Direct mode off right after it was turned on"),
        "{e}"
    );
    assert!(env.follows.is_empty());
    assert_eq!(env.asked, g6_osaudio::clock::POLL_TRIES);
    // a read that agrees goes ahead
    let mut env = FakeClock::on("DSP Clock");
    env.direct_now = Some(true);
    assert!(
        run(&["--playback-direct-mode", "Enabled"], &mut env)
            .0
            .is_ok()
    );
    assert_eq!(env.follows, [true]);
}

/// The owner's bug: right after turning Direct mode on, the G6 still answered "off" for a moment, and the clock was
/// left on DSP Clock. It is asked again until it settles.
#[test]
fn a_g6_still_settling_is_asked_again_before_the_clock_follows() {
    let mut env = FakeClock::on("DSP Clock");
    env.direct_reads = vec![Some(false), Some(false), Some(true)];
    let (r, out) = run(&["--playback-direct-mode", "Enabled"], &mut env);
    assert!(r.is_ok(), "{out}");
    assert_eq!(env.asked, 3);
    assert_eq!(env.follows, [true]);
    assert_eq!(env.item, Some(Ok("Stereo Direct".into())));
}

/// Direct mode already on with DSP Clock (the owner's G6 now): sending Direct mode on again repairs the clock.
#[test]
fn direct_mode_on_again_repairs_a_clock_left_on_dsp() {
    let mut env = FakeClock::on("DSP Clock");
    env.direct = Some(true);
    env.direct_now = Some(true);
    let (_, out) = run(&["--status"], &mut env);
    assert!(
        out.contains("`g6 --playback-direct-mode Enabled` sets it"),
        "{out}"
    );
    let (r, out) = run(&["--playback-direct-mode", "Enabled"], &mut env);
    assert!(r.is_ok(), "{out}");
    assert_eq!(env.follows, [true]);
    assert!(out.contains("clock source set to 'Stereo Direct'"), "{out}");
}

/// Fail closed: no Direct mode after the write, or a G6 count that can't be read, leaves the clock alone; the message
/// says why and names the repair.
#[test]
fn an_unconfirmed_direct_mode_or_an_unknown_count_leaves_the_clock() {
    let mut env = FakeClock::on("DSP Clock");
    env.echo = false;
    let e = message(run(&["--playback-direct-mode", "Enabled"], &mut env).0);
    assert!(
        e.starts_with("Direct mode on was sent to the G6, but it could not be confirmed (the G6 gave no Direct mode after the write); the clock source was left at 'DSP Clock'."),
        "{e}"
    );
    assert!(
        e.contains("Send `g6 --playback-direct-mode Enabled` again once the G6 answers, or check with `g6 --status`."),
        "{e}"
    );
    assert!(env.follows.is_empty());
    assert_eq!(env.asked, g6_osaudio::clock::POLL_TRIES);
    // the HID change itself went ahead
    assert_eq!(env.device.log.borrow().hid, commands::direct_mode(true));
    let mut env = FakeClock::on("DSP Clock");
    env.g6s = None;
    let e = message(run(&["--playback-direct-mode", "Enabled"], &mut env).0);
    assert!(e.contains("could not be counted"), "{e}");
    assert!(env.follows.is_empty());
}

#[test]
fn without_a_clock_source_nothing_is_said() {
    let mut env = FakeClock::on("DSP Clock");
    env.item = None;
    let (r, out) = run(&["--playback-direct-mode", "Enabled"], &mut env);
    assert!(r.is_ok());
    assert!(!out.contains("clock source"), "{out}");
    assert!(env.follows.is_empty());
}

#[test]
fn spdif_direct_follows_only_when_it_turns_direct_mode_off() {
    // Direct mode was off: S/PDIF-out Direct sends no Direct mode change, the clock is left alone
    let mut env = FakeClock::on("Stereo Direct");
    let (r, out) = run(&["--playback-spdif-out-direct-mode", "Enabled"], &mut env);
    assert!(r.is_ok(), "{out}");
    assert!(env.follows.is_empty());
}

#[test]
fn status_shows_the_clock_source_and_a_mismatch() {
    let mut env = FakeClock::on("DSP Clock");
    env.direct = Some(false);
    let (_, out) = run(&["--status"], &mut env);
    assert!(
        out.contains("  clock source (ALSA)     DSP Clock\n"),
        "{out}"
    );
    env.direct = Some(true);
    let (_, out) = run(&["--status"], &mut env);
    assert!(
        out.contains(
            "clock source (ALSA)     DSP Clock (does not match direct mode on: ALSA should say 'Stereo Direct'; `g6 --playback-direct-mode Enabled` sets it)\n"
        ),
        "{out}"
    );
    let (_, out) = run(&["--status", "--json"], &mut env);
    assert!(out.contains("\"clock_source\": \"DSP Clock\""), "{out}");
    env.item = None;
    let (_, out) = run(&["--status"], &mut env);
    assert!(!out.contains("clock source"), "{out}");
    let (_, out) = run(&["--status", "--json"], &mut env);
    assert!(!out.contains("clock_source"), "{out}");
}

/// The options after a stop include the lighting store's, in the order the run would have done them.
#[test]
fn later_options_name_the_lighting_store_options() {
    let argv: Vec<String> = [
        "--lighting-rgb",
        "1",
        "2",
        "3",
        "--lighting-profile-save",
        "Mine",
        "--lighting-profile-delete",
        "Old",
        "--lighting-profile-list",
        "--set-default-endpoint",
        "Speakers",
        "--lighting-effect",
        "cycle",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let cli = g6_cli::args::parse(&argv).expect("the command line parses");
    let rest = cli.to_request().actions();
    assert_eq!(
        g6_cli::run::later_options(&cli, &rest),
        [
            "--lighting-rgb",
            "--lighting-profile-save",
            "--lighting-profile-delete",
            "--lighting-profile-list",
            "--set-default-endpoint",
            "--lighting-effect",
        ]
    );
}
