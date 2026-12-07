//! A release build on Windows has no console, so a panic or a startup failure would vanish. They are appended to
//! `g6-gui.log` next to the settings file (std only). The file starts again once it passes `MAX_BYTES`.

use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::prefs::Prefs;

const MAX_BYTES: u64 = 256 * 1024;

fn path() -> Option<PathBuf> {
    Prefs::path().map(|p| p.with_file_name("g6-gui.log"))
}

/// Append one line (`unix seconds: message`). Failing to write is ignored: there is nowhere left to say so.
pub fn append(message: &str) {
    let Some(path) = path() else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let big = std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES);
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true);
    if big {
        opts.write(true).truncate(true);
    } else {
        opts.append(true);
    }
    if let Ok(mut f) = opts.open(&path) {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let _ = writeln!(f, "{secs}: {}", message.replace('\n', "\n  "));
    }
}

/// Log every panic (with its thread and place), then run the default hook as before.
pub fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        append(&format!(
            "panic in thread {}: {info}",
            thread.name().unwrap_or("<unnamed>")
        ));
        default(info);
    }));
}
