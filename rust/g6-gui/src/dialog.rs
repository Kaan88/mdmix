//! The Settings dialog: the toolkit's paged form with Appearance, Device, Profiles (save and load every sound setting,
//! as the Profiles page does) and the system's desktop page: "Windows" (Start with Windows, the notification-area
//! icon), "macOS" (the menu-bar item) or "Desktop" (Linux).

use mdshared_app::backdrop::Backdrop;
use mdshared_ui::corners::{self, Corners};
use mdshared_ui::settings::Row;
use mdshared_ui::settings::pages::{Form, Item, Page};

use crate::autostart::State as Autostart;
use crate::facts::DASH;
use crate::model::{Conn, Model};
use crate::prefs::{Prefs, Theme};

pub const THEME: u32 = 1;
pub const BACKDROP: u32 = 2;
pub const CORNERS: u32 = 3;
pub const FIRMWARE: u32 = 10;
pub const CONNECTION: u32 = 11;
pub const TRANSPORT: u32 = 12;
pub const READ: u32 = 13;
pub const PROFILE_SAVE: u32 = 14;
pub const PROFILE_LOAD: u32 = 15;
pub const MUTE_SWITCH: u32 = 16;
pub const AUTOSTART: u32 = 20;
pub const TRAY: u32 = 21;
pub const CLOSE_TRAY: u32 = 22;
pub const MIN_TRAY: u32 = 23;
pub const START_MIN: u32 = 24;

const OFF_ON: [&str; 2] = ["Off", "On"];
const FIRMWARE_REASON: &str = "Read from the G6.";
const CONNECTION_REASON: &str = "Looked up when the window opens and on Read again.";
const TRANSPORT_REASON: &str = "USB Audio Control comes with the volume reads.";

pub(crate) fn access_disabled_reason(item: &Item, page: &str) -> Option<&'static str> {
    if !item.is_disabled() {
        return None;
    }
    match item.row() {
        Row::Text { id: FIRMWARE, .. } => Some(FIRMWARE_REASON),
        Row::Text { id: CONNECTION, .. } => Some(CONNECTION_REASON),
        Row::Text { id: TRANSPORT, .. } => Some(TRANSPORT_REASON),
        _ => [WINDOWS_WORDS, MACOS_WORDS, LINUX_WORDS]
            .into_iter()
            .find(|words| words.page == page)
            .map(|words| words.needs_icon)
            .or(Some("Unavailable")),
    }
}

/// The desktop page's words, in the system's own.
struct DesktopWords {
    page: &'static str,
    autostart: &'static str,
    autostart_help: &'static str,
    /// The entry is there but turned off in the system's own list.
    turned_off: &'static str,
    /// The entry starts another copy of the app.
    another: &'static str,
    start_min: &'static str,
    start_min_help: &'static str,
    tray: &'static str,
    close: &'static str,
    close_help: &'static str,
    min: &'static str,
    min_help: &'static str,
    needs_icon: &'static str,
}

const WINDOWS_WORDS: DesktopWords = DesktopWords {
    page: "Windows",
    autostart: "Start with Windows",
    autostart_help: "Runs the app at sign-in, with the icon in the notification area.",
    turned_off: "Turned off in Task Manager's Startup apps. Turn on to start it again.",
    another: "Another copy starts at sign-in",
    start_min: "Start minimized",
    start_min_help: "At sign-in, stay in the notification area instead of opening the window.",
    tray: "Icon in the notification area",
    close: "Close to tray",
    close_help: "Closing the window hides it there; off, closing quits.",
    min: "Minimize to tray",
    min_help: "Minimizing hides the window there instead of the taskbar.",
    needs_icon: "Needs the icon in the notification area.",
};

