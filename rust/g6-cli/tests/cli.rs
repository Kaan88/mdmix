//! The CLI end to end, without a device: every flag still parses and produces the command bytes recorded in
//! `tests/vectors/writes.json`, and the help text, dry-run output and status output match the plain-text snapshots in
//! `tests/snapshots/`. After an intended change of wording, regenerate the snapshots with
//! `UPDATE_SNAPSHOTS=1 cargo test -p g6-cli` and read the diff.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::PathBuf;

use g6_cli::args;
use g6_cli::env::{Env, open_dry_run_device};
use g6_cli::profile::{load_profile_argv, profile_file_text, profile_from_status, profile_to_argv};
use g6_cli::pyval::loads;
use g6_cli::run::{main_with, parse_cli_args, without_option};
use g6_cli::transport::{FakeTransport, RecordingTransport, Transport};
use g6_cli::{CliError, Io};
use g6_device::Lookup;
use g6_osaudio::OS_NAME;
use g6_proto::status::{DeviceStatus, collect_status};
use g6_proto::wire::{HidReport, hex, pad_report, unhex};
use serde_json::Value;

fn manifest() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read_json(path: PathBuf) -> Value {
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).expect("valid JSON")
}

fn writes_vectors() -> Value {
    read_json(manifest().join("../../tests/vectors/writes.json"))
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_string())
        .collect()
}

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

/// Compare `actual` with `tests/snapshots/{name}.txt`; with `UPDATE_SNAPSHOTS=1` write it instead.
fn snapshot(name: &str, actual: &str) {
    let path = manifest()
        .join("tests/snapshots")
        .join(format!("{name}.txt"));
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        // The snapshots are Windows' wording, shared by every platform.
        assert_eq!(
            OS_NAME, "Windows",
            "update the snapshots on Windows: elsewhere the wording differs"
        );
        std::fs::write(&path, actual).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e} (UPDATE_SNAPSHOTS=1 creates it)", path.display()))
        .replace("\r\n", "\n");
    // The snapshots are Windows' wording; elsewhere the OS's name stands where Windows' does.
    let want = if OS_NAME == "Windows" {
        want
    } else {
        let lines: Vec<String> = want
            .split_inclusive('\n')
            .map(|l| {
                if l.starts_with("dry run: would") || l.starts_with("Windows: ") {
                    l.replace("Windows", OS_NAME)
                } else {
                    // the heading of the default-device options, in this system's words
                    l.replace(
                        "Windows sound settings (default device and balance also on macOS; not on Linux yet)",
                        args::WINDOWS,
                    )
                }
            })
            .collect();
        lines.concat()
    };
    assert_eq!(actual, want, "snapshot {name} differs");
}

/// A fresh empty directory under the system temp dir, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("g6-cli-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

type Exchanges = Vec<(Vec<u8>, Option<HidReport>)>;

fn exchanges(v: &Value) -> Exchanges {
    v.as_array()
        .unwrap()
        .iter()
        .map(|e| {
            let q = unhex(e["query"].as_str().unwrap()).unwrap();
            let a = e["response"]
                .as_str()
                .map(|r| pad_report(&unhex(r).unwrap()).unwrap());
            (q, a)
        })
        .collect()
}

/// The status transcript of a real G6 (`tests/vectors/status_live.json`).
fn live_exchanges() -> Exchanges {
    exchanges(&read_json(manifest().join("../../tests/vectors/status_live.json"))["exchanges"])
}

fn status_from(ex: &Exchanges) -> DeviceStatus {
    let mut device = FakeTransport::new(ex.clone());
    collect_status(|q| device.query(q))
}

enum Device {
    Recording(RecordingTransport),
    Switching(
        RecordingTransport,
        Option<Option<g6_proto::model::Output>>,
        f64,
        Option<Option<g6_proto::model::Output>>,
    ),
    /// A real G6 whose every HID write fails, as an open or write error does.
    Failing,
    /// A dry run whose device lookup found this.
    DryRun(Lookup),
}

/// The outside world for a test run: a fixed device, a status transcript, a toggle file in a temp dir and a clock
/// that never moves.
struct TestEnv {
    device: Device,
    status: Option<Exchanges>,
    toggle: PathBuf,
}

impl TestEnv {
    fn dry(toggle: PathBuf) -> Self {
        TestEnv {
            device: Device::DryRun(Lookup::NoDevice),
            status: None,
            toggle,
        }
    }
}

impl Env for TestEnv {
    fn open_device(
        &mut self,
        dry_run: bool,
        debug: bool,
        out: &mut dyn Write,
    ) -> Result<Box<dyn Transport>, CliError> {
        match &self.device {
            // a real run only ever reaches the recording transport
            Device::DryRun(_) => assert!(dry_run, "only a recording device runs for real"),
            Device::Recording(_) | Device::Switching(..) | Device::Failing => {}
        }
        match &self.device {
            Device::Recording(r) | Device::Switching(r, ..) => Ok(Box::new(r.clone())),
            Device::Failing => Ok(Box::new(Failing)),
            Device::DryRun(lookup) => open_dry_run_device(Ok(lookup.clone()), debug, out),
        }
    }

    fn read_status(&mut self) -> Result<DeviceStatus, CliError> {
        match &self.status {
            Some(ex) => Ok(status_from(ex)),
            None => panic!("this run shouldn't read the status"),
        }
    }

    fn read_status_checked(&mut self) -> Result<(DeviceStatus, Option<String>), CliError> {
        let status = self.read_status()?;
        Ok((status, STATUS_READ_ERROR.with(|e| e.borrow().clone())))
    }

    /// Recorded, never made.
    fn os_volume(&mut self, write: &g6_cli::os_volume::OsVolume) -> Result<(), String> {
        if OS_FAIL.with(|f| f.get()) {
            return Err("Windows said no".into());
        }
        OS_WRITES.with(|w| w.borrow_mut().push(write.clone()));
        Ok(())
    }

    /// No transcript: the G6 can't be read (a dry run without one).
    fn read_output(&mut self) -> Result<Option<g6_proto::model::Output>, CliError> {
        if G6_UNPLUGGED.with(|u| u.get()) {
            return Err(CliError::msg(g6_device::STATUS_NOT_FOUND));
        }
        if OUTPUT_READ_FAILS.with(|n| n.replace(n.get().saturating_sub(1))) > 0 {
            return Err(CliError::msg("the read timed out"));
        }
        if let Device::Switching(rec, scripted, now, after_settle) = &self.device {
            use g6_proto::{commands::select_output, model::Output};
            if let Some(to) = [Output::Speakers, Output::Headphones]
                .into_iter()
                .find(|&o| {
                    let reports = select_output(o);
                    rec.log
                        .borrow()
                        .hid
                        .windows(reports.len())
                        .any(|r| r == reports)
                })
            {
                if *now >= 0.15
                    && let Some(answer) = after_settle
                {
                    return Ok(*answer);
                }
                return Ok(scripted.unwrap_or(Some(to)));
            }
            if let Some(output) = BEFORE_SWITCH_OUTPUT.with(std::cell::Cell::get) {
                return Ok(Some(output));
            }
        }
        match &self.status {
            Some(ex) => Ok(status_from(ex)
                .output
                .as_deref()
                .and_then(g6_proto::model::Output::from_name)),
            None => Err(CliError::msg("no G6 in this test")),
        }
    }

    fn toggle_state_path(&self) -> PathBuf {
        self.toggle.clone()
    }

    /// Next to the toggle file: never the real per-user lighting store.
    fn lighting_store_path(&self) -> Option<PathBuf> {
        Some(self.toggle.with_file_name("lighting.txt"))
    }

    /// Next to the toggle file, in the test's own temp folder.
    fn output_memory_path(&self) -> Option<PathBuf> {
        Some(self.toggle.with_file_name("output-memory.txt"))
    }

    fn monotonic(&mut self) -> f64 {
        match self.device {
            Device::Switching(_, _, now, _) => now,
            _ => 0.0,
        }
    }

    fn sleep(&mut self, seconds: f64) {
        if let Device::Switching(_, _, now, _) = &mut self.device {
            *now += seconds;
        }
    }

    fn output_meter(&mut self) -> Option<Box<dyn FnMut() -> f64>> {
        None
    }
}

/// Every write fails.
struct Failing;

impl Transport for Failing {
    fn is_hid_available_to(
        &mut self,
        _out: &mut dyn Write,
        _err: &mut dyn Write,
    ) -> Result<bool, CliError> {
        Ok(true)
    }
    fn send_hid(&mut self, _r: &[HidReport], _out: &mut dyn Write) -> Result<(), CliError> {
        Err(CliError::msg(
            "could not open the G6 at test: access denied",
        ))
    }
}

