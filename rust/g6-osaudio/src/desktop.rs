//! The window's desktop glue on Windows, beside the audio glue because this crate is where the workspace keeps its
//! `unsafe`: the "Start with Windows" entry (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`) and the
//! notification-area (tray) icon (`Shell_NotifyIconW`). On Linux, start at sign-in is an XDG autostart entry
//! (`$XDG_CONFIG_HOME/autostart/mdmix-g6-gui.desktop`, see [`xdg`]). Other platforms get "not available" and no
//! icon.

/// What the tray icon asks the window to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    /// A left click: show the window, or hide it when it is shown.
    Toggle,
    /// The menu's output choice: 0 Speakers, 1 Headphones.
    Output(u8),
    /// The menu's Open.
    Open,
    /// The menu's Quit.
    Quit,
    /// The icon is in the notification area now (Explorer took it, at the start or later).
    IconShown,
    /// Explorer refused the icon: `add` and `modify` are `GetLastError` after `NIM_ADD` and `NIM_MODIFY`. Said once
    /// per run of failures (the icon is tried again every few seconds).
    IconRefused { add: u32, modify: u32 },
}

/// The tray icon. Dropping it removes the icon and ends its thread.
pub struct Tray {
    #[cfg(windows)]
    inner: crate::win_desktop::TrayThread,
}

impl Tray {
    /// The icon's hidden window (a number), which takes a second start's hand-over and shows the app's window.
    #[cfg(windows)]
    pub fn hwnd(&self) -> isize {
        self.inner.hwnd()
    }

