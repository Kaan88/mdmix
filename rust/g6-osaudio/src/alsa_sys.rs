//! The Linux backend's system side: [`crate::alsa::Alsa`] by running `amixer` (alsa-utils) and reading
//! `/proc/asound`, and the sound server's default devices by running `pactl` (PulseAudio, or PipeWire's
//! `pipewire-pulse`). Nothing here is linked against libasound: a missing tool is an error message, not a build
//! dependency.

use std::io::Read;
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use crate::alsa::{Alsa, card_of_node};

/// The real system.
pub(crate) struct System;

/// How long a `pactl` call may take: a sound server that hangs must not hold up a read of the mixer.
const PACTL_LIMIT: Duration = Duration::from_secs(3);

/// How long an `amixer` call may take. It answers in milliseconds; a window that closes may be waiting for the one that
/// unmutes the G6.
const AMIXER_LIMIT: Duration = Duration::from_secs(2);

/// Why `program` could not be started.
fn start_error(program: &str, e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => format!(
            "`{program}` was not found ({})",
            if program == "amixer" {
                "install alsa-utils"
            } else {
                "install the sound server's tools"
            }
        ),
        _ => format!("`{program}` could not be started: {e}"),
    }
}

/// Stdout of a finished `program`, or why it failed (its stderr, else its status).
fn outcome(
    program: &str,
    status: ExitStatus,
    stdout: &[u8],
    stderr: &[u8],
) -> Result<String, String> {
    if !status.success() {
        let err = String::from_utf8_lossy(stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("`{program}` failed ({status})")
        } else {
            err
        });
    }
    Ok(String::from_utf8_lossy(stdout).into_owned())
}

/// Runs `program` with `args` in the C locale; its stdout, or why it failed. It is given at most `limit`: past it the
/// child is killed and reaped, and the run is an error.
fn run_within(program: &str, args: &[&str], limit: Duration) -> Result<String, String> {
    let mut child = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| start_error(program, &e))?;
    // Read on threads, so a full pipe can't stall the child into the time limit.
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            buf
        })
    };
    let out = drain(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let err = drain(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let deadline = Instant::now() + limit;
    // Short at first: most calls are done in a few milliseconds.
    let mut nap = Duration::from_millis(1);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(nap);
                nap = (nap * 2).min(Duration::from_millis(10));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "`{program}` gave no answer within {} s",
                    limit.as_secs_f64()
                ));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("`{program}` could not be waited for: {e}"));
            }
        }
    };
    let (out, err) = (
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default(),
    );
    outcome(program, status, &out, &err)
}

/// `amixer` with `args`, within [`AMIXER_LIMIT`].
fn amixer(args: &[&str]) -> Result<String, String> {
    run_within("amixer", args, AMIXER_LIMIT)
}

impl Alsa for System {
    fn usb_cards(&mut self) -> Vec<(u32, String)> {
        let Ok(dir) = std::fs::read_dir("/proc/asound") else {
            return Vec::new();
        };
        dir.filter_map(|e| {
            let e = e.ok()?;
            let n: u32 = e.file_name().to_str()?.strip_prefix("card")?.parse().ok()?;
            let id = std::fs::read_to_string(e.path().join("usbid")).ok()?;
            Some((n, id.trim().to_string()))
        })
        .collect()
    }

    fn contents(&mut self, card: u32) -> Result<String, String> {
        amixer(&["-c", &card.to_string(), "contents"])
    }

    fn cget(&mut self, card: u32, id: &str) -> Result<String, String> {
        amixer(&["-c", &card.to_string(), "cget", id])
    }

    fn cset(&mut self, card: u32, id: &str, value: &str) -> Result<(), String> {
        amixer(&["-q", "-c", &card.to_string(), "cset", id, value]).map(|_| ())
    }
}

/// How long the sound server's defaults are taken as known: they change rarely, and asking costs four `pactl`
/// runs, so a mixer read right after a volume change does not ask again.
const DEFAULTS_KEPT: Duration = Duration::from_secs(10);

/// When the defaults were asked, for which card, and the answer.
type KeptDefaults = (Instant, u32, (bool, bool));