thread_local! {
    /// The Windows volume and mute writes a test's runs made (each test runs on its own thread).
    static OS_WRITES: std::cell::RefCell<Vec<g6_cli::os_volume::OsVolume>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// Whether those writes fail.
    static OS_FAIL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether the output read finds no G6, as an unplugged one gives.
    static G6_UNPLUGGED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// How many output reads fail before they answer, as a G6 that times out once does.
    static OUTPUT_READ_FAILS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static BEFORE_SWITCH_OUTPUT: std::cell::Cell<Option<g6_proto::model::Output>> =
        const { std::cell::Cell::new(None) };
    /// The error a status read meets part way, as a G6 unplugged mid-read gives.
    static STATUS_READ_ERROR: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

struct Output {
    result: Result<(), CliError>,
    out: String,
    err: String,
}

fn run(args: &[String], env: &mut TestEnv) -> Output {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let result = main_with(
        args,
        env,
        &mut Io {
            out: &mut out,
            err: &mut err,
        },
    );
    Output {
        result,
        out: String::from_utf8(out).unwrap(),
        err: String::from_utf8(err).unwrap(),
    }
}

/// What the `g6` binary shows and returns: stdout, stderr (with the final `error: ...`) and the exit code.
fn shown(o: Output) -> (String, String, i32) {
    let mut err = o.err.into_bytes();
    let code = g6_cli::finish(o.result, &mut err);
    (o.out, String::from_utf8(err).unwrap(), code)
}

fn dry(args: &[String]) -> Vec<String> {
    std::iter::once("--dry-run".to_string())
        .chain(args.iter().cloned())
        .collect()
}

/// The USB Audio Control requests g6-proto builds for a command line's volume and mute options.
fn usb_of(args: &[String]) -> Vec<g6_proto::wire::UsbRequest> {
    struct NoHost;
    impl g6_proto::plan::Host for NoHost {
        fn toggle_target(&mut self) -> Result<g6_proto::model::Output, g6_proto::wire::ProtoError> {
            Ok(g6_proto::model::Output::Speakers)
        }
        fn current_output(&mut self) -> g6_proto::model::Output {
            g6_proto::model::Output::Headphones
        }
    }
    let Ok(cli) = g6_cli::args::parse(args) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for a in cli.to_request().actions().iter().filter(|a| a.is_usb()) {
        for b in a.batches(&mut NoHost).unwrap_or_default() {
            if let g6_proto::wire::Batch::Usb(r) = b {
                out.extend(r);
            }
        }
    }
    out
}

/// The Windows writes a run printed (a dry run's "would set", a real run's "Windows: set").
fn windows_lines(out: &str) -> Vec<String> {
    out.lines()
        .filter(|l| {
            l.starts_with("dry run: would set") || l.starts_with(&format!("{OS_NAME}: set"))
        })
        .map(str::to_string)
        .collect()
}

/// The vectors store a report without its trailing zeros.
fn stripped_hex(r: &HidReport) -> String {
    let end = r.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1);
    hex(&r[..end])
}

/// Runs one recorded case; returns what didn't match, and the case as this code sends it (`None` when the run
/// failed: there is nothing to record).
fn replay(case: &Value, tmp: &TempDir) -> (Option<String>, Option<Value>) {
    let args = strings(&case["argv"]);
    let toggle = tmp.0.join("toggle");
    // the vectors assume the toggle state says Speakers was set last
    std::fs::write(&toggle, "Speakers").unwrap();
    let rec = RecordingTransport::default();
    let mut env = TestEnv {
        device: Device::Recording(rec.clone()),
        status: None,
        toggle,
    };
    let o = run(&dry(&args), &mut env);
    if let Err(e) = o.result {
        return (Some(format!("{args:?}: failed: {e}\n{}", o.err)), None);
    }
    let log = rec.log.borrow();
    let hid: Vec<String> = log.hid.iter().map(stripped_hex).collect();
    let want_hid = strings(&case["hid"]);
    // the vectors keep the USB requests the Python tool sent; the CLI now writes these through Windows, so they are
    // checked against what g6-proto builds for the same command line
    let usb: Vec<Vec<String>> = usb_of(&args)
        .iter()
        .map(|u| {
            vec![
                format!("{:02x}", u.bm_request_type),
                format!("{:02x}", u.b_request),
                hex(&u.w_value),
                hex(&u.w_index),
                hex(&u.w_length),
                hex(&u.data),
            ]
        })
        .collect();
    let keys = [
        "bmRequestType",
        "bRequest",
        "wValue",
        "wIndex",
        "wLength",
        "data",
    ];
    let want_usb: Vec<Vec<String>> = case["usb"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|u| {
                    keys.iter()
                        .map(|k| u[*k].as_str().unwrap().to_string())
                        .collect()
                })
                .collect()
        })
        .unwrap_or_default();
    let mut got = serde_json::json!({"argv": case["argv"], "hid": hid});
    if !usb.is_empty() {
        got["usb"] = usb
            .iter()
            .map(|u| {
                keys.iter()
                    .zip(u)
                    .map(|(k, v)| ((*k).to_string(), Value::from(v.as_str())))
                    .collect::<serde_json::Map<_, _>>()
                    .into()
            })
            .collect::<Vec<Value>>()
            .into();
    }
    let problem = if hid != want_hid {
        Some(format!("{args:?}: HID\n got  {hid:?}\n want {want_hid:?}"))
    } else if usb != want_usb {
        Some(format!("{args:?}: USB\n got  {usb:?}\n want {want_usb:?}"))
    } else {
        None
    };
    (problem, Some(got))
}

/// writes.json as text: one-space indent, keys in the file's own order.
fn vectors_text(note: &str, cases: &[Value]) -> String {
    let q = |s: &str| Value::from(s).to_string();
    let list = |items: Vec<String>, pad: &str| {
        if items.is_empty() {
            "[]".to_string()
        } else {
            format!("[\n{pad} {}\n{pad}]", items.join(&format!(",\n{pad} ")))
        }
    };
    let keys = [
        "bmRequestType",
        "bRequest",
        "wValue",
        "wIndex",
        "wLength",
        "data",
    ];
    let mut out = Vec::new();
    for c in cases {
        let strs = |k: &str, pad: &str| list(strings(&c[k]).iter().map(|x| q(x)).collect(), pad);
        let mut fields = vec![
            format!("   \"argv\": {}", strs("argv", "   ")),
            format!("   \"hid\": {}", strs("hid", "   ")),
        ];
        if let Some(usb) = c["usb"].as_array() {
            let reqs = usb
                .iter()
                .map(|u| {
                    let f: Vec<String> = keys
                        .iter()
                        .map(|k| format!("     {}: {}", q(k), q(u[*k].as_str().unwrap())))
                        .collect();
                    format!("{{\n{}\n    }}", f.join(",\n"))
                })
                .collect();
            fields.push(format!("   \"usb\": {}", list(reqs, "   ")));
        }
        out.push(format!("{{\n{}\n  }}", fields.join(",\n")));
    }
    format!(
        "{{\n \"note\": {},\n \"cases\": {}\n}}\n",
        q(note),
        list(out, " ")
    )
}

/// Every recorded command line, run through the parser and a recording transport, sends the recorded bytes. With
/// `UPDATE_VECTORS=1` the file is written from what the code sends instead; read the diff before committing it.
#[test]
fn every_write_vector() {
    let v = writes_vectors();
    let cases = v["cases"].as_array().unwrap().clone();
    assert!(cases.len() > 200, "writes.json looks truncated");
    let tmp = TempDir::new("writes");
    let results: Vec<_> = cases.iter().map(|c| replay(c, &tmp)).collect();
    if std::env::var_os("UPDATE_VECTORS").is_some() {
        // a case that fails to run is an error, never a vector to write down
        let failed: Vec<String> = results
            .iter()
            .filter(|(_, got)| got.is_none())
            .filter_map(|(p, _)| p.clone())
            .collect();
        assert!(
            failed.is_empty(),
            "UPDATE_VECTORS: {} cases fail to run; writes.json is not written:\n{}",
            failed.len(),
            failed.join("\n")
        );
        let got: Vec<Value> = results.into_iter().filter_map(|(_, got)| got).collect();
        let text = vectors_text(v["note"].as_str().unwrap(), &got);
        std::fs::write(manifest().join("../../tests/vectors/writes.json"), text).unwrap();
        return;
    }
    let failures: Vec<String> = results.into_iter().filter_map(|(p, _)| p).collect();
    assert!(
        failures.is_empty(),
        "{} of {} cases differ:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
}

/// Options that no case of writes.json uses, because they send nothing by themselves or change how a run behaves.
/// (`--help` and `--version` are covered by their own tests; the `-channels` options by `channel_options`.)
const NOT_IN_VECTORS: [&str; 15] = [
    "--help",
    "--version",
    "--dry-run",
    "--debug",
    "--status",
    "--json",
    "--lighting-effect",
    "--lighting-effect-period",
    "--lighting-effect-duration",
    "--profile-save",
    "--profile-load",
    // they read or write the per-user lighting store (tests/os_settings.rs, with a store of its own)
    "--lighting-profile",
    "--lighting-profile-save",
    "--lighting-profile-delete",
    "--lighting-profile-list",
];

/// Every flag of the command line is either exercised by a write vector or listed above (and then not in the
/// vectors), so a new flag can't slip in untested and the list can't go stale.
#[test]
fn every_flag_is_covered() {
    let v = writes_vectors();
    let mut used = BTreeSet::new();
    for case in v["cases"].as_array().unwrap() {
        for a in strings(&case["argv"]) {
            if a.starts_with("--") {
                used.insert(a);
            }
        }
    }
    let mut cmd = args::command();
    cmd.build();
    let mut problems = Vec::new();
    for arg in cmd.get_arguments() {
        let flag = format!("--{}", arg.get_long().unwrap());
        if flag.ends_with("-channels") {
            continue;
        }
        let listed = NOT_IN_VECTORS.contains(&flag.as_str());
        if used.contains(&flag) == listed {
            problems.push(flag);
        }
    }
    assert!(
        problems.is_empty(),
        "listed and used, or neither listed nor used, in the vectors: {problems:?}"
    );
}

/// Spells out how one option is read: its value names, the number of values and its default.
fn flag_line(arg: &clap::Arg) -> String {
    let names: Vec<String> = arg
        .get_value_names()
        .filter(|_| arg.get_action().takes_values())
        .map(|n| n.iter().map(|s| s.to_string()).collect())
        .unwrap_or_default();
    let values = match arg.get_num_args() {
        Some(r) if arg.get_action().takes_values() => r.min_values().to_string(),
        _ => "-".into(),
    };
    let default: Vec<String> = arg
        .get_default_values()
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|d| d != "false")
        .collect();
    let choices: Vec<String> = arg
        .get_possible_values()
        .iter()
        .map(|p| p.get_name().to_string())
        .collect();
    let mut line = format!(
        "--{} | values {values} | names {} | default {}",
        arg.get_long().unwrap(),
        if names.is_empty() {
            "-".into()
        } else {
            names.join(" ")
        },
        if default.is_empty() {
            "-".into()
        } else {
            default.join(",")
        },
    );
    if !choices.is_empty() {
        line += &format!(" | choices {}", choices.join(","));
    }
    // whole-number options: which integers get through the parser
    if names.len() == 1 && names[0].starts_with("{0") && arg.get_action().takes_values() {
        let flag = format!("--{}", arg.get_long().unwrap());
        let accepted: Vec<String> = (-1..=101)
            .filter(|n| args::parse(&[flag.clone(), n.to_string()]).is_ok())
            .map(|n| n.to_string())
            .collect();
        line += &format!(" | accepts {}", accepted.join(","));
    }
    line
}