    /// Whether the icon is in the notification area now: false while Explorer won't take it yet (right after
    /// sign-in, say). The icon is retried every few seconds and when Explorer (re)starts.
    pub fn icon_shown(&self) -> bool {
        #[cfg(windows)]
        {
            self.inner.icon_shown()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    /// Tries the icon again now when it isn't shown, and says whether it is shown (see [`Tray::icon_shown`]).
    pub fn recheck(&self) -> bool {
        #[cfg(windows)]
        {
            self.inner.recheck()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    /// Puts an icon in the notification area: `ico` is an .ico file's bytes (its first image is used), `tip` the
    /// hover text. `on_event` is called on the icon's own thread. Returns as soon as the icon's window exists, without
    /// waiting for Explorer to take the icon (see [`Tray::icon_shown`]). `None` when the icon can't be made or on
    /// a platform without one.
    pub fn start(
        ico: &'static [u8],
        tip: &str,
        on_event: impl Fn(TrayEvent) + Send + 'static,
    ) -> Option<Tray> {
        #[cfg(windows)]
        {
            crate::win_desktop::TrayThread::start(ico, tip, Box::new(on_event))
                .map(|inner| Tray { inner })
        }
        #[cfg(not(windows))]
        {
            let _ = (ico, tip, on_event);
            None
        }
    }
}

#[cfg(windows)]
impl Drop for Tray {
    fn drop(&mut self) {
        self.inner.stop();
    }
}

/// The application id of `mdshared_app::single_mutex`: one running copy per session holds the mutex
/// `Local\mdshared-single.mdmix-g6-gui.mutex` (the installer's `AppMutex` waits for it to go), and a second start
/// hands over to the first in a `WM_COPYDATA` of this id.
pub const INSTANCE_ID: &str = "mdmix-g6-gui";

/// The name of the "Start with Windows" entry.
pub const AUTOSTART_NAME: &str = "mdmix G6";

/// The "Start with Windows" entry, as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Autostart {
    Off,
    /// It starts this program.
    Ours,
    /// It starts another program (an older copy, moved or deleted): the command it runs.
    Stale(String),
}

/// What the "Start with Windows" entry starts, compared with `exe` (this program).
pub fn autostart_state(exe: &std::path::Path) -> Autostart {
    #[cfg(windows)]
    {
        classify_autostart(crate::win_desktop::autostart_value(), exe)
    }
    #[cfg(target_os = "linux")]
    {
        let entry = xdg::entry_path().and_then(|p| std::fs::read_to_string(p).ok());
        classify_autostart(entry.as_deref().and_then(xdg::exec_of), exe)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = exe;
        Autostart::Off
    }
}

/// [`autostart_state`] for the entry's value: ours when its program (quoted, as [`autostart_command`] writes it) is
/// `exe`, compared without regard to case or slash direction.
pub fn classify_autostart(value: Option<String>, exe: &std::path::Path) -> Autostart {
    let Some(v) = value else {
        return Autostart::Off;
    };
    let program = match v.strip_prefix('"').and_then(|r| r.split_once('"')) {
        Some((p, _)) => p.to_string(),
        None => v.split_whitespace().next().unwrap_or_default().to_string(),
    };
    // Windows' paths ignore case and slash direction; elsewhere a path is what it says, byte for byte.
    let norm = |s: &str| {
        if cfg!(windows) {
            s.replace('\\', "/").to_lowercase()
        } else {
            s.to_string()
        }
    };
    if norm(&program) == norm(&exe.to_string_lossy()) {
        Autostart::Ours
    } else {
        Autostart::Stale(v)
    }
}

/// Adds the "Start with Windows" entry, running `command` (the program, quoted, and its arguments), or removes it
/// for `None`.
///
/// macOS: the hook for "Open at login". It answers "not available yet" until the toolkit's login-item module
/// lands; then it registers the app there, [`autostart_state`] reads it back, and g6-gui's `Os::MACOS.autostart`
/// turns on to show the row.
pub fn set_autostart(command: Option<&str>) -> Result<(), String> {
    #[cfg(windows)]
    {
        crate::win_desktop::set_autostart(command)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = command;
        Err("Open at login is not available yet.".into())
    }
    #[cfg(target_os = "linux")]
    {
        xdg::set(command)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = command;
        Err("Starting with the system is only set up on Windows and Linux.".into())
    }
}

/// Linux's start at sign-in: an XDG autostart entry (the freedesktop.org Desktop Application Autostart
/// Specification), which KDE, GNOME, Xfce and other session managers run at sign-in. Written for this user only.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub mod xdg {
    use std::path::PathBuf;

    /// The entry's file name.
    pub const FILE_NAME: &str = "mdmix-g6-gui.desktop";

    /// Where the entry goes: `$XDG_CONFIG_HOME/autostart`, else `~/.config/autostart`. A base that is not an
    /// absolute path counts as not set, as the specification says. `None` when neither is known.
    pub fn entry_path() -> Option<PathBuf> {
        let env = |k: &str| {
            std::env::var_os(k)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let config = env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))?;
        Some(config.join("autostart").join(FILE_NAME))
    }

    /// One argument of an `Exec` key, quoted as the Desktop Entry Specification asks: in double quotes, with `"`,
    /// `` ` ``, `$` and `\` escaped by a backslash, and `%` doubled (a field code otherwise).
    fn quote_arg(arg: &str) -> String {
        let mut out = String::from("\"");
        for c in arg.chars() {
            match c {
                '"' | '`' | '$' | '\\' => {
                    out.push('\\');
                    out.push(c);
                }
                '%' => out.push_str("%%"),
                _ => out.push(c),
            }
        }
        out.push('"');
        out
    }

    /// A string value of a desktop entry: a backslash is written `\\` (the file's own escaping, applied after the
    /// `Exec` quoting).
    fn string_value(v: &str) -> String {
        v.replace('\\', "\\\\")
    }

    /// The `Exec` value for `command` as [`super::autostart_command`] makes it: the program, quoted, then its
    /// arguments (plain words such as `--tray`).
    pub fn exec_line(command: &str) -> String {
        let (program, rest) = match command.strip_prefix('"').and_then(|r| r.split_once('"')) {
            Some((p, rest)) => (p, rest.trim()),
            None => command.split_once(' ').unwrap_or((command, "")),
        };
        let mut line = quote_arg(program);
        for arg in rest.split_whitespace() {
            line.push(' ');
            line.push_str(&arg.replace('%', "%%"));
        }
        line
    }

    /// The whole entry for `command`.
    pub fn entry(command: &str) -> String {
        format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name={}\n\
             Comment=Control panel for the Sound BlasterX G6, started at sign-in\n\
             Exec={}\n\
             Terminal=false\n\
             X-GNOME-Autostart-enabled=true\n",
            super::AUTOSTART_NAME,
            string_value(&exec_line(command))
        )
    }

