//! g6-gui: the Sound BlasterX G6 control panel, drawn with the toolkit's `mdshared-ui`.
//!
//! Steps G2 to G4 of `doc/gui-plan.md`: the window, the pages and the settings dialog, fed by a status read from the
//! device, and the HID settings the `g6` CLI writes, written the same way (`intent`, `desk`, `worker`). `--shot`
//! renders a page to a PNG with no window and no device.

#![forbid(unsafe_code)]
// A release build on Windows is a GUI program: no console window opens behind it. Its stdout and stderr go nowhere
// unless redirected (`--shots` still writes its PNGs; from PowerShell use `Start-Process -Wait`, or a debug build, to
// see the text). A panic or a startup failure is appended to `g6-gui.log` (see `log`).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

/// The app's name, as the window's title, its title row and the tray icon's tip show it. The device card names the
/// G6 itself.
pub const APP_NAME: &str = "mdmix";

/// The program a launcher entry or start at sign-in runs: on Linux from an AppImage the AppImage itself (`$APPIMAGE`),
/// not the temporary mount it runs from; otherwise this executable.
pub fn program_path() -> std::io::Result<std::path::PathBuf> {
    let executable = std::env::current_exe()?;
    #[cfg(target_os = "linux")]
    if let Some(p) = appimage_cli::launcher(
        &executable,
        std::env::var_os("APPDIR").as_deref(),
        std::env::var_os("APPIMAGE").as_deref(),
    ) {
        return Ok(p);
    }
    Ok(executable)
}
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
mod access;
mod app;
#[cfg(target_os = "linux")]
mod appimage_cli;
mod args;
mod autostart;
mod cache;
mod chain;
mod desk;
mod dial;
mod dialog;
mod facts;
mod frame;
mod fx;
mod icons;
mod intent;
mod kit;
mod levels;
mod log;
mod model;
mod notices;
mod os;
mod pages;
mod pick;
mod prefs;
mod quiet;
mod sample;
mod shot;
mod update;
mod watch;
mod worker;

use std::path::Path;
use std::process::ExitCode;

use args::Mode;

/// Where shots go unless `--out` says: under `target/`, which git ignores.
const SHOT_DIR: &str = "target/g6-gui-shots";

/// `--remove-launcher`: the launcher entry and icon this program wrote, removed (Linux).
fn remove_launcher() -> ExitCode {
    #[cfg(target_os = "linux")]
    {
        match g6_osaudio::desktop::xdg::launcher::remove(&app::LAUNCHER) {
            Ok(true) => {
                println!("removed the launcher entry and icon");
                ExitCode::SUCCESS
            }
            Ok(false) => {
                println!("no launcher entry of g6-gui's to remove");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("g6-gui: the launcher entry could not be removed: {e}");
                ExitCode::FAILURE
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        println!("there is no launcher entry to remove on this system");
        ExitCode::SUCCESS
    }
}

fn main() -> ExitCode {
    #[cfg(target_os = "linux")]
    if let Some(code) = appimage_cli::dispatch() {
        return code;
    }

    log::install_panic_hook();
    // the OS-audio side's warnings (more than one G6) would be lost on stderr in a windowed build
    g6_osaudio::set_warn_sink(log::append);
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match args::parse(&argv) {
        Err(e) => {
            eprintln!("g6-gui: {e}\n\n{}", args::usage());
            ExitCode::from(2)
        }
        Ok(Mode::Help) => {
            print!("{}", args::usage());
            ExitCode::SUCCESS
        }
        Ok(Mode::RemoveLauncher) => remove_launcher(),
        Ok(Mode::Run { page, tray }) => {
            let restarted = mdshared_app::relaunch::is_restart(argv);
            let code = app::run(page, tray, restarted);
            if code != 0 {
                log::append(&format!("the window ended with exit code {code}"));
            }
            ExitCode::from(u8::try_from(code).unwrap_or(1))
        }
        Ok(Mode::Shot(a)) => match shot::write(&a, Path::new(SHOT_DIR)) {
            Ok(path) => {
                println!("{}", path.display());
                ExitCode::SUCCESS
            }
            Err(e) => {
                log::report(&e.to_string());
                ExitCode::FAILURE
            }
        },
        Ok(Mode::Shots(dir)) => match shot::all(&dir) {
            Ok(made) => {
                println!("{} shots in {}", made.len(), dir.display());
                ExitCode::SUCCESS
            }
            Err(e) => {
                log::report(&e.to_string());
                ExitCode::FAILURE
            }
        },
    }
}