/// Flag names, value names, value counts, defaults and accepted values: the scripting interface, frozen.
#[test]
fn flag_table() {
    let mut cmd = args::command();
    cmd.build();
    let lines: Vec<String> = cmd.get_arguments().map(flag_line).collect();
    snapshot("flags", &(lines.join("\n") + "\n"));
}

#[test]
fn help_text() {
    snapshot("help", &args::render_help());
}

#[test]
fn version_text() {
    let mut env = TestEnv::dry(PathBuf::new());
    let o = run(&argv(&["--version"]), &mut env);
    assert!(matches!(o.result, Err(CliError::Exit(0))));
    assert_eq!(o.out, format!("g6 {}\n", g6_cli::VERSION));
}

/// What a dry run prints, for a spread of commands, with and without `--debug`.
#[test]
fn dry_run_output() {
    let tmp = TempDir::new("dry");
    let toggle = tmp.0.join("toggle");
    let cases: [&[&str]; 8] = [
        &["--set-output", "Speakers"],
        &["--playback-direct-mode", "Enabled"],
        &[
            "--playback-volume",
            "40",
            "--playback-volume-channels",
            "Left",
        ],
        &["--lighting-rgb", "10", "20", "30"],
        &["--eq-band", "1k", "-2.5"],
        &["--toggle-output"],
        &["--sbx-bass", "Enabled", "--sbx-bass-value", "60"],
        &["--playback-mute", "Enabled"],
    ];
    let mut text = String::new();
    for case in cases {
        for debug in [false, true] {
            let mut args = argv(case);
            if debug {
                args.push("--debug".into());
            }
            std::fs::write(&toggle, "Speakers").unwrap();
            let mut env = TestEnv::dry(toggle.clone());
            let (out, err, code) = shown(run(&dry(&args), &mut env));
            text += &format!("$ g6 --dry-run {}\n", args.join(" "));
            text += &out;
            if !err.is_empty() {
                text += &format!("[stderr]\n{err}");
            }
            text += &format!("[exit {code}]\n\n");
        }
    }
    snapshot("dry_run", &text);
}

/// The device lookup of a dry run: a G6 found, none at all, or one without the HID interface.
#[test]
fn dry_run_device_lookup() {
    let tmp = TempDir::new("detect");
    let mut text = String::new();
    for (name, lookup) in [
        (
            "found",
            Lookup::Found(std::ffi::CString::new("/dev/hidraw3").unwrap()),
        ),
        ("none", Lookup::NoDevice),
        ("no_interface", Lookup::NoInterface),
    ] {
        let mut env = TestEnv {
            device: Device::DryRun(lookup),
            status: None,
            toggle: tmp.0.join("toggle"),
        };
        let (out, err, code) = shown(run(&argv(&["--dry-run", "--sbx", "Enabled"]), &mut env));
        text += &format!("# {name}\n{out}[stderr]\n{err}[exit {code}]\n\n");
    }
    snapshot("dry_run_lookup", &text);
}

#[test]
fn status_text_and_json() {
    let tmp = TempDir::new("status");
    let ex = live_exchanges();
    let mut env = TestEnv {
        device: Device::DryRun(Lookup::NoDevice),
        status: Some(ex),
        toggle: tmp.0.join("toggle"),
    };
    let text = run(&argv(&["--status"]), &mut env);
    assert!(text.result.is_ok());
    snapshot("status_text", &text.out);
    let json = run(&argv(&["--status", "--json"]), &mut env);
    assert!(json.result.is_ok());
    snapshot("status_json", &json.out);
    // the JSON is JSON
    let parsed: Value = serde_json::from_str(&json.out).expect("--json prints JSON");
    assert!(parsed.get("firmware").is_some());
    assert!(parsed["mixer"].is_null());
}

#[test]
fn status_read_failing_part_way_is_shown_and_fails() {
    let tmp = TempDir::new("status-partial");
    let mut env = TestEnv {
        device: Device::DryRun(Lookup::NoDevice),
        status: Some(live_exchanges()),
        toggle: tmp.0.join("toggle"),
    };
    STATUS_READ_ERROR.with(|e| *e.borrow_mut() = Some("device disconnected".into()));
    let o = run(&argv(&["--status"]), &mut env);
    STATUS_READ_ERROR.with(|e| *e.borrow_mut() = None);
    // the status that was read is still shown
    assert!(
        o.out.contains("Firmware") || o.out.contains("firmware"),
        "{}",
        o.out
    );
    assert!(
        o.err.contains("warning: the status is incomplete"),
        "{}",
        o.err
    );
    assert!(o.err.contains("device disconnected"), "{}", o.err);
    let (_, err, code) = shown(o);
    assert_ne!(code, 0);
    assert!(err.contains(g6_cli::run::STATUS_INCOMPLETE), "{err}");
}

#[test]
fn status_with_a_mixer() {
    use g6_cli::status_fmt::format_status_with_mixer;
    use g6_osaudio::{EndpointVolume, Flow, TopologyControl, build_mixer};
    let endpoints = [
        EndpointVolume {
            name: "Speakers".into(),
            flow: Flow::Playback,
            level_db: -10.0,
            level_percent: 50,
            muted: false,
            is_default: true,
        },
        EndpointVolume {
            name: "Microphone".into(),
            flow: Flow::Recording,
            level_db: -20.5,
            level_percent: 30,
            muted: true,
            is_default: false,
        },
    ];
    let controls = [TopologyControl {
        name: "Line-in".into(),
        level_db: vec![-6.0, -6.0],
        muted: Some(false),
        level_range: None,
    }];
    let mixer = build_mixer(&endpoints, &controls, None);
    let status = status_from(&live_exchanges());
    let mut text = String::new();
    for as_json in [false, true] {
        text += &format_status_with_mixer(&status, Some(&mixer), as_json);
        text += "\n";
    }
    snapshot("status_mixer", &text);
}

#[test]
fn toggle_output_goes_by_the_g6_s_output() {
    use g6_proto::commands::select_output;
    use g6_proto::model::Output as Out;
    let tmp = TempDir::new("toggle");
    let toggle = tmp.0.join("toggle");
    let first = |rec: &RecordingTransport| stripped_hex(&rec.log.borrow().hid[0]);
    let speakers = stripped_hex(&select_output(Out::Speakers)[0]);
    let headphones = stripped_hex(&select_output(Out::Headphones)[0]);

    // a dry run without a G6 or a state file: Speakers, and nothing is recorded
    let rec = RecordingTransport::default();
    let mut env = TestEnv {
        device: Device::Recording(rec.clone()),
        status: None,
        toggle: toggle.clone(),
    };
    let o = run(&dry(&argv(&["--toggle-output"])), &mut env);
    assert!(o.result.is_ok());
    assert!(o.out.contains("Speakers"), "{}", o.out);
    assert!(!toggle.exists());
    assert_eq!(first(&rec), speakers);

    // a real run: the G6 says Speakers, whatever the file says, so the toggle goes to Headphones and is recorded
    std::fs::write(&toggle, "Headphones").unwrap();
    let (sent, out) = real_run(&["--toggle-output"], &tmp, live_on(0x02));
    assert_eq!(stripped_hex(&sent[0]), headphones);
    assert!(out.contains("Speakers -> Headphones"), "{out}");
    assert_eq!(std::fs::read_to_string(&toggle).unwrap(), "Headphones");

    // the G6 says Headphones: Speakers
    let (sent, _) = real_run(&["--toggle-output"], &tmp, live_on(0x04));
    assert_eq!(stripped_hex(&sent[0]), speakers);
    assert_eq!(std::fs::read_to_string(&toggle).unwrap(), "Speakers");

    // a dry run without a G6 goes by the file, and leaves it alone
    let rec = RecordingTransport::default();
    let mut env = TestEnv {
        device: Device::Recording(rec.clone()),
        status: None,
        toggle: toggle.clone(),
    };
    assert!(
        run(&dry(&argv(&["--toggle-output"])), &mut env)
            .result
            .is_ok()
    );
    assert_eq!(first(&rec), headphones);
    assert_eq!(std::fs::read_to_string(&toggle).unwrap(), "Speakers");

    // a send that fails records nothing
    let mut env = TestEnv {
        device: Device::Failing,
        status: Some(live_on(0x04)),
        toggle: toggle.clone(),
    };
    assert!(run(&argv(&["--toggle-output"]), &mut env).result.is_err());
    assert_eq!(std::fs::read_to_string(&toggle).unwrap(), "Speakers");
}

#[test]
fn a_preset_without_an_output_is_refused_when_the_output_cannot_be_read() {
    let tmp = TempDir::new("preset-unread");
    let rec = RecordingTransport::default();
    // the G6 answers nothing
    let mut env = TestEnv {
        device: Device::Recording(rec.clone()),
        status: Some(Vec::new()),
        toggle: tmp.0.join("toggle"),
    };
    let (_, err, code) = shown(run(&argv(&["--eq-preset", "Rock"]), &mut env));
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("--eq-preset-output"), "{err}");
    assert!(rec.log.borrow().hid.is_empty());
    // with the output given, it goes
    let (sent, _) = real_run(
        &["--eq-preset", "Rock", "--eq-preset-output", "Speakers"],
        &tmp,
        Vec::new(),
    );
    assert!(!sent.is_empty());
}

