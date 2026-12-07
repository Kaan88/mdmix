//! A release build on Windows has no console, so a panic or a startup failure would vanish. They are appended to
//! `g6-gui.log` next to the settings file (std only). Past `MAX_BYTES` the file is renamed to `g6-gui.old.log`
//! (replacing the previous one) and a new one starts.

use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::prefs::Prefs;

const MAX_BYTES: u64 = 256 * 1024;

fn path() -> Option<PathBuf> {
    Prefs::path().map(|p| p.with_file_name("g6-gui.log"))
}

/// Say a startup failure on stderr (where there is one) and in the log: `g6-gui: message`.
pub fn report(message: &str) {
    eprintln!("g6-gui: {message}");
    append(message);
}

/// Append one line (`unix seconds: message`). Failing to write is ignored: there is nowhere left to say so.
pub fn append(message: &str) {
    let Some(path) = path() else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = std::fs::rename(&path, path.with_file_name("g6-gui.old.log"));
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let line = format!("{secs}: {}\n", message.replace('\n', "\n  "));
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Log every panic (with its place), then run the default hook as before. The thread's name is left out: asking for
/// the current thread inside a panic hook is one more thing that can go wrong there.
pub fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        append(&format!("panic: {info}"));
        default(info);
    }));
}
