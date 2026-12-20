//! Start at sign-in ("Start with Windows", "Open at login"), through the toolkit's `mdshared_app::autostart`: the
//! Windows Run value, a macOS LaunchAgent, a Linux XDG autostart entry. Each starts this program with `--tray`.
//!
//! The names are the ones versions up to 0.7.0 wrote, so their entries are still this app's: the Run value
//! `mdmix G6` (which the installer writes and the uninstaller removes, `installer/mdmix.iss`) and
//! `~/.config/autostart/mdmix-g6-gui.desktop`. macOS had none before.

use mdshared_app::autostart::{self, Command, Identity};
#[cfg(any(target_os = "macos", test))]
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

pub use mdshared_app::autostart::State;

/// The Run value's name, and the name in the Linux entry.
const NAME: &str = "mdmix G6";

/// The entry's file name less its extension: on Linux as it always was, on macOS the bundle's identifier
/// (`tools/release-macos.sh`), which is also the LaunchAgent's label. Windows uses no file.
const fn id(macos: bool) -> &'static str {
    if macos {
        "io.github.kaan88.mdmix"
    } else {
        "mdmix-g6-gui"
    }
}

fn identity(macos: bool) -> Identity {
    Identity::new(NAME, id(macos)).expect("a valid name and id")
}

fn command(exe: std::path::PathBuf) -> Command {
    Command::new(exe).arg("--tray")
}

/// What the window learns of the entry: what a change came to, if one was asked for, and what there is now.
#[derive(Debug)]
pub struct Answer {
    pub set: Option<(bool, Result<(), String>)>,
    pub state: State,
}

/// Changes the entry if `set` says so, then reads it. On macOS each step can take `launchctl` up to 3 s, so the window
/// asks on a thread there (`App::ask_autostart`). The tests touch nothing of this machine's: what is set is there.
pub fn ask(set: Option<bool>) -> Answer {
    let set = set.map(|on| (on, self::set(on)));
    let state = match &set {
        Some((true, Ok(()))) if cfg!(test) => State::Ours,
        _ => state(),
    };
    Answer { set, state }
}

/// What the entry is now, for this program: the registry's value, a file, and on macOS `launchctl`'s word on it.
fn state() -> State {
    if cfg!(test) {
        return State::Off;
    }
    crate::program_path().map_or(State::Off, |exe| {
        autostart::state(&identity(cfg!(target_os = "macos")), &exe)
    })
}

/// Adds or removes the entry. Turning it on also takes back a "turned off" in Task Manager or Login Items.
fn set(on: bool) -> Result<(), String> {
    if cfg!(test) {
        return Ok(());
    }
    let cmd = if on {
        Some(command(crate::program_path().map_err(|e| {
            format!("This program's path isn't known: {e}")
        })?))
    } else {
        None
    };
    autostart::set(&identity(cfg!(target_os = "macos")), cmd.as_ref()).map_err(|e| {
        format!(
            "{}: {e}.",
            crate::os::Os::says(
                "Start with Windows was not changed",
                "Open at login was not changed",
                "Start at sign-in was not changed",
            )
        )
    })
}

/// How long quitting waits for what was asked of [`Asks`]: as long as `launchctl` may take once. A change writes or
/// removes the entry's file before it asks `launchctl`.
pub const QUIT_WAIT: Duration = Duration::from_secs(3);

/// macOS: the thread that asks for the entry, one for all of it, so two clicks reach the system in their order.
#[cfg(any(target_os = "macos", test))]
pub struct Asks {
    asks: Sender<(u64, Option<bool>)>,
    /// Hung up when the thread leaves.
    left: Receiver<()>,
}