#[test]
fn a_refused_value_leaves_the_profile_file_alone() {
    // each of these is refused only by the preflight, which now runs before the profile file is written
    let tmp = TempDir::new("profile-refused");
    let path = tmp.0.join("x.json");
    let path_s = path.to_string_lossy().into_owned();
    let cases: [(&[&str], bool); 3] = [
        // the G6 can't say its output
        (&["--eq-preset", "Rock"], true),
        (
            &[
                "--lighting-rgb",
                "0",
                "0",
                "255",
                "--lighting-profile-delete",
                "Nope",
            ],
            false,
        ),
        (
            &[
                "--lighting-rgb",
                "0",
                "0",
                "255",
                "--lighting-profile-save",
                " Blue",
            ],
            false,
        ),
    ];
    for (old, (args, output_unknown)) in [None, Some("kept")]
        .into_iter()
        .flat_map(|old| cases.iter().map(move |c| (old, c)))
    {
        let _ = std::fs::remove_file(&path);
        if let Some(text) = old {
            std::fs::write(&path, text).unwrap();
        }
        let rec = RecordingTransport::default();
        let mut env = TestEnv {
            device: Device::Recording(rec.clone()),
            status: Some(live_exchanges()),
            toggle: tmp.0.join("toggle"),
        };
        let mut full = vec!["--profile-save".to_string(), path_s.clone()];
        full.extend(args.iter().map(|s| s.to_string()));
        OUTPUT_READ_FAILS.with(|n| n.set(if *output_unknown { 100 } else { 0 }));
        let o = run(&full, &mut env);
        OUTPUT_READ_FAILS.with(|n| n.set(0));
        assert!(o.result.is_err(), "{full:?}: {}", o.out);
        assert_eq!(
            std::fs::read_to_string(&path).ok().as_deref(),
            old,
            "{full:?}"
        );
        assert!(rec.log.borrow().hid.is_empty(), "{full:?}");
        assert!(!o.out.contains("wrote"), "{}", o.out);
        assert!(!tmp.0.join("lighting.txt").exists());
    }
}

#[test]
fn a_preset_after_a_toggle_goes_to_the_toggle_s_target() {
    use g6_proto::commands::select_output;
    use g6_proto::model::Output as Out;
    let tmp = TempDir::new("toggle-preset");
    let toggle = tmp.0.join("toggle");
    // the G6 can't say its output, the state file says the last toggle went to Headphones: Speakers, and the preset
    // is written for Speakers instead of being refused after the switch went out
    std::fs::write(&toggle, "Headphones").unwrap();
    let rec = RecordingTransport::default();
    let mut env = TestEnv {
        device: Device::Switching(rec.clone(), None, 0.0, None),
        status: Some(Vec::new()),
        toggle: toggle.clone(),
    };
    let o = run(&argv(&["--toggle-output", "--eq-preset", "Rock"]), &mut env);
    assert!(o.result.is_ok(), "{:?} {}", o.result, o.out);
    let hid = rec.log.borrow().hid.clone();
    assert_eq!(
        stripped_hex(&hid[0]),
        stripped_hex(&select_output(Out::Speakers)[0])
    );
    assert!(hid.len() > 1, "the preset went too");
    assert_eq!(std::fs::read_to_string(&toggle).unwrap(), "Speakers");

    // a state file that can't be read stops the run before the switch
    std::fs::remove_file(&toggle).unwrap();
    std::fs::create_dir(&toggle).unwrap();
    let rec = RecordingTransport::default();
    let mut env = TestEnv {
        device: Device::Switching(rec.clone(), None, 0.0, None),
        status: Some(Vec::new()),
        toggle: toggle.clone(),
    };
    let o = run(&argv(&["--toggle-output", "--eq-preset", "Rock"]), &mut env);
    assert!(o.result.is_err());
    assert!(rec.log.borrow().hid.is_empty());
}

#[test]
fn a_toggle_goes_where_the_preflight_pinned_the_preset() {
    use g6_proto::commands::select_output;
    use g6_proto::model::Output as Out;
    let tmp = TempDir::new("toggle-once");
    let toggle = tmp.0.join("toggle");
    // the preflight's read times out, so the state file (last toggle: Speakers) picks Headphones; the G6 answers
    // Headphones afterwards, but the switch still goes to Headphones, where the preset was pinned, with one read
    std::fs::write(&toggle, "Speakers").unwrap();
    let rec = RecordingTransport::default();
    let mut env = TestEnv {
        device: Device::Switching(rec.clone(), None, 0.0, None),
        status: Some(live_on(0x04)),
        toggle: toggle.clone(),
    };
    OUTPUT_READ_FAILS.with(|n| n.set(1));
    let o = run(&argv(&["--toggle-output", "--eq-preset", "Rock"]), &mut env);
    OUTPUT_READ_FAILS.with(|n| n.set(0));
    assert!(o.result.is_ok(), "{:?} {}", o.result, o.out);
    assert!(o.out.contains("going by the last toggle"), "{}", o.out);
    assert_eq!(
        stripped_hex(&rec.log.borrow().hid[0]),
        stripped_hex(&select_output(Out::Headphones)[0])
    );
    assert_eq!(std::fs::read_to_string(&toggle).unwrap(), "Headphones");
}

#[test]
fn a_bare_toggle_reads_no_state_file_before_the_g6_is_opened() {
    use g6_proto::commands::select_output;
    use g6_proto::model::Output as Out;
    let tmp = TempDir::new("toggle-bare");
    // a state file that can't be read doesn't matter when the G6 says its output
    std::fs::create_dir(tmp.0.join("toggle")).unwrap();
    let (sent, _) = real_run(&["--toggle-output"], &tmp, live_on(0x04));
    assert_eq!(
        stripped_hex(&sent[0]),
        stripped_hex(&select_output(Out::Speakers)[0])
    );
}

#[test]
fn a_preset_without_a_g6_says_there_is_none() {
    let tmp = TempDir::new("preset-unplugged");
    let rec = RecordingTransport::default();
    let mut env = TestEnv {
        device: Device::Recording(rec.clone()),
        status: Some(live_exchanges()),
        toggle: tmp.0.join("toggle"),
    };
    G6_UNPLUGGED.with(|u| u.set(true));
    let (_, err, code) = shown(run(&argv(&["--eq-preset", "Rock"]), &mut env));
    G6_UNPLUGGED.with(|u| u.set(false));
    assert_eq!(code, 1);
    assert!(err.contains(g6_device::STATUS_NOT_FOUND), "{err}");
    assert!(!err.contains("--eq-preset-output"), "{err}");
    assert!(rec.log.borrow().hid.is_empty());
}

#[test]
fn the_profile_being_saved_is_one_file_however_it_is_spelled() {
    use g6_cli::run::same_file;
    let tmp = TempDir::new("same-file");
    let dir = tmp.0.to_string_lossy().into_owned();
    let a = format!("{dir}/p.json");
    let b = format!("{dir}/./p.json");
    // before it exists and after
    assert!(same_file(&a, &b));
    std::fs::write(&a, "x").unwrap();
    assert!(same_file(&a, &b));
    assert!(!same_file(&a, &format!("{dir}/q.json")));
    if cfg!(windows) {
        assert!(same_file(&a, &a.to_uppercase()));
    }
}

/// A clock that moves 1/30 s per sleep and says Ctrl+C was pressed after `interrupt_at` seconds.
struct ClockEnv {
    now: f64,
    interrupt_at: f64,
    watching: bool,
}

impl Env for ClockEnv {
    fn open_device(
        &mut self,
        _dry_run: bool,
        _debug: bool,
        _out: &mut dyn Write,
    ) -> Result<Box<dyn Transport>, CliError> {
        panic!("no device here");
    }
    fn read_status(&mut self) -> Result<DeviceStatus, CliError> {
        panic!("no status here");
    }
    fn toggle_state_path(&self) -> PathBuf {
        panic!("no toggle here");
    }
    fn monotonic(&mut self) -> f64 {
        self.now
    }
    fn sleep(&mut self, seconds: f64) {
        self.now += seconds;
        // a regression that never stops the stream fails here instead of hanging the test run
        assert!(self.now < 10.0, "the effect didn't stop on Ctrl+C");
    }
    fn output_meter(&mut self) -> Option<Box<dyn FnMut() -> f64>> {
        None
    }
    fn watch_interrupt(&mut self) -> Result<(), CliError> {
        self.watching = true;
        Ok(())
    }
    fn interrupted(&mut self) -> bool {
        self.watching && self.now >= self.interrupt_at
    }
}