    /// The command an entry runs, as [`super::classify_autostart`] reads it (the program in double quotes, then
    /// the rest): `None` when the entry is hidden, turned off or has no `Exec`.
    pub fn exec_of(text: &str) -> Option<String> {
        let mut exec = None;
        for line in text.lines() {
            let line = line.trim();
            if line == "Hidden=true" || line == "X-GNOME-Autostart-enabled=false" {
                return None;
            }
            if let Some(v) = line.strip_prefix("Exec=") {
                exec = Some(v.trim().to_string());
            }
        }
        let exec = exec?.replace("\\\\", "\\");
        // the program, unquoted (`\x` is `x` inside the quotes)
        let (program, rest) = match exec.strip_prefix('"') {
            Some(r) => {
                let mut prog = String::new();
                let mut chars = r.chars();
                loop {
                    match chars.next()? {
                        '\\' => prog.push(chars.next()?),
                        '"' => break,
                        c => prog.push(c),
                    }
                }
                (prog, chars.as_str().trim().to_string())
            }
            None => match exec.split_once(' ') {
                Some((p, r)) => (p.to_string(), r.trim().to_string()),
                None => (exec.clone(), String::new()),
            },
        };
        let program = program.replace("%%", "%");
        Some(if rest.is_empty() {
            format!("\"{program}\"")
        } else {
            format!("\"{program}\" {}", rest.replace("%%", "%"))
        })
    }

    /// Refuses a command whose program path has a double quote or a line break: the entry's `Exec` line could not
    /// hold it faithfully (a quote would end the program early, a line break would end the line).
    pub fn refuse_unsafe(command: &str) -> Result<(), String> {
        let quotes = command.matches('"').count();
        if command.contains(['\n', '\r']) || quotes > 2 {
            return Err(
                "This program's path has a double quote or a line break, which a start-at-sign-in entry can't hold. Move the program to a plain path and try again."
                    .into(),
            );
        }
        Ok(())
    }

    /// Writes the entry for `command`, or removes it for `None`. The file is written beside its place and renamed
    /// into it, so a session reading it at that moment never sees half an entry.
    pub fn set(command: Option<&str>) -> Result<(), String> {
        let path =
            entry_path().ok_or("No configuration folder is known (XDG_CONFIG_HOME, HOME).")?;
        let Some(command) = command else {
            return match std::fs::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(format!("{}: {e}", path.display())),
            };
        };
        refuse_unsafe(command)?;
        let dir = path.parent().ok_or("no autostart folder")?;
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let tmp = path.with_extension("desktop.tmp");
        std::fs::write(&tmp, entry(command)).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The launcher entry and icon of the window, so the desktop shows its icon on the taskbar and in the launcher:
    /// KDE and GNOME find a Wayland window's icon through the desktop entry named as its app id (and an X11 window's
    /// through `StartupWMClass`). The rules are the toolkit's for an AppImage (`mdshared_ui::desktop_entry`), for the
    /// program wherever it runs from:
    ///
    /// - `$XDG_DATA_HOME/applications/<name>.desktop` and `icons/hicolor/256x256/apps/<name>.png` (or under
    ///   `~/.local/share`), for this user only;
    /// - the entry carries a [`MARKER`] line naming the program; a file of that name without it is the user's own
    ///   and is never touched, and nothing is written when the system already has an entry of that name (a
    ///   package's, in `$XDG_DATA_DIRS`);
    /// - written only when missing or different (another program path, another icon), the icon first, each to a
    ///   file beside its place renamed into it; never removed (as the toolkit leaves an AppImage's).
    pub mod launcher {
        use std::path::{Path, PathBuf};

