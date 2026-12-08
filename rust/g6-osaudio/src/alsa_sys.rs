//! The Linux backend's system side: [`crate::alsa::Alsa`] by running `amixer` (alsa-utils) and reading
//! `/proc/asound`, and the sound server's default devices by running `pactl` (PulseAudio, or PipeWire's
//! `pipewire-pulse`). Nothing here is linked against libasound: a missing tool is an error message, not a build
//! dependency.

use std::process::Command;

use crate::alsa::{Alsa, card_of_node};

/// The real system.
pub(crate) struct System;

/// Runs `program` with `args` in the C locale; its stdout, or why it failed.
fn run(program: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => format!(
                "`{program}` was not found ({})",
                if program == "amixer" {
                    "install alsa-utils"
                } else {
                    "install the sound server's tools"
                }
            ),
            _ => format!("`{program}` could not be started: {e}"),
        })?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("`{program}` failed ({})", out.status)
        } else {
            err
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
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
        run("amixer", &["-c", &card.to_string(), "contents"])
    }

    fn cset(&mut self, card: u32, id: &str, value: &str) -> Result<(), String> {
        run(
            "amixer",
            &["-q", "-c", &card.to_string(), "cset", id, value],
        )
        .map(|_| ())
    }
}

/// Whether the sound server's default output and input are on ALSA card `card`: (playback, recording). Unknown
/// (no `pactl`, no server) reads as not default.
pub(crate) fn defaults_on(card: u32) -> (bool, bool) {
    let on = |get: &str, list: &str| {
        let Ok(name) = run("pactl", &[get]) else {
            return false;
        };
        let Ok(text) = run("pactl", &["list", list]) else {
            return false;
        };
        card_of_node(&text, name.trim()) == Some(card)
    };
    (
        on("get-default-sink", "sinks"),
        on("get-default-source", "sources"),
    )
}