/// Ctrl+C in a lighting effect without a duration: the stream stops and the static colour is written. Runs on a
/// recording transport and a fake clock.
#[test]
fn ctrl_c_stops_a_lighting_effect_and_restores_the_colour() {
    use g6_cli::run::run_lighting_effect;
    use g6_proto::commands::static_colour;
    use g6_proto::effects::Effect;
    let rec = RecordingTransport::default();
    let mut device = rec.clone();
    let mut env = ClockEnv {
        now: 0.0,
        interrupt_at: 0.5,
        watching: false,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let frames = run_lighting_effect(
        &mut device,
        &mut env,
        Effect::Pulsate,
        Some([0, 255, 0]),
        None,
        None,
        false,
        true,
        &mut Io {
            out: &mut out,
            err: &mut err,
        },
    )
    .expect("Ctrl+C ends the run without an error");
    assert!(env.watching);
    assert!(
        (14..=17).contains(&frames),
        "{frames} frames in half a second"
    );
    assert!(String::from_utf8(err).unwrap().contains("Ctrl+C"));
    let log = rec.log.borrow();
    let restore = static_colour(0, 255, 0).unwrap();
    // every frame is the same number of reports, then the static colour
    let streamed = log.hid.len() - restore.len();
    assert!(frames > 0 && streamed.is_multiple_of(frames as usize));
    assert_eq!(&log.hid[streamed..], &restore[..]);
}

/// A dry-run lighting effect sends one period's worth of frames and then the static colour.
#[test]
fn dry_run_lighting_effect() {
    let tmp = TempDir::new("effect");
    let rec = RecordingTransport::default();
    let mut env = TestEnv {
        device: Device::Recording(rec.clone()),
        status: None,
        toggle: tmp.0.join("toggle"),
    };
    let o = run(
        &dry(&argv(&[
            "--lighting-effect",
            "pulsate",
            "--lighting-effect-period",
            "1",
        ])),
        &mut env,
    );
    assert!(o.result.is_ok(), "{:?}", o.result);
    assert!(!rec.log.borrow().hid.is_empty());
}

#[test]
fn a_profile_save_replaces_the_file_whole() {
    let tmp = TempDir::new("profile-atomic");
    let path = tmp.0.join("profile.json");
    let path_s = path.to_string_lossy().into_owned();
    std::fs::write(&path, "old").unwrap();
    let mut env = TestEnv {
        device: Device::DryRun(Lookup::NoDevice),
        status: Some(live_exchanges()),
        toggle: tmp.0.join("toggle"),
    };
    let o = run(&["--profile-save".into(), path_s], &mut env);
    assert!(o.result.is_ok(), "{:?}", o.result);
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("g6_profile")
    );
    let names = |dir: &std::path::Path| -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    };
    assert_eq!(names(&tmp.0), ["profile.json"]);
    // a save that fails (the target is a folder) leaves what was there and no temporary file behind
    let blocked = tmp.0.join("blocked");
    std::fs::create_dir(&blocked).unwrap();
    std::fs::write(blocked.join("keep"), "kept").unwrap();
    let o = run(
        &[
            "--profile-save".into(),
            blocked.to_string_lossy().into_owned(),
        ],
        &mut env,
    );
    assert!(o.result.is_err());
    assert_eq!(
        std::fs::read_to_string(blocked.join("keep")).unwrap(),
        "kept"
    );
    let mut left = names(&tmp.0);
    left.sort();
    assert_eq!(left, ["blocked", "profile.json"]);
    // a folder that doesn't exist is not made
    let missing = tmp.0.join("nope").join("p.json");
    let missing_s = missing.to_string_lossy().into_owned();
    let (_, err, code) = shown(run(&["--profile-save".into(), missing_s.clone()], &mut env));
    assert_ne!(code, 0);
    assert!(
        err.contains(&format!("{missing_s}: no such file or directory")),
        "{err}"
    );
    assert!(!tmp.0.join("nope").exists());
}

#[test]
fn a_status_without_any_answer_fails() {
    let tmp = TempDir::new("status-unanswered");
    let mut env = TestEnv {
        device: Device::DryRun(Lookup::NoDevice),
        status: Some(Vec::new()),
        toggle: tmp.0.join("toggle"),
    };
    for args in [&["--status"][..], &["--status", "--json"]] {
        let (out, err, code) = shown(run(&argv(args), &mut env));
        assert_ne!(code, 0, "{out}");
        assert!(err.contains("answered none"), "{err}");
        assert!(out.is_empty(), "{out}");
    }
    // the other options are still applied, and the run fails at the end
    let rec = RecordingTransport::default();
    env.device = Device::Recording(rec.clone());
    let (_, err, code) = shown(run(
        &argv(&["--status", "--playback-volume", "80", "--eq", "Enabled"]),
        &mut env,
    ));
    assert_ne!(code, 0);
    assert!(err.contains("answered none"), "{err}");
    assert_eq!(OS_WRITES.with(|w| w.borrow().len()), 1);
    assert!(!rec.log.borrow().hid.is_empty());
    // one answer is enough: a partial status is shown
    let some: Exchanges = live_exchanges().into_iter().take(1).collect();
    assert!(some[0].1.is_some());
    env.status = Some(some);
    let (out, err, code) = shown(run(&argv(&["--status"]), &mut env));
    assert_eq!(code, 0, "{err}");
    assert!(!out.is_empty());
}

#[test]
fn profile_round_trip() {
    let tmp = TempDir::new("profile");
    let ex = live_exchanges();
    let path = tmp.0.join("profile.json");
    let path_s = path.to_string_lossy().into_owned();
    let mut env = TestEnv {
        device: Device::DryRun(Lookup::NoDevice),
        status: Some(ex.clone()),
        toggle: tmp.0.join("toggle"),
    };
    let o = run(&["--profile-save".into(), path_s.clone()], &mut env);
    assert!(o.result.is_ok(), "{:?}", o.result);
    assert!(o.out.contains(&path_s), "{}", o.out);

    let written = std::fs::read_to_string(&path).unwrap();
    let profile = profile_from_status(&status_from(&ex));
    assert_eq!(written, profile_file_text(&profile));
    snapshot("profile_file", &written.replace("\r\n", "\n"));
    let from_file = load_profile_argv(&path_s).unwrap();
    assert_eq!(from_file, profile_to_argv(&profile).unwrap());
    snapshot("profile_argv", &(from_file.join("\n") + "\n"));

    // loading it writes what the same arguments on the command line write
    let rec = RecordingTransport::default();
    env.device = Device::Recording(rec.clone());
    let via_profile = run(&dry(&["--profile-load".into(), path_s]), &mut env);
    let loaded = std::mem::take(&mut *rec.log.borrow_mut());
    let direct_run = run(&dry(&from_file), &mut env);
    assert_eq!(
        format!("{:?}", via_profile.result),
        format!("{:?}", direct_run.result)
    );
    let direct = rec.log.borrow();
    assert_eq!(loaded.hid, direct.hid);
    assert_eq!(
        windows_lines(&via_profile.out),
        windows_lines(&direct_run.out)
    );
}

#[test]
fn profile_errors() {
    let tmp = TempDir::new("profile-errors");
    let mut text = String::new();
    for source in [
        r#"{"g6_profile": 1, "settings": {"sbx": "Enabled", "eq-band": [["1k", -2.5]], "lighting-disable": true}}"#,
        r#"[1, 2]"#,
        r#"{"g6_profile": 2, "settings": {}}"#,
        r#"{"g6_profile": 1, "settings": {"set-output": "Speakers", "reload-audio-services": true}}"#,
        r#"{"g6_profile": 1, "settings": {"lighting-disable": "yes"}}"#,
        r#"{"g6_profile": 1, "settings": {"eq-band": ["1k"]}}"#,
        r#"{"g6_profile": 1, "settings": {"sbx": null}}"#,
    ] {
        let result = profile_to_argv(&loads(source).unwrap());
        text += &format!("{source}\n  -> {result:?}\n");
    }
    let missing = tmp.0.join("missing.json");
    let err = load_profile_argv(&missing.to_string_lossy()).unwrap_err();
    assert!(err.to_string().contains("missing.json"), "{err}");
    let bad = tmp.0.join("bad.json");
    std::fs::write(&bad, "{\"g6_profile\": 1,}").unwrap();
    let err = load_profile_argv(&bad.to_string_lossy()).unwrap_err();
    assert!(err.to_string().contains("bad.json"), "{err}");
    snapshot("profile_errors", &text);
}

#[test]
fn flags_in_their_awkward_spellings() {
    let p = |a: &[&str]| args::parse(&argv(a));
    // abbreviations, the last value wins, --eq-band pairs collect
    let c = p(&["--sbx-surround-v", "5", "--sbx-surround-value", "7"]).unwrap();
    assert_eq!(c.sbx_surround_value, Some(7));
    // a prefix of two flags is ambiguous
    assert!(p(&["--playback-vol", "5"]).is_err(), "ambiguous");
    // "--sbx" is a flag of its own even though longer flags start with it
    assert_eq!(
        p(&["--sbx", "Enabled"]).unwrap().sbx.as_deref(),
        Some("Enabled")
    );
    let c = p(&["--eq-band", "1k", "-2.5", "--eq-band", "31", "3"]).unwrap();
    assert_eq!(
        c.to_request().eq_bands,
        [("1k".into(), "-2.5".into()), ("31".into(), "3".into())]
    );
    assert_eq!(p(&["--eq-preamp", "-3"]).unwrap().eq_preamp, Some(-3.0));
    assert_eq!(p(&["--eq-preamp=-3"]).unwrap().eq_preamp, Some(-3.0));
    assert_eq!(
        p(&["--lighting-rgb", "1", "2", "3"]).unwrap().lighting_rgb,
        Some(vec![1, 2, 3])
    );
    assert_eq!(
        p(&["--playback-volume", " 0050 "]).unwrap().playback_volume,
        Some(50)
    );
    assert!(p(&["--playback-volume", "101"]).is_err());
    assert!(p(&["--recording-mic-boost-db", "15"]).is_err());
    assert!(p(&["--set-output", "speakers"]).is_err(), "case matters");

    assert_eq!(
        without_option(
            &[
                "--profile-load",
                "a",
                "--sbx",
                "Enabled",
                "--profile-load=b",
                "--profile-l",
                "c"
            ]
            .map(String::from),
            "--profile-load"
        ),
        ["--sbx", "Enabled", "--profile-l", "c"]
    );
}