#[cfg(any(target_os = "macos", test))]
impl Asks {
    /// `take` is called on the thread with what each [`Asks::ask`] was given.
    pub fn start(mut take: impl FnMut(u64, Option<bool>) + Send + 'static) -> Asks {
        let (asks, rx) = mpsc::channel::<(u64, Option<bool>)>();
        let (here, left) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            let _here = here;
            for (click, set) in rx {
                take(click, set);
            }
        });
        Asks { asks, left }
    }

    pub fn ask(&self, click: u64, set: Option<bool>) {
        let _ = self.asks.send((click, set));
    }

    /// Asks no more, and waits `most` for what was asked already to be done. False when it took longer.
    pub fn finish(self, most: Duration) -> bool {
        drop(self.asks);
        self.left.recv_timeout(most) != Err(RecvTimeoutError::Timeout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Finishing waits for all that was asked, in order, and not for ever.
    #[test]
    fn the_asking_thread_finishes_what_was_asked() {
        let (tx, taken) = mpsc::channel();
        let asks = Asks::start(move |click, set| {
            std::thread::sleep(Duration::from_millis(20));
            let _ = tx.send((click, set));
        });
        for (click, set) in [(0, None), (1, Some(true)), (2, Some(false))] {
            asks.ask(click, set);
        }
        assert!(asks.finish(Duration::from_secs(60)));
        assert_eq!(
            taken.try_iter().collect::<Vec<_>>(),
            [(0, None), (1, Some(true)), (2, Some(false))]
        );
        // One that never answers, as long as `never` is there.
        let (never, stuck) = mpsc::channel::<()>();
        let asks = Asks::start(move |_, _| {
            let _ = stuck.recv();
        });
        asks.ask(1, Some(true));
        assert!(!asks.finish(Duration::from_millis(50)));
        drop(never);
    }

    use mdshared_app::autostart::{Plan, Target, classify, plan};
    use std::path::{Path, PathBuf};

    const EXE: &str = r"C:\Program Files\mdmix\g6-gui.exe";

    /// The Run value is the one versions up to 0.7.0 and the installer write, name and text, so the uninstaller finds
    /// it and an older copy reads it.
    #[test]
    fn the_run_value_is_the_installers() {
        let got = plan(
            &Target::RunValue,
            &identity(false),
            Some(&command(PathBuf::from(EXE))),
        )
        .expect("a plan");
        assert_eq!(
            got,
            Plan::RunValue {
                name: "mdmix G6".into(),
                data: Some(format!("\"{EXE}\" --tray")),
            }
        );
        let iss = include_str!("../../../installer/mdmix.iss");
        assert!(iss.contains(&format!("#define RunValue \"{NAME}\"")));
        assert!(iss.contains(r#"ValueData: """{app}\{#AppExe}"" --tray""#));
    }

    /// A Run value of an installed version: this copy's whatever its case and slashes, another copy's, or turned off in
    /// Task Manager.
    #[test]
    fn an_installed_versions_run_value_reads_as_before() {
        let read = |v: Option<&str>, off| classify(&Target::RunValue, v, off, Path::new(EXE));
        assert_eq!(read(None, false), State::Off);
        let ours = "\"c:/program files/MDMIX/g6-gui.exe\" --tray";
        assert_eq!(read(Some(ours), false), State::Ours);
        assert_eq!(read(Some(ours), true), State::Disabled);
        let other = "\"D:\\old\\g6-gui.exe\" --tray";
        assert_eq!(
            read(Some(other), false),
            State::Other("D:\\old\\g6-gui.exe".into())
        );
    }

    /// The entry 0.7.0 wrote on Linux, word for word, in the file this version looks in.
    #[test]
    fn the_linux_entry_of_0_7_0_is_still_ours() {
        let target = Target::XdgAutostart(PathBuf::from("/c/autostart"));
        assert_eq!(
            target.file(&identity(false)),
            Some(PathBuf::from("/c/autostart").join("mdmix-g6-gui.desktop"))
        );
        let entry = |exec: &str| {
            format!(
                "[Desktop Entry]\nType=Application\nName=mdmix G6\nComment=Control panel for the Sound BlasterX G6, \
                 started at sign-in\nExec={exec}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
            )
        };
        for (exec, exe) in [
            (
                "\"/home/u/My Apps/g6-gui\" --tray",
                "/home/u/My Apps/g6-gui",
            ),
            (
                "\"/a/\\\\$x \\\\`q\\\\` 100%%\\\\\\\\b/g6-gui\" --tray",
                "/a/$x `q` 100%\\b/g6-gui",
            ),
        ] {
            let text = entry(exec);
            let read = |t: &str, exe: &str| classify(&target, Some(t), false, Path::new(exe));
            assert_eq!(read(&text, exe), State::Ours, "{text}");
            assert_eq!(read(&text, "/opt/other"), State::Other(exe.into()));
            for off in ["Hidden=true", "X-GNOME-Autostart-enabled=false"] {
                let text = text.replace("X-GNOME-Autostart-enabled=true", off);
                assert_eq!(read(&text, exe), State::Disabled, "{off}");
            }
        }
    }

    /// A path an entry can't hold is refused, not written in part: a line break anywhere, a double quote on Windows
    /// (Linux escapes one).
    #[test]
    fn a_path_an_entry_cannot_hold_is_refused() {
        let xdg = || Target::XdgAutostart("/c/autostart".into());
        let agents = || Target::LaunchAgents("/h/Library/LaunchAgents".into());
        let refused = |target: Target, exe: &str| {
            plan(&target, &identity(false), Some(&command(exe.into()))).is_err()
        };
        for exe in ["/a/two\nlines/g6-gui", "/a/cr\r/g6-gui"] {
            assert!(refused(xdg(), exe) && refused(agents(), exe), "{exe:?}");
        }
        for exe in [
            "C:\\a\nb\\g6-gui.exe",
            "C:\\a\rb\\g6-gui.exe",
            "C:\\a\"b\\g6-gui.exe",
        ] {
            assert!(refused(Target::RunValue, exe), "{exe:?}");
        }
        assert!(!refused(xdg(), "/a/my \"apps\"/g6-gui"));
    }

    /// Linux and macOS compare the path as it is: one that differs in case is another copy.
    #[test]
    fn another_case_is_another_program_off_windows() {
        let target = Target::XdgAutostart("/c/autostart".into());
        let entry = "[Desktop Entry]\nExec=\"/opt/mdmix/g6-gui\" --tray\n";
        let read = |exe: &str| classify(&target, Some(entry), false, Path::new(exe));
        assert_eq!(read("/opt/mdmix/g6-gui"), State::Ours);
        assert_eq!(
            read("/opt/MDMIX/g6-gui"),
            State::Other("/opt/mdmix/g6-gui".into())
        );
    }

    /// Every system's own entry reads back as this program's, and says `--tray`.
    #[test]
    fn what_is_written_reads_back_as_ours() {
        for (target, macos, exe) in [
            (
                Target::XdgAutostart("/c/autostart".into()),
                false,
                "/home/u/My Apps/mdmix.AppImage",
            ),
            (
                Target::LaunchAgents("/h/Library/LaunchAgents".into()),
                true,
                "/Applications/mdmix.app/Contents/MacOS/mdmix",
            ),
        ] {
            let id = identity(macos);
            let Plan::File {
                path,
                contents: Some(text),
            } = plan(&target, &id, Some(&command(exe.into()))).expect("a plan")
            else {
                panic!("a file");
            };
            assert_eq!(Some(path), target.file(&id));
            assert!(text.contains("--tray"), "{text}");
            assert_eq!(
                classify(&target, Some(&text), false, Path::new(exe)),
                State::Ours
            );
        }
        // The label is the bundle's identifier.
        let script = include_str!("../../../tools/release-macos.sh");
        assert!(script.contains(&format!("BUNDLE_ID=\"{}\"", id(true))));
    }
}