        /// The line that makes an entry this program's.
        pub const MARKER: &str = "X-Mdmix-Exec=";

        /// What the launcher is told.
        #[derive(Clone, Copy, Debug)]
        pub struct Spec {
            /// The entry's and the icon's file stem, the icon name and the window class: the app id the window is
            /// identified with (`g6-gui`).
            pub name: &'static str,
            /// `Name=`.
            pub display_name: &'static str,
            /// `Comment=`.
            pub comment: &'static str,
            /// `Categories=`.
            pub categories: &'static [&'static str],
            /// The 256 px PNG icon.
            pub icon_png: &'static [u8],
            /// The program's version, recorded in the entry, so a new one rewrites it.
            pub version: &'static str,
        }

        /// What [`ensure_in`] did.
        #[derive(Debug, PartialEq, Eq)]
        pub enum Outcome {
            Written,
            UpToDate,
            /// An entry of that name without the marker: the user's, left alone.
            NotOurs,
            /// The system has an entry of that name: it is used.
            SystemHasOne,
            /// A name or path that can't be written safely.
            Refused,
        }

        /// A string value: control characters (a newline would start a new key) as spaces, backslashes escaped.
        fn text(s: &str) -> String {
            s.chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect::<String>()
                .replace('\\', "\\\\")
        }

        /// The whole entry for the program at `exe`.
        pub fn render(spec: &Spec, exe: &str) -> String {
            let exec = super::string_value(&super::quote_arg(exe));
            let categories: String = spec
                .categories
                .iter()
                .map(|c| format!("{};", text(c)))
                .collect();
            format!(
                "[Desktop Entry]\nType=Application\nName={}\nComment={}\nExec={exec}\nIcon={}\nStartupWMClass={}\n\
                 Categories={categories}\nTerminal=false\nX-Mdmix-Version={}\n{MARKER}{}\n",
                text(spec.display_name),
                text(spec.comment),
                spec.name,
                spec.name,
                text(spec.version),
                text(exe),
            )
        }

        fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
            std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
            let mut tmp = path.as_os_str().to_os_string();
            tmp.push(format!(".tmp{}", std::process::id()));
            let tmp = PathBuf::from(tmp);
            let result = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, path));
            if result.is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
            result
        }

        /// The work of [`ensure`]: for the program at `exe`, in the data folder `data_home`, with the system's data
        /// folders `system` (where a package's entry would be).
        pub fn ensure_in(
            spec: &Spec,
            exe: &Path,
            data_home: &Path,
            system: &[PathBuf],
        ) -> std::io::Result<Outcome> {
            let name_ok = !spec.name.is_empty()
                && spec
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
            let Some(path) = exe
                .to_str()
                .filter(|p| name_ok && !p.contains(['\n', '\r', '"']))
            else {
                return Ok(Outcome::Refused);
            };
            let file = format!("{}.desktop", spec.name);
            if system
                .iter()
                .any(|d| d.join("applications").join(&file).is_file())
            {
                return Ok(Outcome::SystemHasOne);
            }
            let entry = data_home.join("applications").join(&file);
            let icon = data_home
                .join("icons/hicolor/256x256/apps")
                .join(format!("{}.png", spec.name));
            let want = render(spec, path);
            match std::fs::read_to_string(&entry) {
                Ok(old) => {
                    if !old.lines().any(|l| l.starts_with(MARKER)) {
                        return Ok(Outcome::NotOurs);
                    }
                    let icon_same = std::fs::read(&icon).is_ok_and(|b| b == spec.icon_png);
                    if old == want && icon_same {
                        return Ok(Outcome::UpToDate);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                // unreadable (not UTF-8, no permission): not ours to judge
                Err(_) => return Ok(Outcome::NotOurs),
            }
            // the icon first, so an entry never names an icon that isn't there yet
            write_atomic(&icon, spec.icon_png)?;
            write_atomic(&entry, want.as_bytes())?;
            Ok(Outcome::Written)
        }

        /// Removes this program's entry and icon from `data_home`: only an entry with the [`MARKER`] (the user's own
        /// is left, and its icon too). `Ok(false)` when there was none of ours.
        pub fn remove_in(spec: &Spec, data_home: &Path) -> std::io::Result<bool> {
            let entry = data_home
                .join("applications")
                .join(format!("{}.desktop", spec.name));
            let ours = std::fs::read_to_string(&entry)
                .is_ok_and(|t| t.lines().any(|l| l.starts_with(MARKER)));
            if !ours {
                return Ok(false);
            }
            std::fs::remove_file(&entry)?;
            let icon = data_home
                .join("icons/hicolor/256x256/apps")
                .join(format!("{}.png", spec.name));
            match std::fs::remove_file(&icon) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            Ok(true)
        }

        /// [`remove_in`] for this user's data folder.
        pub fn remove(spec: &Spec) -> Result<bool, String> {
            let home = data_home().ok_or("No data folder is known (XDG_DATA_HOME, HOME).")?;
            remove_in(spec, &home).map_err(|e| e.to_string())
        }

        /// `$XDG_DATA_HOME` when absolute, else `~/.local/share`.
        fn data_home() -> Option<PathBuf> {
            let abs = |k: &str| {
                std::env::var_os(k)
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
            };
            abs("XDG_DATA_HOME").or_else(|| abs("HOME").map(|h| h.join(".local/share")))
        }

        /// `$XDG_DATA_DIRS`, or its default.
        fn system_dirs() -> Vec<PathBuf> {
            let dirs = std::env::var("XDG_DATA_DIRS")
                .ok()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
            dirs.split(':')
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .collect()
        }

        /// Writes the entry and icon for the program at `exe` (from an AppImage: the AppImage, not its mount), on a
        /// thread of its own (the window doesn't wait); what it did goes to `report`. Every failure is only reported.
        pub fn ensure(spec: Spec, exe: PathBuf, report: fn(&str)) {
            let _ = std::thread::Builder::new()
                .name("g6-desktop-entry".into())
                .spawn(move || {
                    let Some(home) = data_home() else {
                        return;
                    };
                    match ensure_in(&spec, &exe, &home, &system_dirs()) {
                        Ok(Outcome::Written) => {
                            report(&format!("launcher entry written for {}", exe.display()))
                        }
                        Ok(Outcome::Refused) => report(&format!(
                            "no launcher entry: this program's path ({}) or name can't go in one",
                            exe.display()
                        )),
                        Ok(Outcome::UpToDate | Outcome::NotOurs | Outcome::SystemHasOne) => {}
                        Err(e) => report(&format!("the launcher entry could not be written: {e}")),
                    }
                });
        }
    }
}

/// The command line for the entry: the program, quoted, then `args`.
pub fn autostart_command(exe: &std::path::Path, args: &str) -> String {
    let exe = exe.to_string_lossy();
    if args.is_empty() {
        format!("\"{exe}\"")
    } else {
        format!("\"{exe}\" {args}")
    }
}

/// The image of an .ico file for `size` px: the smallest at least that big, else the biggest. (offset, length) of
/// its bytes (a PNG or a DIB, both of which `CreateIconFromResourceEx` takes), or `None` when it is not an icon.
pub fn icon_image_for(ico: &[u8], size: u32) -> Option<(usize, usize)> {
    let u16_at = |i: usize| Some(u16::from_le_bytes([*ico.get(i)?, *ico.get(i + 1)?]));
    let count = usize::from(u16_at(4)?);
    if u16_at(0)? != 0 || u16_at(2)? != 1 || count == 0 {
        return None;
    }
    let mut entries = Vec::new();
    for k in 0..count {
        let e = 6 + 16 * k;
        let w = match *ico.get(e)? {
            0 => 256,
            w => u32::from(w),
        };
        let at = |i: usize| -> Option<usize> {
            Some(u32::from_le_bytes([
                *ico.get(i)?,
                *ico.get(i + 1)?,
                *ico.get(i + 2)?,
                *ico.get(i + 3)?,
            ]) as usize)
        };
        let (len, off) = (at(e + 8)?, at(e + 12)?);
        if off.checked_add(len)? <= ico.len() {
            entries.push((w, off, len));
        }
    }
    let pick = entries
        .iter()
        .filter(|(w, _, _)| *w >= size)
        .min_by_key(|(w, _, _)| *w)
        .or_else(|| entries.iter().max_by_key(|(w, _, _)| *w))?;
    Some((pick.1, pick.2))
}