/// Command lines that are refused, with what is printed and the exit code.
#[test]
fn refused_command_lines() {
    let tmp = TempDir::new("refused");
    let mut text = String::new();
    for case in [
        &[][..],
        &["--toggle-output", "--set-output", "Speakers"],
        &["--eq-preset", "nope"],
        &["--bogus"],
        &["--playback-volume", "x"],
        &["--playback-volume", "101"],
        &["--lighting-rgb", "1", "2"],
        &[
            "--lighting-effect",
            "pulsate",
            "--lighting-effect-period",
            "-1",
        ],
        &["--lighting-effect", "music"],
    ] {
        let mut env = TestEnv::dry(tmp.0.join("toggle"));
        let (out, err, code) = shown(run(&dry(&argv(case)), &mut env));
        let out = if out.contains("Usage:") {
            // the help text has its own snapshot
            out.split("Usage:").next().unwrap().to_string() + "(help text)\n"
        } else {
            out
        };
        text += &format!(
            "$ g6 --dry-run {}\n{out}[stderr]\n{err}[exit {code}]\n\n",
            case.join(" ")
        );
    }
    snapshot("refused", &text);
}

#[test]
fn parse_errors_exit_with_2() {
    for case in [
        &["--bogus"][..],
        &["--eq-preset", "nope"],
        &["--sbx", "maybe"],
    ] {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let result = parse_cli_args(
            &dry(&argv(case)),
            &mut Io {
                out: &mut out,
                err: &mut err,
            },
        );
        assert!(
            matches!(result, Err(CliError::Exit(2))),
            "{case:?}: {result:?}"
        );
        assert!(out.is_empty());
        assert!(!err.is_empty());
    }
}

/// The channel options (Left, Right) next to the volume they qualify: each changes the bytes, and "Both" is what
/// you get without them. The bytes themselves are frozen in the snapshot.
#[test]
fn channel_options() {
    let tmp = TempDir::new("channels");
    let mut cmd = args::command();
    cmd.build();
    let flags: Vec<String> = cmd
        .get_arguments()
        .filter_map(|a| a.get_long())
        .filter(|l| l.ends_with("-channels"))
        .map(|l| format!("--{l}"))
        .collect();
    assert_eq!(flags.len(), 10);
    let bytes = |args: &[String]| -> String {
        let rec = RecordingTransport::default();
        let mut env = TestEnv {
            device: Device::Recording(rec.clone()),
            status: None,
            toggle: tmp.0.join("toggle"),
        };
        let o = run(&dry(args), &mut env);
        assert!(o.result.is_ok(), "{args:?}: {:?}", o.result);
        let log = rec.log.borrow();
        let mut lines: Vec<String> = log.hid.iter().map(stripped_hex).collect();
        lines.extend(windows_lines(&o.out));
        lines.join("\n")
    };
    let mut text = String::new();
    for flag in flags {
        let base = flag.strip_suffix("-channels").unwrap();
        let plain = bytes(&argv(&[base, "40"]));
        let both = bytes(&argv(&[base, "40", &flag, "Both"]));
        let left = bytes(&argv(&[base, "40", &flag, "Left"]));
        let right = bytes(&argv(&[base, "40", &flag, "Right"]));
        assert_eq!(plain, both, "{flag}: Both is the default");
        assert_ne!(left, both, "{flag}");
        assert_ne!(right, both, "{flag}");
        assert_ne!(left, right, "{flag}");
        text += &format!("{flag}\n[both]\n{both}\n[left]\n{left}\n[right]\n{right}\n\n");
    }
    snapshot("channels", &text);
}

fn data(name: &str) -> Vec<Value> {
    read_json(manifest().join("tests/data").join(name))
        .as_array()
        .unwrap()
        .clone()
}

