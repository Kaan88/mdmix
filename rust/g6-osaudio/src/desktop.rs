//! The window's desktop glue on Windows, beside the audio glue because this crate is where the workspace keeps its
//! `unsafe`: the "Start with Windows" entry (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`) and the
//! notification-area (tray) icon (`Shell_NotifyIconW`). Other platforms get "not available" and no icon.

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
    #[cfg(not(windows))]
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
    let norm = |s: &str| s.replace('\\', "/").to_lowercase();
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
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = command;
        Err("Starting with the system is only set up on Windows.".into())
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
        assert_eq!(
            classify_autostart(Some("\"c:/apps/G6-GUI.exe\" --tray".into()), exe),
            Autostart::Ours
        );
        assert!(matches!(
            classify_autostart(Some("\"D:/old/g6-gui.exe\" --tray".into()), exe),
            Autostart::Stale(_)
        ));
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