/// Linux: start at sign-in is an XDG autostart entry; the tray icon is a StatusNotifierItem (KDE, GNOME with the
/// AppIndicator extension). Without a host for it there is no icon and the window never hides; the help says so.
const LINUX_WORDS: DesktopWords = DesktopWords {
    page: "Desktop",
    autostart: "Start at sign-in",
    autostart_help: "Runs the app at sign-in (an entry in ~/.config/autostart).",
    turned_off: "Turned off in the desktop's autostart settings. Turn on to start it again.",
    another: "Another copy starts at sign-in",
    start_min: "Start in the tray",
    start_min_help: "At sign-in, stay in the tray instead of opening the window. Where the desktop shows no tray icon, the window opens.",
    tray: "Icon in the tray",
    close: "Close to tray",
    close_help: "Closing the window hides it in the tray; off, closing quits. Where the desktop shows no tray icon, closing quits.",
    min: "Minimize to tray",
    min_help: "Minimizing hides the window in the tray. On Wayland a minimized window can't be told apart, so it stays on the taskbar there.",
    needs_icon: "Needs the tray icon.",
};

const MACOS_WORDS: DesktopWords = DesktopWords {
    page: "macOS",
    autostart: "Open at login",
    autostart_help: "Opens the app at login, with its item in the menu bar.",
    turned_off: "Turned off in System Settings, under Login Items. Turn on to open it again.",
    another: "Another copy opens at login",
    start_min: "Start hidden",
    start_min_help: "Started in the background, stay in the menu bar instead of opening the window.",
    tray: "Show in menu bar",
    close: "Close to menu bar",
    close_help: "Closing the window hides it there; off, closing quits.",
    min: "Minimise to menu bar",
    min_help: "Minimising hides the window there instead of the Dock.",
    needs_icon: "Needs the menu-bar item.",
};

/// The name of the program a start at sign-in entry runs: the file's, or the app bundle's it is in. Empty when the
/// entry names none.
fn program_name(program: &str) -> &str {
    let mut parts = program.rsplit(['/', '\\']);
    let file = parts.next().unwrap_or_default();
    parts.find(|p| p.ends_with(".app")).unwrap_or(file)
}