/// The lighting effects in a dry run: one period's worth of frames and then the static colour, as exact bytes.
#[test]
fn lighting_effect_writes() {
    let cases = data("effect_writes.json");
    assert_eq!(cases.len(), 6);
    let tmp = TempDir::new("effects");
    let failures: Vec<String> = cases.iter().filter_map(|c| replay(c, &tmp).0).collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A period of 0 means the effect's own default, so it sends what no period at all sends.
#[test]
fn period_zero_means_the_default_period() {
    let tmp = TempDir::new("period");
    let sent = |extra: &[&str]| {
        let rec = RecordingTransport::default();
        let mut env = TestEnv {
            device: Device::Recording(rec.clone()),
            status: None,
            toggle: tmp.0.join("toggle"),
        };
        let mut args = argv(&["--lighting-effect", "cycle"]);
        args.extend(argv(extra));
        let o = run(&dry(&args), &mut env);
        assert!(o.result.is_ok(), "{:?}", o.result);
        std::mem::take(&mut rec.log.borrow_mut().hid)
    };
    let default = sent(&[]);
    assert!(!default.is_empty());
    assert_eq!(sent(&["--lighting-effect-period", "0"]), default);
    assert_ne!(sent(&["--lighting-effect-period", "1.5"]), default);
}

/// Awkward but valid command lines (values that start with "-", abbreviations, "=") are read as recorded: the
/// listed options get the listed values, every other option keeps its default.
#[test]
fn awkward_command_lines_are_read_as_recorded() {
    let cases = data("argv_read.json");
    assert_eq!(cases.len(), 38);
    let defaults = args::parse(&[]).unwrap().py_values();
    for case in cases {
        let args = strings(&case["argv"]);
        let changed = case["changed"].as_object().unwrap();
        let cli = args::parse(&args).unwrap_or_else(|e| panic!("{args:?}: {e}"));
        let got = cli.py_values();
        assert_eq!(got.len(), defaults.len());
        for ((dest, value), (_, default)) in got.iter().zip(&defaults) {
            let want = changed
                .get(*dest)
                .map_or(default.as_str(), |v| v.as_str().unwrap());
            assert_eq!(value, want, "{args:?} {dest}");
        }
        for dest in changed.keys() {
            assert!(
                got.iter().any(|(d, _)| d == dest),
                "{args:?}: unknown {dest}"
            );
        }
    }
}

/// Awkward command lines that are refused (or ask for help) end with the recorded exit code.
#[test]
fn awkward_command_lines_are_refused_as_recorded() {
    let cases = data("argv_refused.json");
    assert_eq!(cases.len(), 55);
    for case in cases {
        let args = strings(&case["argv"]);
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let result = parse_cli_args(
            &args,
            &mut Io {
                out: &mut out,
                err: &mut err,
            },
        );
        let code = case["exit"].as_i64().unwrap() as i32;
        match result {
            Err(CliError::Exit(c)) => assert_eq!(c, code, "{args:?}"),
            r => panic!("{args:?}: {r:?}"),
        }
        if case["help"].as_bool().unwrap() {
            assert_eq!(
                String::from_utf8(out).unwrap(),
                args::render_help(),
                "{args:?}"
            );
        } else if code == 0 {
            let version = format!(
                "g6 {}
",
                g6_cli::VERSION
            );
            assert_eq!(String::from_utf8(out).unwrap(), version, "{args:?}");
        } else {
            assert!(out.is_empty() && !err.is_empty(), "{args:?}");
        }
    }
}

/// Number formatting that `--json` output and the text status depend on, over a sweep of values: shortest repr,
/// `%g`, rounding to 4 and 2 places, and to a whole number.
#[test]
fn float_formatting_sweep() {
    use g6_proto::numtext::{float_text, round_decimals, round_even, short_g};
    let entries = data("float_formatting.json");
    assert!(entries.len() > 700);
    let float = |s: &Value| {
        let b = unhex(s.as_str().unwrap()).unwrap();
        f64::from_le_bytes(b.try_into().unwrap())
    };
    for e in entries {
        let x = float(&e["bits"]);
        assert_eq!(float_text(x), e["repr"].as_str().unwrap(), "repr {x:e}");
        assert_eq!(short_g(x), e["g"].as_str().unwrap(), "g {x:e}");
        for (n, key) in [(4, "round4"), (2, "round2")] {
            let (got, want) = (round_decimals(x, n), float(&e[key]));
            assert!(
                got.to_bits() == want.to_bits() || (got.is_nan() && want.is_nan()),
                "{key} {x:e}"
            );
        }
        match (round_even(x), e["round"].as_str()) {
            (Some(got), Some(want)) => assert_eq!(got.to_string(), want, "round {x:e}"),
            // past i64 there is no value; only NaN, infinities and huge numbers get there
            (None, Some(want)) => assert!(want.len() > 18, "round {x:e}: {want}"),
            (None, None) => {}
            (Some(got), None) => panic!("round {x:e}: expected no value, got {got}"),
        }
    }
}

/// The mixer's percentages and decibel values round as recorded.
#[test]
fn mixer_rounding() {
    use g6_osaudio::{round_percent, round2};
    let cases = data("rounding.json");
    assert_eq!(cases.len(), 19);
    for r in cases {
        let x = r["value"].as_f64().unwrap();
        assert_eq!(round_percent(x), r["percent"].as_i64(), "percent of {x}");
        assert_eq!(round2(x), r["db"].as_f64().unwrap(), "db of {x}");
    }
}

/// The live transcript, answering the output query with `code` instead.
fn live_on(code: u8) -> Exchanges {
    let mut ex = live_exchanges();
    for (q, a) in ex.iter_mut() {
        if q.as_slice() == [0x5a, 0x2c, 0x01, 0x01] {
            *a = Some(pad_report(&[0x5a, 0x2c, 0x05, 0x01, code]).unwrap());
        }
    }
    ex
}

/// A real (not dry) run on a recording device that answers status reads from `status`; the HID reports sent.
fn real_run(args: &[&str], tmp: &TempDir, status: Exchanges) -> (Vec<HidReport>, String) {
    let rec = RecordingTransport::default();
    let mut env = TestEnv {
        device: Device::Switching(rec.clone(), None, 0.0, None),
        status: Some(status),
        toggle: tmp.0.join("toggle"),
    };
    let o = run(&argv(args), &mut env);
    assert!(
        o.result.is_ok(),
        "{args:?}: {:?}
{}",
        o.result,
        o.err
    );
    let sent = rec.log.borrow().hid.clone();
    (sent, o.out)
}

#[test]
fn set_output_keeps_and_restores_each_output_s_settings() {
    use g6_proto::commands::select_output;
    use g6_proto::memory::{OutputSettings, restore};
    use g6_proto::model::Output;
    let tmp = TempDir::new("memory-set");
    let memory = tmp.0.join("output-memory.txt");
    let on_speakers = live_on(0x02);
    let on_headphones = live_on(0x04);

    // Speakers -> Headphones: nothing kept for Headphones yet, so the switch goes alone; Speakers is kept
    let (sent, out) = real_run(&["--set-output", "Headphones"], &tmp, on_speakers.clone());
    assert_eq!(sent, select_output(Output::Headphones));
    assert!(
        out.contains("no SBX and EQ settings kept for Headphones yet"),
        "{out}"
    );
    let text = std::fs::read_to_string(&memory).unwrap();
    assert!(
        text.starts_with(
            "last Headphones
Speakers "
        ),
        "{text}"
    );
    assert!(
        !text.contains(
            "
Headphones "
        ),
        "{text}"
    );

    // Headphones -> Speakers: Headphones is kept, Speakers is written back as it was read
    let (sent, _) = real_run(&["--set-output", "Speakers"], &tmp, on_headphones.clone());
    let kept = OutputSettings::from_status(&status_from(&on_speakers));
    let mut want = select_output(Output::Speakers);
    want.extend(restore(&kept).unwrap());
    assert_eq!(sent, want);
    assert!(sent.len() > 20);
    let text = std::fs::read_to_string(&memory).unwrap();
    assert!(
        text.starts_with(
            "last Speakers
"
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "
Headphones "
        ),
        "{text}"
    );
}

#[test]
fn toggle_output_writes_back_what_was_kept_for_the_target() {
    use g6_proto::commands::{eq_switch, select_output};
    use g6_proto::model::Output;
    let tmp = TempDir::new("memory-toggle");
    // the toggle file says Speakers was set last, so the toggle goes to Headphones
    std::fs::write(tmp.0.join("toggle"), "Speakers").unwrap();
    std::fs::write(
        tmp.0.join("output-memory.txt"),
        "last Speakers
Headphones sbx=-,-,-,-,- master=- eq=1 preamp=- bands=-,-,-,-,-,-,-,-,-,-
",
    )
    .unwrap();
    let (sent, _) = real_run(&["--toggle-output"], &tmp, live_on(0x02));
    let mut want = select_output(Output::Headphones);
    want.extend(eq_switch(true));
    want.extend(eq_switch(true));
    assert_eq!(sent, want);
}

#[test]
fn cli_does_not_restore_when_the_switch_is_refused_unanswered_or_reversed() {
    use g6_proto::{commands::select_output, model::Output};
    for (name, output, after_settle, refused) in [
        ("refused", Some(Output::Speakers), None, true),
        ("unanswered", None, None, false),
        (
            "reversed",
            Some(Output::Headphones),
            Some(Some(Output::Speakers)),
            true,
        ),
        (
            "silent-after-wait",
            Some(Output::Headphones),
            Some(None),
            false,
        ),
    ] {
        let tmp = TempDir::new(name);
        let memory = tmp.0.join("output-memory.txt");
        std::fs::write(&memory,
            "last Speakers\nHeadphones sbx=-,-,-,-,- master=- eq=1 preamp=- bands=-,-,-,-,-,-,-,-,-,-\n",
        ).unwrap();
        let rec = RecordingTransport::default();
        let mut env = TestEnv {
            device: Device::Switching(rec.clone(), Some(output), 0.0, after_settle),
            status: Some(live_on(0x02)),
            toggle: tmp.0.join("toggle"),
        };
        let result = run(&argv(&["--set-output", "Headphones"]), &mut env);
        assert_eq!(rec.log.borrow().hid, select_output(Output::Headphones));
        assert_eq!(result.result.is_err(), refused);
        if !refused {
            assert!(result.out.contains("Saved EQ and SBX were not sent"));
        }
        assert!(
            !std::fs::read_to_string(&memory)
                .unwrap()
                .contains("last Headphones")
        );
    }
}

#[test]
fn an_unsaved_toggle_only_sends_the_preset_if_the_switch_is_not_contradicted() {
    use g6_proto::{commands::select_output, model::Output};
    for refused in [true, false] {
        let tmp = TempDir::new(if refused {
            "toggle-refused"
        } else {
            "toggle-accepted"
        });
        let toggle = tmp.0.join("toggle");
        std::fs::write(&toggle, "Speakers").unwrap();
        let rec = RecordingTransport::default();
        let mut env = TestEnv {
            device: Device::Switching(
                rec.clone(),
                refused.then_some(Some(Output::Speakers)),
                0.0,
                None,
            ),
            status: Some(live_on(0x02)),
            toggle: toggle.clone(),
        };
        let (_, err, code) = shown(run(
            &argv(&["--toggle-output", "--eq-preset", "Rock"]),
            &mut env,
        ));
        let sent = &rec.log.borrow().hid;
        let switch = select_output(Output::Headphones);
        assert!(sent.starts_with(&switch));
        if refused {
            assert_eq!(code, 1);
            assert!(err.contains("--eq-preset") && !err.contains("Saved EQ"));
            assert_eq!(sent, &switch);
        } else {
            assert_eq!(code, 0, "{err}");
            assert!(sent.len() > switch.len());
        }
        assert_eq!(
            std::fs::read_to_string(toggle).unwrap(),
            if refused { "Speakers" } else { "Headphones" }
        );
    }
}

#[test]
fn a_status_contradicted_by_the_output_query_is_not_saved_as_the_old_output() {
    use g6_proto::model::Output;
    let tmp = TempDir::new("memory-contradicted");
    BEFORE_SWITCH_OUTPUT.with(|output| output.set(Some(Output::Headphones)));
    let _ = real_run(&["--set-output", "Headphones"], &tmp, live_on(0x02));
    BEFORE_SWITCH_OUTPUT.with(|output| output.set(None));
    let memory = std::fs::read_to_string(tmp.0.join("output-memory.txt")).unwrap();
    assert!(!memory.lines().any(|line| line.starts_with("Speakers ")));
}

#[test]
fn a_failed_send_exits_1_and_keeps_no_memory() {
    let tmp = TempDir::new("memory-failed-send");
    let mut env = TestEnv {
        device: Device::Failing,
        status: Some(live_on(0x02)),
        toggle: tmp.0.join("toggle"),
    };
    let (_, err, code) = shown(run(&argv(&["--set-output", "Headphones"]), &mut env));
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("access denied"), "{err}");
    assert!(!tmp.0.join("output-memory.txt").exists());
}

#[test]
fn volumes_and_mutes_go_through_windows_in_order() {
    use g6_cli::os_volume::OsVolume;
    use g6_osaudio::Flow;
    let tmp = TempDir::new("os-volume");
    let rec = RecordingTransport::default();
    let mut env = TestEnv {
        device: Device::Recording(rec.clone()),
        status: None,
        toggle: tmp.0.join("toggle"),
    };
    let o = run(
        &argv(&[
            "--eq",
            "Enabled",
            "--playback-volume",
            "40",
            "--mixer-recording-line-in-mute",
            "Enabled",
            "--recording-mic-monitoring-volume",
            "100",
        ]),
        &mut env,
    );
    assert!(o.result.is_ok(), "{:?}", o.result);
    assert!(!rec.log.borrow().hid.is_empty());
    let writes = OS_WRITES.with(|w| w.take());
    assert_eq!(
        writes,
        [
            OsVolume::EndpointVolume {
                flow: Flow::Playback,
                endpoint: None,
                channel: None,
                percent: 40,
            },
            OsVolume::EndpointMute {
                flow: Flow::Recording,
                endpoint: Some("Line In"),
                muted: true,
            },
            OsVolume::MonitoringLevel {
                strip: "External Mic",
                channel: None,
                db: 9.0,
            },
        ]
    );
    assert!(
        o.out.contains(&format!(
            "{OS_NAME}: set the {OS_NAME} volume of the G6 playback endpoint to 40%"
        )),
        "{}",
        o.out
    );
}

#[test]
fn a_bad_volume_stops_the_run_before_any_write() {
    let tmp = TempDir::new("os-volume-bad");
    let rec = RecordingTransport::default();
    let mut env = TestEnv {
        device: Device::Recording(rec.clone()),
        status: None,
        toggle: tmp.0.join("toggle"),
    };
    // the monitoring curve has steps of 10, so 35 is refused as the command line is read, before any write
    let (_, err, code) = shown(run(
        &argv(&[
            "--eq",
            "Enabled",
            "--playback-volume",
            "40",
            "--mixer-monitoring-line-in-volume",
            "35",
        ]),
        &mut env,
    ));
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("'35'"), "{err}");
    assert!(rec.log.borrow().hid.is_empty());
    assert!(OS_WRITES.with(|w| w.borrow().is_empty()));
    // a Windows write that fails ends the run with exit code 1 and stops the writes after it
    OS_FAIL.with(|f| f.set(true));
    let (_, err, code) = shown(run(
        &argv(&["--playback-mute", "Enabled", "--eq", "Enabled"]),
        &mut env,
    ));
    OS_FAIL.with(|f| f.set(false));
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("Windows said no"), "{err}");
    assert!(rec.log.borrow().hid.is_empty());
    // a dry run makes no Windows write either
    let o = run(&dry(&argv(&["--playback-volume", "40"])), &mut env);
    assert!(o.result.is_ok());
    assert!(OS_WRITES.with(|w| w.borrow().is_empty()));
}

