//! The Settings dialog: the toolkit's paged form with Appearance, Device, Profiles (save and load every sound setting,
//! as the Profiles page does) and the system's desktop page: "Windows" (Start with Windows, the notification-area
//! icon), "macOS" (the menu-bar item) or "Desktop" (Linux).

use mdshared_app::backdrop::Backdrop;
use mdshared_ui::corners::{self, Corners};
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::settings::pages::{Form, Item, Page};
use mdshared_ui::settings::{Row, Value};
use mdshared_ui::theme::Palette;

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
pub const NOTIFICATIONS: u32 = 25;

const OFF_ON: [&str; 2] = ["Off", "On"];

pub(crate) fn access_disabled_reason(item: &Item, page: &str) -> Option<&'static str> {
    if !item.is_disabled() {
        return None;
    }
    match item.row() {
        Row::Toggle {
            id: crate::update::view::CHECK_UPDATES,
            ..
        } => Some(crate::update::view::CHECKS_UNAVAILABLE),
        Row::Text { id, .. } => FACTS
            .iter()
            .chain([&VERSION_FACT])
            .find(|fact| fact.0 == *id)
            .map(|fact| fact.2),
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

/// The Device page's facts, read-only: the id, the label and the help line under it.
const VERSION_FACT: (u32, &str, &str) = (
    crate::update::view::VERSION_ROW,
    "Version",
    "The installed version of mdmix.",
);
const FACTS: [(u32, &str, &str); 3] = [
    (FIRMWARE, "Firmware", "Read from the G6."),
    (
        CONNECTION,
        "Connection",
        "Looked up when the window opens and on Read again.",
    ),
    (
        TRANSPORT,
        "Transport",
        "USB Audio Control comes with the volume reads.",
    ),
];

/// A fact's row. The toolkit's paged form has no read-only row at this pin (its inline form has `show_as_value`), so
/// the row is a disabled text row, which gives it its place, no focus and no pointer, and [`paint_facts`] draws
/// it over, plainly. A toolkit `Item::value` is the right fix: then this goes.
pub(crate) fn fact(id: u32, value: String) -> Item {
    let (_, label, help) = FACTS
        .iter()
        .chain([&VERSION_FACT])
        .find(|f| f.0 == id)
        .expect("a fact");
    Item::new(Row::text(id, *label, value)).disabled(*help)
}

/// Paints the Device page's facts as plain information over what the form drew: the label in the text's ink, the
/// value right-aligned in the same, the help line muted, with no field and nothing faint. Call it right after the
/// form's own draw, inside the same picture. The numbers are the toolkit's page row (`BESIDE_H`, `UNDER_H`,
/// `LABEL_SIZE`, ...): a row of 40 px has its label at +13.5 and its help at +29.5, a taller one (the help did not fit
/// beside the label) 16 and 36; the value is centred on the control the form laid out.
pub fn paint_facts(p: &mut Painter, pal: &Palette, form: &Form) {
    let details = form.control_rect(crate::update::view::DETAILS_ROW);
    if details.w > 0.0 && details.h > 0.0 {
        p.fill(details.inset(-1.0), pal.popup);
    }
    for (id, label, help) in FACTS.into_iter().chain([VERSION_FACT]) {
        let row = form.row_rect(id);
        let Some(Value::Text(value)) = form.value(id) else {
            continue;
        };
        let ctrl = form.control_rect(id);
        // A row too low for its two lines, or with no room, is left as the form drew it.
        if row.w <= 0.0 || row.h < FACT_MIN_H || ctrl.w <= 0.0 {
            continue;
        }
        let left = row.x + FACT_PAD;
        let right = ctrl.right();
        let span = (right - left).max(0.0);
        let (label_cy, help_cy) = fact_lines(row.y, row.h);
        // Over the row's label, field and help, but not the line under it, nor the dialog's border at the right.
        let line = p.px().max(1.0);
        let old = p.clip(row);
        p.fill(
            Rect::new(row.x, row.y, (right - row.x).max(0.0), row.h - line),
            pal.popup,
        );
        // The label keeps its whole width and 12 px more; the value gets what is left, cut with "…".
        let label_w = (p.measure(Face::Ui, FACT_LABEL, label) + 12.0).ceil();
        let value = fit(p, &value, (span - label_w).max(0.0));
        let w = (p.measure(Face::Ui, FACT_SIZE, &value).ceil() + 1.0).min(span);
        p.text(Face::Ui, FACT_LABEL, left, label_cy, label, pal.text, span);
        p.text(Face::Ui, FACT_HELP, left, help_cy, help, pal.muted, span);
        p.text(
            Face::Ui,
            FACT_SIZE,
            right - w,
            ctrl.cy(),
            &value,
            pal.text,
            w,
        );
        p.restore(old);
    }
}

/// Where a fact's label and help line are, by the row's top and height: the toolkit's 40 px row (help beside the label)
/// or its taller one (help under it).
fn fact_lines(y: f32, h: f32) -> (f32, f32) {
    if h > FACT_BESIDE_H + 1.0 {
        (y + 16.0, y + 36.0)
    } else {
        (y + 13.5, y + 29.5)
    }
}

/// `text` as it is when it fits `room`, else its start and "…".
fn fit(p: &mut Painter, text: &str, room: f32) -> String {
    if p.measure(Face::Ui, FACT_SIZE, text).ceil() + 1.0 <= room {
        return text.to_string();
    }
    let mut cut: Vec<char> = text.chars().collect();
    while !cut.is_empty() {
        cut.pop();
        let s: String = cut.iter().collect::<String>().trim_end().to_string() + "…";
        if p.measure(Face::Ui, FACT_SIZE, &s).ceil() + 1.0 <= room {
            return s;
        }
    }
    String::new()
}

// The toolkit's page row, as drawn: the text starts this far inside the page, in these sizes.
const FACT_PAD: f32 = 24.0;
const FACT_LABEL: f32 = 13.5;
const FACT_SIZE: f32 = 13.0;
const FACT_HELP: f32 = 11.5;
const FACT_BESIDE_H: f32 = 40.0;
/// Lower than this, a row has no room for its label and help.
const FACT_MIN_H: f32 = 36.0;

pub fn pages(prefs: &Prefs, model: &Model, last_update: &str) -> Vec<Page> {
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
        fact(
            FIRMWARE,
            model.status.firmware.clone().unwrap_or_else(|| DASH.into()),
        ),
        fact(CONNECTION, connection),
        fact(TRANSPORT, "HID, interface 4".into()),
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
    if model.os.notifications {
        items.push(Item::new(
            Row::choice(NOTIFICATIONS, "Desktop notifications", &OFF_ON, usize::from(prefs.notifications))
                .help("Show G6 output and connection changes and lighting errors while the window is in the tray or minimized."),
        ));
    }
    let desktop = Page::new(words.page, items);
    // The desktop page only where its options work.
    let mut pages = vec![appearance, device, profiles];
    if model.os.desktop_page {
        pages.push(desktop);
    }
    pages.push(crate::update::view::settings(prefs, last_update));
    pages
}

#[cfg(test)]
pub fn form(prefs: &Prefs, model: &Model) -> Form {
    Form::new("Settings", pages(prefs, model, crate::update::UNCHECKED))
}

/// Opens at `page` (0 Appearance, 1 Device, 2 Profiles, 3 the desktop page).
pub fn form_at(prefs: &Prefs, model: &Model, page: usize, last_update: &str) -> Form {
    let mut f = Form::new("Settings", pages(prefs, model, last_update));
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
        let prefs = Prefs::default();
        let mut forms: Vec<_> = cases.iter().map(|model| form(&prefs, model)).collect();
        for (reason, button) in [
            (crate::update::DRAIN_TIMEOUT, "Update"),
            (crate::update::SETUP_REQUIRED, "Download"),
        ] {
            forms.push(Form::new(
                "Settings",
                vec![crate::update::view::settings_with_update(
                    &prefs,
                    "mdmix 0.8.0 is available.",
                    Some((reason, button)),
                )],
            ));
        }
        for f in forms {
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
            let pages = pages(&Prefs::default(), &m, crate::update::UNCHECKED);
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
            ["Appearance", "Device", "Profiles", "Windows", "Updates"]
        );
        assert_eq!(f.page_of(READ), Some(1));
        assert_eq!(f.page_of(MUTE_SWITCH), Some(1));
        assert_eq!(f.page_of(PROFILE_SAVE), Some(2));
        assert_eq!(f.page_of(PROFILE_LOAD), Some(2));
        assert_eq!(f.page_of(AUTOSTART), Some(3));
        assert_eq!(f.page_of(TRAY), Some(3));
        for id in [CLOSE_TRAY, MIN_TRAY, START_MIN, NOTIFICATIONS] {
            assert_eq!(f.page_of(id), Some(3));
        }
        // Windows offers the backdrop.
        assert_eq!(f.page_of(BACKDROP), Some(0));
        // macOS has its own page, in its words.
        m.os = crate::os::Os::MACOS;
        let f = form(&Prefs::default(), &m);
        assert_eq!(
            f.page_names(),
            ["Appearance", "Device", "Profiles", "macOS", "Updates"]
        );
        assert_eq!(f.page_of(NOTIFICATIONS), None);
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
            ["Appearance", "Device", "Profiles", "Desktop", "Updates"]
        );
        for id in [
            AUTOSTART,
            START_MIN,
            TRAY,
            CLOSE_TRAY,
            MIN_TRAY,
            NOTIFICATIONS,
        ] {
            assert_eq!(f.page_of(id), Some(3));
        }
        // Without its desktop options the dialog has no page for them; Profiles stays.
        m.os = crate::os::Os::OTHER;
        let f = form(&Prefs::default(), &m);
        assert_eq!(
            f.page_names(),
            ["Appearance", "Device", "Profiles", "Updates"]
        );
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

    /// The picture of the Device page at 900x700 with the facts painted or not, and the form that drew it.
    fn device_page(pal: Palette, model: &Model, facts: bool) -> (Bitmap, Form) {
        let size = (900.0, 700.0);
        let mut bmp = Bitmap::new(size.0 as u32, size.1 as u32);
        let mut gfx = Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let mut f = form_at(&Prefs::default(), model, 1, crate::update::UNCHECKED);
        f.draw(&mut p, &pal, Rect::new(0.0, 0.0, size.0, size.1), false);
        if facts {
            paint_facts(&mut p, &pal, &f);
        }
        (bmp, f)
    }

    /// A pixel as `[r, g, b]`.
    fn rgb_at(bmp: &Bitmap, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * bmp.width + x) * 4) as usize;
        // 8-bit BGRA.
        [bmp.pixels[i + 2], bmp.pixels[i + 1], bmp.pixels[i]]
    }

    /// The sum of the channel differences between two colours.
    fn dist(a: [u8; 3], b: [u8; 3]) -> f32 {
        (0..3)
            .map(|k| (i32::from(a[k]) - i32::from(b[k])).abs())
            .sum::<i32>() as f32
    }

    /// How much of `ink`'s contrast against `bg` the strongest pixel of `rect` reaches: 1.0 where a stroke is
    /// fully covered, less for thin antialiased ones, 0 for an empty rectangle. It does not need a pure-ink pixel,
    /// so it holds for any font, and a faint or missing text stays far below.
    fn strongest(bmp: &Bitmap, rect: Rect, bg: [u8; 3], ink: [u8; 3]) -> f32 {
        let full = dist(ink, bg).max(1.0);
        let mut best = 0.0_f32;
        for y in rect.y.max(0.0) as u32..rect.bottom() as u32 {
            for x in rect.x.max(0.0) as u32..rect.right() as u32 {
                best = best.max(dist(rgb_at(bmp, x, y), bg) / full);
            }
        }
        best
    }

    /// The least `strongest` of a drawn text: readable, not the faint ink of a disabled row.
    const DRAWN: f32 = 0.75;

    /// Firmware, Connection and Transport read as information, not as disabled fields: no field box, the label,
    /// the value and the help in readable inks (each apart), the dialog's border left alone, and the form still
    /// gives them no focus.
    #[test]
    fn the_device_facts_are_plain_text_and_not_stops() {
        for pal in [LIGHT, mdshared_ui::theme::DARK] {
            let model = Sample::Busy.model();
            let (bmp, mut f) = device_page(pal, &model, true);
            let (before, _) = device_page(pal, &model, false);
            for (id, label, _) in FACTS {
                assert!(f.row_rect(id).w > 0.0, "{id}");
                assert!(!f.focus_row(id), "{id} takes no focus");
                let (row, c) = (f.row_rect(id), f.control_rect(id));
                // Where the field's box was: its corners and its edge show the page, not a frame.
                for (x, y) in [
                    (c.x + 1.0, c.y + 1.0),
                    (c.x + 1.0, c.bottom() - 2.0),
                    (c.right() - 2.0, c.y + c.h / 2.0),
                ] {
                    assert_eq!(rgb_at(&bmp, x as u32, y as u32), pal.popup, "row {id}");
                }
                // The label (left of the field), the value (right) and the help (muted, under the label).
                let (left, lines) = (row.x + FACT_PAD, fact_lines(row.y, row.h));
                let label_box = Rect::new(left, lines.0 - 8.0, 60.0, 16.0);
                let value_box = Rect::new(c.right() - 60.0, c.cy() - 8.0, 60.0, 16.0);
                let help_box = Rect::new(left, lines.1 - 6.0, 60.0, 12.0);
                for (what, r, ink) in [
                    ("label", label_box, pal.text),
                    ("value", value_box, pal.text),
                    ("help", help_box, pal.muted),
                ] {
                    let got = strongest(&bmp, r, pal.popup, ink);
                    assert!(got >= DRAWN, "{label}: {what} ink reaches {got}");
                }
                // The label and the help are where the toolkit drew its own (the first picture, before the facts
                // were painted over it): the same rows of ink, whatever the font. The label was faint there.
                let split = row.y as u32 + if row.h > 41.0 { 26 } else { 21 };
                let extent = |img: &Bitmap, ink: [u8; 3], rows: std::ops::Range<u32>| {
                    let ys: Vec<u32> = rows
                        .filter(|y| {
                            (left as u32..left as u32 + 40).any(|x| {
                                dist(rgb_at(img, x, *y), pal.popup) >= 0.3 * dist(ink, pal.popup)
                            })
                        })
                        .collect();
                    assert!(!ys.is_empty(), "{label}: no ink in its rows");
                    (ys[0], ys[ys.len() - 1])
                };
                let last = row.bottom() as u32 - 1;
                for (what, now, was) in [
                    (
                        "label",
                        extent(&bmp, pal.text, row.y as u32..split),
                        extent(&before, pal.faint, row.y as u32..split),
                    ),
                    (
                        "help",
                        extent(&bmp, pal.muted, split..last),
                        extent(&before, pal.muted, split..last),
                    ),
                ] {
                    assert!(
                        now.0.abs_diff(was.0) <= 1 && now.1.abs_diff(was.1) <= 1,
                        "{label}: {what} ink rows {now:?}, the toolkit's {was:?}, in a {} px row",
                        row.h
                    );
                }
                // Nothing of the dialog right of the control (its border) is touched.
                for y in row.y as u32..row.bottom() as u32 {
                    for x in c.right() as u32..row.right() as u32 + 4 {
                        assert_eq!(
                            rgb_at(&bmp, x, y),
                            rgb_at(&before, x, y),
                            "{label} at {x},{y}"
                        );
                    }
                }
            }
        }
    }

    /// A long Connection value is cut and never takes the label's room.
    #[test]
    fn a_long_connection_keeps_its_label() {
        let mut model = Sample::Away.model();
        model.conn =
            Conn::Away("No G6 could be found. Is it connected to this computer? ".repeat(3));
        let (bmp, f) = device_page(LIGHT, &model, true);
        let (row, c) = (f.row_rect(CONNECTION), f.control_rect(CONNECTION));
        let (mut bmp2, mut gfx) = (Bitmap::new(8, 8), Gfx::new());
        let mut p = Painter::new(&mut bmp2, &mut gfx, 1.0);
        // The label is drawn whole, and the 12 px after it are empty: the value was cut to leave them.
        let lw = p.measure(Face::Ui, FACT_LABEL, "Connection").ceil();
        let cy = fact_lines(row.y, row.h).0;
        let (left, band) = (row.x + FACT_PAD, Rect::new(0.0, cy - 8.0, 0.0, 16.0));
        let label = Rect::new(left, band.y, lw, band.h);
        let got = strongest(&bmp, label, LIGHT.popup, LIGHT.text);
        assert!(got >= DRAWN, "the label is drawn (reaches {got})");
        let gap = Rect::new(left + lw + 1.0, band.y, 10.0, band.h);
        assert_eq!(
            strongest(&bmp, gap, LIGHT.popup, LIGHT.text),
            0.0,
            "the label keeps its room"
        );
        assert!(c.right() > gap.right());
        let shown = fit(&mut p, "Not connected: ".repeat(30).as_str(), 200.0);
        assert!(shown.ends_with('…') && p.measure(Face::Ui, FACT_SIZE, &shown) <= 200.0);
    }

    /// The taller row the toolkit makes when the help does not fit beside the label has its lines lower.
    #[test]
    fn the_facts_follow_the_row_height() {
        assert_eq!(fact_lines(100.0, 40.0), (113.5, 129.5));
        assert_eq!(fact_lines(100.0, 45.0), (116.0, 136.0));
    }
}