/// The last answer of [`defaults_on`].
static DEFAULTS: std::sync::Mutex<Option<KeptDefaults>> = std::sync::Mutex::new(None);

/// Whether the sound server's default output and input are on ALSA card `card`: (playback, recording). Unknown
/// (no `pactl`, no server, or one that doesn't answer within [`PACTL_LIMIT`]) reads as not default. An answer is
/// kept for [`DEFAULTS_KEPT`].
pub(crate) fn defaults_on(card: u32) -> (bool, bool) {
    let mut kept = DEFAULTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, c, d)) = *kept
        && c == card
        && at.elapsed() < DEFAULTS_KEPT
    {
        return d;
    }
    let d = ask_defaults(card);
    *kept = Some((Instant::now(), card, d));
    d
}

/// [`defaults_on`], asked of the sound server now.
/// A server that fails or doesn't answer once is not asked again in the same lookup, so a hung one costs one
/// [`PACTL_LIMIT`], not four.
fn ask_defaults(card: u32) -> (bool, bool) {
    ask_defaults_with(card, |args| run_within("pactl", args, PACTL_LIMIT))
}

/// [`ask_defaults`] with `pactl` given (the tests' fake).
fn ask_defaults_with(
    card: u32,
    mut pactl: impl FnMut(&[&str]) -> Result<String, String>,
) -> (bool, bool) {
    let mut on = |get: &str, list: &str| -> Result<bool, String> {
        let name = pactl(&[get])?;
        let text = pactl(&["list", list])?;
        Ok(card_of_node(&text, name.trim()) == Some(card))
    };
    let Ok(sink) = on("get-default-sink", "sinks") else {
        return (false, false);
    };
    (sink, on("get-default-source", "sources").unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    // `sh`, `printf` and `sleep` stand in for a pactl that answers, fails or hangs.
    #[test]
    fn a_call_that_hangs_is_killed_at_its_limit() {
        let t = Instant::now();
        let e = run_within("sleep", &["10"], Duration::from_millis(200)).unwrap_err();
        assert!(e.contains("gave no answer within 0.2 s"), "{e}");
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    }

    /// A server that doesn't answer the first ask is not asked again in the same lookup.
    #[test]
    fn a_hung_server_is_asked_once() {
        let mut asked = Vec::new();
        let d = ask_defaults_with(3, |args| {
            asked.push(args.join(" "));
            Err("`pactl` gave no answer within 3 s".into())
        });
        assert_eq!(d, (false, false));
        assert_eq!(asked, ["get-default-sink"]);
        // one that answers: both looked up
        let mut asked = 0;
        let d = ask_defaults_with(3, |args| {
            asked += 1;
            Ok(match args {
                ["get-default-sink"] => "s".into(),
                ["get-default-source"] => "i".into(),
                _ => "Sink #1\n\tName: s\n\talsa.card = \"3\"\nSource #2\n\tName: i\n\talsa.card = \"4\"\n".into(),
            })
        });
        assert_eq!(d, (true, false));
        assert_eq!(asked, 4);
    }

    #[test]
    fn a_call_that_answers_gives_its_output_or_its_error() {
        let ok = run_within("sh", &["-c", "printf 'Name: x\\n'"], Duration::from_secs(5));
        assert_eq!(ok.as_deref(), Ok("Name: x\n"));
        let e = run_within(
            "sh",
            &["-c", "echo nope >&2; exit 3"],
            Duration::from_secs(5),
        );
        assert_eq!(e, Err("nope".to_string()));
        let e = run_within("no-such-program-mdmix", &[], Duration::from_secs(1)).unwrap_err();
        assert!(e.contains("was not found"), "{e}");
    }

    #[test]
    fn a_long_answer_does_not_fill_the_pipe_into_the_limit() {
        // about 200 kB, more than a pipe holds
        let out = run_within(
            "sh",
            &[
                "-c",
                "i=0; while [ $i -lt 20000 ]; do echo 0123456789; i=$((i+1)); done",
            ],
            Duration::from_secs(20),
        )
        .unwrap();
        assert_eq!(out.len(), 220_000);
    }
}