pub fn pages(prefs: &Prefs, model: &Model) -> Vec<Page> {
    let appearance = Page::new(
        "Appearance",
        vec![Item::new(Row::choice(
            THEME,
            "Theme",
            &Theme::LABELS,
            prefs.theme.index(),
        ))]
        .into_iter()
        // Only where the system can show it: Windows and macOS, never Linux (`Os::backdrop`).
        .chain(model.os.backdrop.then(|| {
            Item::new(
                Row::choice(
                    BACKDROP,
                    Backdrop::TITLE,
                    &Backdrop::LABELS,
                    prefs.backdrop.index(),
                )
                .help(Backdrop::HELP),
            )
        }))
        .chain([Item::new(
            Row::choice(
                CORNERS,
                Corners::SETTING_LABEL,
                &Corners::LABELS,
                prefs.corners.index(),
            )
            .help(corners::setting_help()),
        )])
        .collect(),
    );
    let connection = match &model.conn {
        Conn::Connected => "Connected".to_string(),
        Conn::Reading => "Reading…".to_string(),
        Conn::Cached => "Reading… (the last values are shown)".to_string(),
        Conn::Away(why) => format!("Not connected: {why}"),
    };
    let mut device = vec![
        Item::new(Row::text(
            FIRMWARE,
            "Firmware",
            model.status.firmware.clone().unwrap_or_else(|| DASH.into()),
        ))
        .disabled(FIRMWARE_REASON),
        Item::new(Row::text(CONNECTION, "Connection", connection)).disabled(CONNECTION_REASON),
        Item::new(Row::text(TRANSPORT, "Transport", "HID, interface 4")).disabled(TRANSPORT_REASON),
        Item::gap(),
        Item::new(Row::action(READ, "Status", "Read again")),
    ];
    // Only where the G6's playback can be muted.
    if model.os.api.is_some() {
        device.extend([
            Item::gap(),
            Item::new(
                Row::choice(
                    MUTE_SWITCH,
                    "Mute while switching output",
                    &OFF_ON,
                    usize::from(prefs.mute_switch),
                )
                .help("Mutes playback for a moment, so a jump in volume isn't heard."),
            ),
        ]);
    }
    let device = Page::new("Device", device);
    let profiles = Page::new(
        "Profiles",
        crate::intent::ProfileFile::ALL
            .into_iter()
            .map(|f| {
                // The toolkit's action row has no help line (`Row::help` leaves it out), so only the label.
                let (label, _) = crate::pages::profile_words(f);
                let id = match f {
                    crate::intent::ProfileFile::Save => PROFILE_SAVE,
                    crate::intent::ProfileFile::Load => PROFILE_LOAD,
                };
                Item::new(Row::action(id, label, f.label()))
            })
            .collect(),
    );
    let words = if model.os.menu_bar {
        &MACOS_WORDS
    } else if model.os.name == crate::os::Os::LINUX.name {
        &LINUX_WORDS
    } else {
        &WINDOWS_WORDS
    };
    let autostart_help = match &model.autostart {
        Autostart::Other(program) => {
            let name = match program_name(program) {
                "" => String::new(),
                name => format!(" ({name})"),
            };
            format!("{}{name}. Turn on to start this one.", words.another)
        }
        Autostart::Disabled => words.turned_off.to_string(),
        _ => words.autostart_help.to_string(),
    };
    let needs_icon = |item: Item| {
        if prefs.tray {
            item
        } else {
            item.disabled(words.needs_icon)
        }
    };
    let mut items = Vec::new();
    // Left out where starting at sign-in can't be set (macOS outside an app bundle), and with it starting hidden,
    // which only such a start does.
    if model.os.autostart {
        items.push(Item::new(
            Row::choice(
                AUTOSTART,
                words.autostart,
                &OFF_ON,
                usize::from(model.autostart.is_on()),
            )
            .help(&autostart_help),
        ));
        items.push(Item::new(
            Row::choice(
                START_MIN,
                words.start_min,
                &OFF_ON,
                usize::from(prefs.start_minimized),
            )
            .help(words.start_min_help),
        ));
    }
    items.extend([
        Item::new(
            Row::choice(TRAY, words.tray, &OFF_ON, usize::from(prefs.tray))
                .help("The app and a running lighting effect keep going there until Quit."),
        ),
        needs_icon(Item::new(
            Row::choice(
                CLOSE_TRAY,
                words.close,
                &OFF_ON,
                usize::from(prefs.close_to_tray),
            )
            .help(words.close_help),
        )),
        needs_icon(Item::new(
            Row::choice(
                MIN_TRAY,
                words.min,
                &OFF_ON,
                usize::from(prefs.minimize_to_tray),
            )
            .help(words.min_help),
        )),
    ]);
    let desktop = Page::new(words.page, items);
    // The desktop page only where its options work.
    if model.os.desktop_page {
        vec![appearance, device, profiles, desktop]
    } else {
        vec![appearance, device, profiles]
    }
}

pub fn form(prefs: &Prefs, model: &Model) -> Form {
    Form::new("Settings", pages(prefs, model))
}

