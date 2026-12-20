//! The Settings dialog: the toolkit's paged form with Appearance, Device, Profiles (save and load every sound setting,
//! as the Profiles page does) and the system's desktop page: "Windows" (Start with Windows, the notification-area
//! icon), "macOS" (the menu-bar item) or "Desktop" (Linux).

use mdshared_app::backdrop::Backdrop;
use mdshared_ui::corners::{self, Corners};
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::settings::pages::{Form, Item, Page};
use mdshared_ui::settings::{Row, Value};
use mdshared_ui::theme::Palette;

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

/// The desktop page's words, in the system's own.
struct DesktopWords {
    page: &'static str,
    autostart: &'static str,
    autostart_help: &'static str,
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
    autostart_help: "Opens the app at login, with the window hidden in the menu bar.",
    start_min: "Start hidden",
    start_min_help: "Started in the background, stay in the menu bar instead of opening the window.",
    tray: "Show in menu bar",
    close: "Close to menu bar",
    close_help: "Closing the window hides it there; off, closing quits.",
    min: "Minimise to menu bar",
    min_help: "Minimising hides the window there instead of the Dock.",
    needs_icon: "Needs the menu-bar item.",
};

/// The file name of the program a start-at-sign-in entry runs (its command: the program quoted, then arguments), so
/// the help stays short; the whole command when it has none.
fn stale_program(cmd: &str) -> &str {
    let program = match cmd.strip_prefix('"').and_then(|r| r.split_once('"')) {
        Some((p, _)) => p,
        None => cmd.split_whitespace().next().unwrap_or(cmd),
    };
    program
        .rsplit(['/', '\\'])
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or(cmd)
}

/// The Device page's facts, read-only: the id, the label and the help line under it.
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
fn fact(id: u32, value: String) -> Item {
    let (_, label, help) = FACTS.iter().find(|f| f.0 == id).expect("a fact");
    Item::new(Row::text(id, *label, value)).disabled(*help)
}

/// Paints the Device page's facts as plain information over what the form drew: the label in the text's ink, the
/// value right-aligned in the same, the help line muted, with no field and nothing faint. Call it right after the
/// form's own draw, inside the same picture. The numbers are the toolkit's page row (`BESIDE_H`, `UNDER_H`,
/// `LABEL_SIZE`, ...): a row of 40 px has its label at +13.5 and its help at +29.5, a taller one (the help did not fit
/// beside the label) 16 and 36; the value is centred on the control the form laid out.
pub fn paint_facts(p: &mut Painter, pal: &Palette, form: &Form) {
    for (id, label, help) in FACTS {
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
    use g6_osaudio::desktop::Autostart;
    // The tests read no entry of this machine's.
    let autostart = if cfg!(test) {
        Autostart::Off
    } else {
        crate::program_path()
            .map(|exe| g6_osaudio::desktop::autostart_state(&exe))
            .unwrap_or(Autostart::Off)
    };
    let words = if model.os.menu_bar {
        &MACOS_WORDS
    } else if model.os.name == crate::os::Os::LINUX.name {
        &LINUX_WORDS
    } else {
        &WINDOWS_WORDS
    };
    let autostart_help = match &autostart {
        Autostart::Stale(cmd) => format!(
            "Another copy starts at sign-in ({}). Turn on to start this one.",
            stale_program(cmd)
        ),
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
    // Left out where starting at sign-in can't be set yet (macOS: until the toolkit's login-item module), and with it
    // starting hidden, which only such a start does.
    if model.os.autostart {
        items.push(Item::new(
            Row::choice(
                AUTOSTART,
                words.autostart,
                &OFF_ON,
                usize::from(autostart == Autostart::Ours),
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
        for sample in [Sample::Live, Sample::Away] {
            let f = form(&Prefs::default(), &sample.model());
            let mut bmp = Bitmap::new(8, 8);
            let mut gfx = Gfx::new();
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            for size in [(760.0, 600.0), (1100.0, 720.0)] {
                let fit = f.fit(&mut p, Rect::new(0.0, 0.0, size.0, size.1));
                assert!(fit.problems().is_empty(), "{size:?}: {:?}", fit.problems());
            }
        }
    }

    #[test]
    fn a_stale_entry_names_its_program_only() {
        assert_eq!(
            stale_program("\"/home/u/Applications/mdmix-0.6.0.AppImage\" --tray"),
            "mdmix-0.6.0.AppImage"
        );
        assert_eq!(
            stale_program("\"C:\\Apps\\g6-gui.exe\" --tray"),
            "g6-gui.exe"
        );
        assert_eq!(stale_program("g6-gui --tray"), "g6-gui");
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
        // macOS has its own page, in its words, without opening at login until that can be set.
        m.os = crate::os::Os::MACOS;
        let f = form(&Prefs::default(), &m);
        assert_eq!(
            f.page_names(),
            ["Appearance", "Device", "Profiles", "macOS"]
        );
        for id in [AUTOSTART, START_MIN] {
            assert_eq!(f.page_of(id), None);
        }
        for id in [TRAY, CLOSE_TRAY, MIN_TRAY] {
            assert_eq!(f.page_of(id), Some(3));
        }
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
        let mut f = form_at(&Prefs::default(), model, 1);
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

    /// How many pixels of `rect` are within a few steps of `ink`.
    fn ink_in(bmp: &Bitmap, rect: Rect, ink: [u8; 3]) -> usize {
        let mut n = 0;
        for y in rect.y.max(0.0) as u32..rect.bottom() as u32 {
            for x in rect.x.max(0.0) as u32..rect.right() as u32 {
                let px = rgb_at(bmp, x, y);
                if (0..3).all(|k| (i32::from(px[k]) - i32::from(ink[k])).abs() < 20) {
                    n += 1;
                }
            }
        }
        n
    }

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
                assert!(ink_in(&bmp, label_box, pal.text) > 8, "{label}: label ink");
                assert!(ink_in(&bmp, value_box, pal.text) > 8, "{label}: value ink");
                assert!(ink_in(&bmp, help_box, pal.muted) > 8, "{label}: help ink");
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
        assert!(ink_in(&bmp, label, LIGHT.text) > 12, "the label is drawn");
        let gap = Rect::new(left + lw + 1.0, band.y, 10.0, band.h);
        assert_eq!(ink_in(&bmp, gap, LIGHT.text), 0, "the label keeps its room");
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