/// Gives the window `hwnd` (a Win32 window handle) the icons of `ico`: the small one for the title and the
/// large one for the taskbar and Alt+Tab. Nothing on other platforms.
pub fn set_window_icon(hwnd: isize, ico: &'static [u8]) {
    #[cfg(windows)]
    crate::win_desktop::set_window_icon(hwnd, ico);
    #[cfg(not(windows))]
    let _ = (hwnd, ico);
}

/// The first image of an .ico file: (offset, length) of its bytes, or `None` when it is not one.
pub fn first_icon_image(ico: &[u8]) -> Option<(usize, usize)> {
    let u16_at = |i: usize| Some(u16::from_le_bytes([*ico.get(i)?, *ico.get(i + 1)?]));
    let u32_at = |i: usize| {
        Some(u32::from_le_bytes([
            *ico.get(i)?,
            *ico.get(i + 1)?,
            *ico.get(i + 2)?,
            *ico.get(i + 3)?,
        ]))
    };
    if u16_at(0)? != 0 || u16_at(2)? != 1 || u16_at(4)? == 0 {
        return None;
    }
    let len = u32_at(6 + 8)? as usize;
    let off = u32_at(6 + 12)? as usize;
    (off.checked_add(len)? <= ico.len()).then_some((off, len))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_quotes_the_program() {
        let p = std::path::Path::new("C:/Program Files/mdmix/g6-gui.exe");
        assert_eq!(
            autostart_command(p, "--tray"),
            "\"C:/Program Files/mdmix/g6-gui.exe\" --tray"
        );
    }

    #[test]
    fn an_entry_for_another_program_is_stale() {
        let exe = std::path::Path::new("C:\\Apps\\g6-gui.exe");
        assert_eq!(classify_autostart(None, exe), Autostart::Off);
        // Windows ignores case and slash direction; Linux compares the path exactly
        let other_case = classify_autostart(Some("\"c:/apps/G6-GUI.exe\" --tray".into()), exe);
        if cfg!(windows) {
            assert_eq!(other_case, Autostart::Ours);
        } else {
            assert!(matches!(other_case, Autostart::Stale(_)), "{other_case:?}");
            assert_eq!(
                classify_autostart(Some("\"C:\\Apps\\g6-gui.exe\" --tray".into()), exe),
                Autostart::Ours
            );
        }
        assert!(matches!(
            classify_autostart(Some("\"D:/old/g6-gui.exe\" --tray".into()), exe),
            Autostart::Stale(_)
        ));
    }

    #[test]
    fn the_xdg_entry_runs_the_program_and_reads_back_as_ours() {
        let exe = std::path::Path::new("/home/u/My Apps/g6-gui");
        let cmd = autostart_command(exe, "--tray");
        let entry = xdg::entry(&cmd);
        assert!(entry.starts_with("[Desktop Entry]\nType=Application\nName=mdmix G6\n"));
        assert!(
            entry.contains("\nExec=\"/home/u/My Apps/g6-gui\" --tray\n"),
            "{entry}"
        );
        assert_eq!(xdg::exec_of(&entry).as_deref(), Some(cmd.as_str()));
        assert_eq!(
            classify_autostart(xdg::exec_of(&entry), exe),
            Autostart::Ours
        );
        let other = std::path::Path::new("/opt/old/g6-gui");
        assert!(matches!(
            classify_autostart(xdg::exec_of(&entry), other),
            Autostart::Stale(_)
        ));
    }

    #[test]
    fn the_xdg_exec_quotes_what_the_specification_reserves() {
        let exe = std::path::Path::new("/a/$x `q` 100%\\b/g6-gui");
        let cmd = autostart_command(exe, "--tray");
        assert_eq!(
            xdg::exec_line(&cmd),
            "\"/a/\\$x \\`q\\` 100%%\\\\b/g6-gui\" --tray"
        );
        // the file's own escaping doubles each backslash once more, and reading undoes both
        let entry = xdg::entry(&cmd);
        assert_eq!(
            classify_autostart(xdg::exec_of(&entry), exe),
            Autostart::Ours,
            "{entry}"
        );
    }

    #[test]
    fn a_path_with_a_quote_or_a_line_break_is_refused() {
        for exe in [
            "/a/my \"apps\"/g6-gui",
            "/a/two\nlines/g6-gui",
            "/a/cr\r/g6-gui",
        ] {
            let cmd = autostart_command(std::path::Path::new(exe), "--tray");
            let e = xdg::refuse_unsafe(&cmd).unwrap_err();
            assert!(e.contains("double quote or a line break"), "{e}");
        }
        let cmd = autostart_command(std::path::Path::new("/home/u/My Apps/g6-gui"), "--tray");
        assert_eq!(xdg::refuse_unsafe(&cmd), Ok(()));
    }

    fn launcher_spec() -> xdg::launcher::Spec {
        xdg::launcher::Spec {
            name: "g6-gui",
            display_name: "mdmix",
            comment: "Sound BlasterX G6 control panel",
            categories: &["AudioVideo", "Audio"],
            icon_png: b"not really a png",
            version: "0.6.0",
        }
    }

    #[test]
    fn the_launcher_entry_names_the_program_and_its_icon() {
        let e = xdg::launcher::render(&launcher_spec(), "/home/u/My Apps/g6-gui");
        assert!(
            e.starts_with("[Desktop Entry]\nType=Application\nName=mdmix\n"),
            "{e}"
        );
        for line in [
            "Exec=\"/home/u/My Apps/g6-gui\"",
            "Icon=g6-gui",
            "StartupWMClass=g6-gui",
            "Categories=AudioVideo;Audio;",
            "X-Mdmix-Exec=/home/u/My Apps/g6-gui",
        ] {
            assert!(e.lines().any(|l| l == line), "{line} in {e}");
        }
    }

    #[test]
    fn the_launcher_entry_is_written_once_and_never_over_another() {
        use xdg::launcher::{Outcome, ensure_in};
        let dir = std::env::temp_dir().join(format!("g6-launcher-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (home, sys) = (dir.join("home"), dir.join("sys"));
        let spec = launcher_spec();
        let exe = std::path::Path::new("/opt/mdmix/g6-gui");
        let entry = home.join("applications/g6-gui.desktop");
        let icon = home.join("icons/hicolor/256x256/apps/g6-gui.png");
        assert_eq!(
            ensure_in(&spec, exe, &home, std::slice::from_ref(&sys)).unwrap(),
            Outcome::Written
        );
        assert_eq!(std::fs::read(&icon).unwrap(), spec.icon_png);
        assert!(
            std::fs::read_to_string(&entry)
                .unwrap()
                .contains("X-Mdmix-Exec=/opt/mdmix/g6-gui")
        );
        assert_eq!(
            ensure_in(&spec, exe, &home, std::slice::from_ref(&sys)).unwrap(),
            Outcome::UpToDate
        );
        // moved: written again; an icon changed: written again
        let moved = std::path::Path::new("/home/u/bin/g6-gui");
        assert_eq!(
            ensure_in(&spec, moved, &home, std::slice::from_ref(&sys)).unwrap(),
            Outcome::Written
        );
        std::fs::write(&icon, b"old").unwrap();
        assert_eq!(
            ensure_in(&spec, moved, &home, std::slice::from_ref(&sys)).unwrap(),
            Outcome::Written
        );
        // the user's own entry (no marker) is never touched
        std::fs::write(&entry, "[Desktop Entry]\nName=mine\n").unwrap();
        assert_eq!(
            ensure_in(&spec, exe, &home, std::slice::from_ref(&sys)).unwrap(),
            Outcome::NotOurs
        );
        assert_eq!(
            std::fs::read_to_string(&entry).unwrap(),
            "[Desktop Entry]\nName=mine\n"
        );
        // a package's entry wins: nothing written
        std::fs::remove_file(&entry).unwrap();
        std::fs::create_dir_all(sys.join("applications")).unwrap();
        std::fs::write(sys.join("applications/g6-gui.desktop"), "x").unwrap();
        assert_eq!(
            ensure_in(&spec, exe, &home, std::slice::from_ref(&sys)).unwrap(),
            Outcome::SystemHasOne
        );
        assert!(!entry.exists());
        // removing: ours goes with its icon; the user's stays
        assert!(!xdg::launcher::remove_in(&spec, &home).unwrap());
        std::fs::remove_file(sys.join("applications/g6-gui.desktop")).unwrap();
        assert_eq!(ensure_in(&spec, exe, &home, &[]).unwrap(), Outcome::Written);
        assert!(xdg::launcher::remove_in(&spec, &home).unwrap());
        assert!(!entry.exists() && !icon.exists());
        std::fs::write(&entry, "[Desktop Entry]\nName=mine\n").unwrap();
        assert!(!xdg::launcher::remove_in(&spec, &home).unwrap());
        assert!(entry.exists());
        std::fs::remove_file(&entry).unwrap();
        // a path the Exec line can't hold
        let bad = std::path::Path::new("/a/\"q\"/g6-gui");
        assert_eq!(ensure_in(&spec, bad, &home, &[]).unwrap(), Outcome::Refused);
        // no temporary file left behind
        let left: Vec<_> = std::fs::read_dir(home.join("applications"))
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(left.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hidden_or_disabled_xdg_entry_is_off() {
        let entry = xdg::entry("\"/usr/bin/g6-gui\" --tray");
        let exe = std::path::Path::new("/usr/bin/g6-gui");
        for off in ["Hidden=true", "X-GNOME-Autostart-enabled=false"] {
            let text = entry.replace("X-GNOME-Autostart-enabled=true", off);
            assert_eq!(classify_autostart(xdg::exec_of(&text), exe), Autostart::Off);
        }
        assert_eq!(xdg::exec_of("[Desktop Entry]\nName=x\n"), None);
    }

    #[test]
    fn an_ico_s_first_image_is_found() {
        let mut ico = vec![0, 0, 1, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0];
        ico.extend(4u32.to_le_bytes());
        ico.extend(22u32.to_le_bytes());
        ico.extend([1, 2, 3, 4]);
        assert_eq!(first_icon_image(&ico), Some((22, 4)));
        assert_eq!(first_icon_image(&ico[..20]), None);
        assert_eq!(first_icon_image(b"not an icon at all"), None);
        // two entries, 16 and 32 px: the smallest at least as big as asked, else the biggest
        let mut two = vec![0, 0, 1, 0, 2, 0];
        two.extend([16, 16, 0, 0, 1, 0, 32, 0]);
        two.extend(1u32.to_le_bytes());
        two.extend(38u32.to_le_bytes());
        two.extend([32, 32, 0, 0, 1, 0, 32, 0]);
        two.extend(1u32.to_le_bytes());
        two.extend(39u32.to_le_bytes());
        two.extend([7, 9]);
        assert_eq!(icon_image_for(&two, 16), Some((38, 1)));
        assert_eq!(icon_image_for(&two, 20), Some((39, 1)));
        assert_eq!(icon_image_for(&two, 64), Some((39, 1)));
    }
}