/// Opens at `page` (0 Appearance, 1 Device, 2 Profiles, 3 the desktop page).
pub fn form_at(prefs: &Prefs, model: &Model, page: usize) -> Form {
    let mut f = form(prefs, model);
    f.show_page(page);
    f
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::Sample;
    use mdshared_text::Bitmap;
    use mdshared_ui::anim::{Animator, Policy};
    use mdshared_ui::gfx::{Gfx, Painter, Rect};
    use mdshared_ui::theme::LIGHT;
    use std::time::Instant;

    #[test]
    fn both_pages_fit_the_sizes_the_window_allows() {
        use crate::os::Os;
        let mut cases = vec![Sample::Live.model(), Sample::Away.model()];
        // Every system's desktop page, with each help the sign-in row can have.
        for os in [Os::WINDOWS, Os::MACOS, Os::LINUX] {
            for autostart in [
                Autostart::Ours,
                Autostart::Disabled,
                Autostart::Other("/Applications/mdmix-0.7.0-linux-x86_64.AppImage".into()),
            ] {
                let mut m = Sample::Live.model();
                (m.os, m.autostart) = (os, autostart);
                cases.push(m);
            }
        }
        for model in &cases {
            let f = form(&Prefs::default(), model);
            let mut bmp = Bitmap::new(8, 8);
            let mut gfx = Gfx::new();
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            for size in [(760.0, 600.0), (1100.0, 720.0)] {
                let fit = f.fit(&mut p, Rect::new(0.0, 0.0, size.0, size.1));
                assert!(fit.problems().is_empty(), "{size:?}: {:?}", fit.problems());
            }
        }
    }

    /// The row and its help by the state of the entry: on only when it starts this copy and the system will run it.
    #[test]
    fn the_sign_in_row_says_what_the_entry_does() {
        let mut m = Sample::Live.model();
        m.os = crate::os::Os::WINDOWS;
        let mut seen = |state: Autostart| {
            m.autostart = state;
            let pages = pages(&Prefs::default(), &m);
            format!("{:?}", pages[3].items[0])
        };
        let (off, on) = (seen(Autostart::Off), seen(Autostart::Ours));
        assert!(off.contains(WINDOWS_WORDS.autostart_help), "{off}");
        assert_ne!(off, on);
        let other = seen(Autostart::Other("D:\\old\\g6-gui.exe".into()));
        assert!(
            other.contains(
                "Another copy starts at sign-in (g6-gui.exe). Turn on to start this one."
            ),
            "{other}"
        );
        assert!(seen(Autostart::Other(String::new())).contains("at sign-in. Turn on"));
        assert!(seen(Autostart::Disabled).contains("Task Manager"));
    }

    #[test]
    fn another_copy_is_named_by_its_file_or_its_bundle() {
        for (program, name) in [
            (
                "/home/u/Applications/mdmix-0.6.0.AppImage",
                "mdmix-0.6.0.AppImage",
            ),
            ("C:\\Apps\\g6-gui.exe", "g6-gui.exe"),
            ("/Old/mdmix.app/Contents/MacOS/mdmix", "mdmix.app"),
            ("g6-gui", "g6-gui"),
            ("", ""),
        ] {
            assert_eq!(program_name(program), name);
        }
    }

    #[test]
    fn a_choice_comes_back_with_its_id() {
        let mut m = Sample::Live.model();
        m.os = crate::os::Os::WINDOWS;
        let f = form(&Prefs::default(), &m);
        assert_eq!(
            f.page_names(),
            ["Appearance", "Device", "Profiles", "Windows"]
        );
        assert_eq!(f.page_of(READ), Some(1));
        assert_eq!(f.page_of(MUTE_SWITCH), Some(1));
        assert_eq!(f.page_of(PROFILE_SAVE), Some(2));
        assert_eq!(f.page_of(PROFILE_LOAD), Some(2));
        assert_eq!(f.page_of(AUTOSTART), Some(3));
        assert_eq!(f.page_of(TRAY), Some(3));
        for id in [CLOSE_TRAY, MIN_TRAY, START_MIN] {
            assert_eq!(f.page_of(id), Some(3));
        }
        // Windows offers the backdrop.
        assert_eq!(f.page_of(BACKDROP), Some(0));
        // macOS has its own page, in its words.
        m.os = crate::os::Os::MACOS;
        let f = form(&Prefs::default(), &m);
        assert_eq!(
            f.page_names(),
            ["Appearance", "Device", "Profiles", "macOS"]
        );
        for id in [AUTOSTART, START_MIN, TRAY, CLOSE_TRAY, MIN_TRAY] {
            assert_eq!(f.page_of(id), Some(3));
        }
        // Outside an app bundle (`app::run`) it has no opening at login.
        m.os.autostart = false;
        let bare = form(&Prefs::default(), &m);
        for id in [AUTOSTART, START_MIN] {
            assert_eq!(bare.page_of(id), None);
        }
        assert_eq!(bare.page_of(TRAY), Some(3));
        assert_eq!(f.page_of(BACKDROP), Some(0));
        // Linux has its page, start at sign-in included.
        m.os = crate::os::Os::LINUX;
        let f = form(&Prefs::default(), &m);
        assert_eq!(
            f.page_names(),
            ["Appearance", "Device", "Profiles", "Desktop"]
        );
        for id in [AUTOSTART, START_MIN, TRAY, CLOSE_TRAY, MIN_TRAY] {
            assert_eq!(f.page_of(id), Some(3));
        }
        // Without its desktop options the dialog has no page for them; Profiles stays.
        m.os = crate::os::Os::OTHER;
        let f = form(&Prefs::default(), &m);
        assert_eq!(f.page_names(), ["Appearance", "Device", "Profiles"]);
        assert_eq!(f.page_of(AUTOSTART), None);
        assert_eq!(f.page_of(MUTE_SWITCH), None, "no playback mute there");
        assert_eq!(f.page_of(THEME), Some(0));
    }

    /// Linux offers no window backdrop: the dialog has no row for it, whatever the settings file says, while
    /// Windows and macOS keep theirs. The Window corners stay everywhere.
    #[test]
    fn linux_offers_no_backdrop() {
        let mut m = Sample::Live.model();
        let prefs = Prefs {
            backdrop: Backdrop::Acrylic,
            ..Prefs::default()
        };
        for (os, offered) in [
            (crate::os::Os::LINUX, false),
            (crate::os::Os::WINDOWS, true),
            (crate::os::Os::MACOS, true),
        ] {
            m.os = os;
            let f = form(&prefs, &m);
            assert_eq!(f.page_of(BACKDROP).is_some(), offered, "{}", os.name);
            assert_eq!(f.page_of(CORNERS), Some(0), "{}", os.name);
        }
        // This build's own system: Linux never.
        if cfg!(target_os = "linux") {
            m.os = crate::os::Os::HERE;
            assert_eq!(form(&prefs, &m).page_of(BACKDROP), None);
        }
    }

    /// The dialog's Profiles page has the Profiles page's two buttons, in its words.
    #[test]
    fn the_profiles_page_has_save_and_load() {
        let f = form(&Prefs::default(), &Sample::Live.model());
        assert_eq!(f.page_names()[2], "Profiles");
        assert_eq!(f.page_of(PROFILE_SAVE), Some(2));
        assert_eq!(f.page_of(PROFILE_LOAD), Some(2));
    }

    /// The macOS page speaks of the menu bar, never of the tray or Windows.
    #[test]
    fn the_macos_page_speaks_of_the_menu_bar() {
        let w = &MACOS_WORDS;
        let all = [
            w.page,
            w.autostart,
            w.autostart_help,
            w.turned_off,
            w.another,
            w.start_min,
            w.start_min_help,
            w.tray,
            w.close,
            w.close_help,
            w.min,
            w.min_help,
            w.needs_icon,
        ]
        .join(" ");
        for bad in ["tray", "Windows", "notification", "taskbar", "sign-in"] {
            assert!(!all.contains(bad), "{bad:?} in the macOS words");
        }
    }

    /// The dialog in motion, drawn where nothing moves (a shot, a test), is the plain draw pixel for pixel: its
    /// switches and segments stand where their values are, and no hover fill is left half in.
    #[test]
    fn the_animated_dialog_at_rest_is_the_plain_draw() {
        let prefs = Prefs::default();
        let model = Sample::Busy.model();
        let size = (900.0, 700.0);
        let window = Rect::new(0.0, 0.0, size.0, size.1);
        let pixels = |animated: bool| {
            let mut bmp = Bitmap::new(size.0 as u32, size.1 as u32);
            let mut gfx = Gfx::new();
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            let mut f = form(&prefs, &model);
            if animated {
                let mut anim = Animator::new();
                anim.set_policy(Policy::Never);
                anim.begin_frame(Instant::now());
                f.draw_animated(&mut p, &LIGHT, window, false, &mut anim, "settings");
                assert!(anim.end_frame().is_none(), "at rest asks for no frame");
            } else {
                f.draw(&mut p, &LIGHT, window, false);
            }
            bmp.pixels
        };
        assert_eq!(pixels(false), pixels(true));
    }
}
