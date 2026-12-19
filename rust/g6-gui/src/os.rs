//! What the computer's own sound settings and desktop offer the window, per system. The pages show a control only
//! where its system can do it: a control that would do nothing is left out, not shown disabled. The model carries
//! one [`Os`] (this system's, [`Os::HERE`]), so the tests can draw either system's pages on any machine.

/// One system's capabilities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Os {
    /// As messages name the system: "Windows", "macOS".
    pub name: &'static str,
    /// The audio interface the window talks to, as notes name it: "Core Audio" on Windows and macOS, `None` where
    /// there is none yet (a Linux backend would name ALSA or PipeWire here).
    pub api: Option<&'static str>,
    /// An endpoint's settings behind its gear: Audio Quality, the balance and "Set Default".
    pub endpoint_settings: bool,
    /// A default communication device besides the default device.
    pub communication_role: bool,
    /// A speaker setup (stereo, 5.1, 7.1) of the G6's playback endpoint.
    pub speaker_setup: bool,
    /// The speaker test sound.
    pub speaker_test: bool,
    /// Voice Morph's Test (record, then play back).
    pub voice_test: bool,
    /// The monitoring parts (Line In, External Mic, SPDIF In played on the output).
    pub monitoring: bool,
    /// The playback level meter, and so the Music lighting effect that follows it.
    pub meter: bool,
    /// Only the selected input has a volume (macOS: the inputs are data sources of one device); elsewhere each input
    /// has its own or none is read.
    pub selected_input_only: bool,
    /// The mixer's "Mute mix" heading, Windows' own read-only state.
    pub mute_mix: bool,
    /// The Settings dialog's page of desktop options (start at sign-in, the tray icon).
    pub desktop_page: bool,
    /// The toolkit can send desktop notifications on this system.
    pub notifications: bool,
    /// The icon the window hides into is in the menu bar (macOS), not the notification area: the desktop page's
    /// words follow.
    pub menu_bar: bool,
    /// Starting at sign-in can be set from the desktop page. macOS: not yet, the row is left out until the toolkit's
    /// login-item module lands (the hook: `g6_osaudio::desktop::set_autostart` and `autostart_state`).
    pub autostart: bool,
    /// The window draws its own frame: the minimise, maximise and close buttons at the title row's right and the band
    /// round its edge that resizes it (Windows, and Linux for now). macOS keeps the system's frame, its title bar
    /// transparent under the title row (`mdshared_ui::window::identify`): the traffic lights at the row's left, the
    /// resizing and the shadow are the system's.
    pub own_caption_buttons: bool,
    /// The "Window backdrop" setting can show, and the window asks for one: Windows' DWM, macOS. Never on Linux (the
    /// owner's decision, 2026-12-09): neither the setting nor KWin's blur behind the chrome.
    pub backdrop: bool,
}

impl Os {
    pub const WINDOWS: Os = Os {
        name: "Windows",
        api: Some("Core Audio"),
        endpoint_settings: true,
        communication_role: true,
        speaker_setup: true,
        speaker_test: true,
        voice_test: true,
        monitoring: true,
        meter: true,
        selected_input_only: false,
        mute_mix: true,
        desktop_page: true,
        notifications: true,
        menu_bar: false,
        autostart: true,
        own_caption_buttons: true,
        backdrop: true,
    };

    /// macOS: one stereo device each way, its inputs as data sources of which one is selected; no monitoring
    /// controls, meter or test sounds (the owner's choice, 2026-12-07). The desktop page has the menu-bar item's
    /// options; opening at login waits for the toolkit.
    pub const MACOS: Os = Os {
        name: "macOS",
        api: Some("Core Audio"),
        endpoint_settings: true,
        communication_role: false,
        speaker_setup: false,
        speaker_test: false,
        voice_test: false,
        monitoring: false,
        meter: false,
        selected_input_only: true,
        mute_mix: false,
        desktop_page: true,
        notifications: false,
        menu_bar: true,
        autostart: false,
        own_caption_buttons: false,
        backdrop: true,
    };

    /// Linux (`doc/linux.md`): the G6's ALSA mixer controls through `amixer`, so the volumes and mutes of the
    /// playback master and of each input (each has its own capture volume), and the monitoring parts with their dB
    /// range. The desktop page, with start at sign-in (an XDG autostart entry) and the tray options (a StatusNotifierItem;
    /// without a host for it the window never hides, `App::without_icon`). Not yet: an
    /// endpoint's gear (the format, balance and defaults belong to the sound server), the speaker setup, the test
    /// sounds and the meter.
    pub const LINUX: Os = Os {
        name: "Linux",
        api: Some("ALSA"),
        monitoring: true,
        desktop_page: true,
        notifications: true,
        autostart: true,
        ..Os::OTHER
    };

    /// A system without a backend: none of the system's settings.
    pub const OTHER: Os = Os {
        name: "this system",
        api: None,
        endpoint_settings: false,
        communication_role: false,
        speaker_setup: false,
        speaker_test: false,
        voice_test: false,
        monitoring: false,
        meter: false,
        selected_input_only: false,
        mute_mix: false,
        desktop_page: false,
        notifications: false,
        menu_bar: false,
        autostart: false,
        own_caption_buttons: true,
        backdrop: false,
    };

    /// This system's.
    pub const HERE: Os = if cfg!(windows) {
        Os::WINDOWS
    } else if cfg!(target_os = "macos") {
        Os::MACOS
    } else if cfg!(target_os = "linux") {
        Os::LINUX
    } else {
        Os::OTHER
    };

    /// One of three wordings of a fixed message, by the system this build runs on: Windows' (as it always read),
    /// macOS's, or the one for a system without a backend. For the tips and errors that are `&'static str`.
    pub const fn says(
        windows: &'static str,
        macos: &'static str,
        other: &'static str,
    ) -> &'static str {
        if cfg!(windows) {
            windows
        } else if cfg!(target_os = "macos") {
            macos
        } else {
            other
        }
    }

    /// " (Core Audio)" where the interface is known, else nothing.
    pub fn api_note(&self) -> String {
        self.api.map(|a| format!(" ({a})")).unwrap_or_default()
    }

    /// The system's name as a possessive: "Windows'", "macOS's".
    pub fn owns(&self) -> String {
        if self.name.ends_with('s') && self.name != "macOS" {
            format!("{}'", self.name)
        } else {
            format!("{}'s", self.name)
        }
    }
}

/// Said when a profile's file chooser closed at once, having never opened.
pub const NO_CHOOSER: &str = Os::says(
    "The file chooser did not open.",
    "The file chooser did not open.",
    "The file chooser did not open: it needs the desktop's file chooser portal (xdg-desktop-portal) or zenity.",
);

/// Why no file chooser can open here, before trying: on Linux the chooser is the desktop portal, reached over the
/// session bus, or zenity, rfd's stand-in. `None` where one may open (Windows and macOS always have theirs).
pub fn chooser_missing() -> Option<&'static str> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let bus = std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some()
        || std::env::var_os("XDG_RUNTIME_DIR")
            .is_some_and(|d| std::path::Path::new(&d).join("bus").exists());
    let zenity = std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("zenity").is_file()));
    (!bus && !zenity).then_some(
        "No file chooser is available: it needs a desktop session bus with the file chooser portal \
         (xdg-desktop-portal), or zenity.",
    )
}