#[test]
fn a_bad_eq_band_stops_the_run_before_the_volume_is_set() {
    let tmp = TempDir::new("eq-band-bad");
    let rec = RecordingTransport::default();
    let mut env = TestEnv {
        device: Device::Recording(rec.clone()),
        status: None,
        toggle: tmp.0.join("toggle"),
    };
    for band in [["1k", "nope"], ["3k", "1"]] {
        let (_, err, code) = shown(run(
            &argv(&["--playback-volume", "80", "--eq-band", band[0], band[1]]),
            &mut env,
        ));
        assert_ne!(code, 0, "{err}");
        assert!(rec.log.borrow().hid.is_empty());
        assert!(OS_WRITES.with(|w| w.borrow().is_empty()), "{band:?}");
    }
    // the same for what only the lighting options can refuse
    let mut refused: Vec<&[&str]> = vec![
        &[
            "--lighting-effect",
            "pulsate",
            "--lighting-effect-period",
            "-1",
        ],
        &["--lighting-profile-save", "Empty"],
    ];
    if !cfg!(windows) {
        refused.push(&[
            "--lighting-effect",
            "music",
            "--lighting-effect-duration",
            "1",
        ]);
    }
    for extra in refused {
        let mut args = vec!["--playback-volume", "80"];
        args.extend(extra);
        let (_, err, code) = shown(run(&argv(&args), &mut env));
        assert_ne!(code, 0, "{err}");
        assert!(rec.log.borrow().hid.is_empty(), "{extra:?}");
        assert!(OS_WRITES.with(|w| w.borrow().is_empty()), "{extra:?}");
    }
    assert!(!tmp.0.join("lighting.txt").exists(), "nothing saved");
}

#[test]
fn a_preset_whose_output_is_unknown_stops_the_run_before_the_volume_is_set() {
    let tmp = TempDir::new("preset-output-unknown");
    let rec = RecordingTransport::default();
    // the G6 can't be read: the output for a preset without one is unknown
    let mut env = TestEnv {
        device: Device::Recording(rec.clone()),
        status: None,
        toggle: tmp.0.join("toggle"),
    };
    for preset in [&["--eq-preset", "Flat"][..], &["--sbx-profile", "GAMING"]] {
        let mut args = vec!["--playback-volume", "80", "--eq", "Enabled"];
        args.extend(preset);
        let (_, err, code) = shown(run(&argv(&args), &mut env));
        assert_ne!(code, 0, "{err}");
        assert!(err.contains("--eq-preset-output"), "{err}");
        assert!(rec.log.borrow().hid.is_empty(), "{preset:?}");
        assert!(OS_WRITES.with(|w| w.borrow().is_empty()), "{preset:?}");
    }
    // A refused switch prevents the preset. After a successful switch the preset is for the selected output.
    env.status = Some(live_on(0x04));
    env.device = Device::Switching(
        rec.clone(),
        Some(Some(g6_proto::model::Output::Headphones)),
        0.0,
        None,
    );
    let (_, _, code) = shown(run(
        &argv(&[
            "--set-output",
            "Speakers",
            "--eq-preset",
            "AdventureAndAction",
        ]),
        &mut env,
    ));
    assert_eq!(code, 1);
    assert_eq!(
        rec.log.borrow().hid,
        g6_proto::commands::select_output(g6_proto::model::Output::Speakers)
    );
    env.device = Device::Switching(rec.clone(), None, 0.0, None);
    let mut sent = Vec::new();
    for args in [
        &[
            "--set-output",
            "Speakers",
            "--eq-preset",
            "AdventureAndAction",
        ][..],
        &[
            "--set-output",
            "Speakers",
            "--eq-preset",
            "AdventureAndAction",
            "--eq-preset-output",
            "Speakers",
        ],
    ] {
        let before = rec.log.borrow().hid.len();
        let (_, err, code) = shown(run(&argv(args), &mut env));
        assert_eq!(code, 0, "{err}");
        sent.push(rec.log.borrow().hid[before..].to_vec());
    }
    assert_eq!(sent[0], sent[1]);
}

#[test]
fn a_memory_that_cannot_be_saved_warns_and_still_switches() {
    use g6_proto::commands::select_output;
    use g6_proto::model::Output;
    let tmp = TempDir::new("memory-unwritable");
    // a folder where the file should be: the save fails
    std::fs::create_dir_all(tmp.0.join("output-memory.txt")).unwrap();
    let (sent, out) = real_run(&["--set-output", "Headphones"], &tmp, live_on(0x02));
    assert_eq!(sent, select_output(Output::Headphones));
    assert!(
        out.contains("warning: the output settings could not be saved"),
        "{out}"
    );
}

#[test]
fn a_speaker_layout_says_it_sends_nothing() {
    let tmp = TempDir::new("layout");
    let (sent, out) = real_run(&["--playback-speakers-to-5-1"], &tmp, live_exchanges());
    assert!(sent.is_empty());
    assert!(
        out.contains("speaker layout: nothing is sent to the G6")
            && out.contains(if cfg!(target_os = "macos") {
                g6_cli::os_settings::MAC_NO_SPEAKER_SETUP
            } else {
                g6_cli::env::OS_NOT_AVAILABLE
            }),
        "{out}"
    );
}

#[test]
fn both_direct_modes_on_are_refused_before_anything_is_sent() {
    let tmp = TempDir::new("both-direct");
    let rec = RecordingTransport::default();
    let mut env = TestEnv {
        device: Device::Recording(rec.clone()),
        status: None,
        toggle: tmp.0.join("toggle"),
    };
    let o = run(
        &dry(&argv(&[
            "--playback-direct-mode",
            "Enabled",
            "--playback-spdif-out-direct-mode",
            "Enabled",
        ])),
        &mut env,
    );
    let e = o.result.unwrap_err().to_string();
    assert!(e.contains("exclude each other"), "{e}");
    assert!(rec.log.borrow().hid.is_empty());
}

/// `--recording-voice-clarity` sets the noise reduction switch, so a saved profile takes it from that switch, not
/// from the Voice Clarity mode bit the G6 sets by itself.
#[test]
fn profile_save_takes_voice_clarity_from_the_noise_reduction_switch() {
    use g6_proto::status::RecordingStatus;
    let argv_of = |nr: bool, bit: bool| {
        let st = DeviceStatus {
            voice_clarity: Some(bit),
            recording: Some(RecordingStatus {
                noise_reduction: Some(nr),
                ..RecordingStatus::default()
            }),
            ..DeviceStatus::default()
        };
        profile_to_argv(&profile_from_status(&st)).unwrap()
    };
    let flag_value = |a: &[String]| {
        let i = a
            .iter()
            .position(|x| x == "--recording-voice-clarity")
            .unwrap();
        a[i + 1].clone()
    };
    // the bit on (say, echo cancellation is on) but noise reduction off: saved Disabled
    assert_eq!(flag_value(&argv_of(false, true)), "Disabled");
    assert_eq!(flag_value(&argv_of(true, true)), "Enabled");
}

/// A profile holds both Direct switches; one typed with --profile-load wins and the other from the profile is dropped.
#[test]
fn a_typed_direct_switch_wins_over_the_profile_s_other_one() {
    let tmp = TempDir::new("profile-direct");
    let path = tmp.0.join("p.json");
    let st = DeviceStatus {
        direct_mode: Some(true),
        spdif_direct: Some(true),
        ..DeviceStatus::default()
    };
    std::fs::write(&path, profile_file_text(&profile_from_status(&st))).unwrap();
    let path_s = path.to_string_lossy().into_owned();
    let sent = |typed: &[&str]| {
        let rec = RecordingTransport::default();
        let mut env = TestEnv {
            device: Device::Recording(rec.clone()),
            status: None,
            toggle: tmp.0.join("toggle"),
        };
        let mut a = vec!["--dry-run", "--profile-load", path_s.as_str()];
        a.extend_from_slice(typed);
        let o = run(&argv(&a), &mut env);
        assert!(o.result.is_ok(), "{typed:?}: {:?}", o.result);
        let hid: Vec<String> = rec.log.borrow().hid.iter().map(stripped_hex).collect();
        hid
    };
    let direct = sent(&["--playback-direct-mode", "Enabled"]);
    assert!(direct.contains(&"5a3903000501".to_string()), "{direct:?}");
    assert!(
        !direct.iter().any(|h| h.starts_with("5a3903000d")),
        "{direct:?}"
    );
    let spdif = sent(&["--playback-spdif-out-direct-mode", "Enabled"]);
    assert!(spdif.contains(&"5a3903000d01".to_string()), "{spdif:?}");
    assert!(
        !spdif.iter().any(|h| h.starts_with("5a39030005")),
        "{spdif:?}"
    );
}

/// A real S/PDIF-out Direct on reads Direct mode first: on, Direct off follows; a read with no answers sends it alone.
#[test]
fn spdif_direct_on_follows_the_read_and_a_failed_read_sends_it_alone() {
    let tmp = TempDir::new("spdif");
    let args = ["--playback-spdif-out-direct-mode", "Enabled"];
    // the live transcript has Direct mode on
    let (sent, _) = real_run(&args, &tmp, live_exchanges());
    let mut want = g6_proto::commands::spdif_direct(true);
    want.extend(g6_proto::commands::direct_mode(false));
    assert_eq!(sent, want);
    let silent: Exchanges = live_exchanges()
        .into_iter()
        .map(|(q, _)| (q, None))
        .collect();
    let (sent, _) = real_run(&args, &tmp, silent);
    assert_eq!(sent, g6_proto::commands::spdif_direct(true));
}

#[test]
fn a_g6_that_will_not_open_says_why() {
    let e = g6_device::DeviceError("Permission denied".into());
    let text = g6_cli::env::open_error(&e);
    assert!(
        text.contains("Permission denied") && text.contains("udev"),
        "{text}"
    );
}
