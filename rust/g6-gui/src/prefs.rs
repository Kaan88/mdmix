//! The app's own settings (theme, backdrop, corners, the page, the window's size and place), kept in the toolkit's settings
//! file layer. Nothing here is a device setting.

use std::path::PathBuf;

use g6_proto::effects::Effect;
use mdshared_app::backdrop::Backdrop;
use mdshared_app::settings;
use mdshared_ui::corners::Corners;
use mdshared_ui::theme::{DARK, LIGHT, Palette};

use crate::model::Page;

pub const APP: &str = "g6-gui";
const SECTION: &str = "g6-gui";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    pub const LABELS: [&'static str; 3] = ["System", "Light", "Dark"];

    pub fn index(self) -> usize {
        match self {
            Theme::System => 0,
            Theme::Light => 1,
            Theme::Dark => 2,
        }
    }

    pub fn from_index(i: usize) -> Theme {
        match i {
            1 => Theme::Light,
            2 => Theme::Dark,
            _ => Theme::System,
        }
    }

    pub fn from_name(s: &str) -> Option<Theme> {
        match s.trim().to_ascii_lowercase().as_str() {
            "system" => Some(Theme::System),
            "light" => Some(Theme::Light),
            "dark" => Some(Theme::Dark),
            _ => None,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Theme::System => "system",
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
    }

    /// The palette; `system_dark` is what the system says, used for `System`.
    pub fn palette(self, system_dark: bool) -> Palette {
        match self {
            Theme::Light => LIGHT,
            Theme::Dark => DARK,
            Theme::System if system_dark => DARK,
            Theme::System => LIGHT,
        }
    }
}

/// A lighting effect as the prefs keep it, enough to start the same one again: its kind and period, the colour the
/// window had when it started (`None`: none set, so the CLI's red is the effect's colour and the one put back), and
/// Music's colour source.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SavedEffect {
    pub effect: Effect,
    pub period: f64,
    pub colour: Option<[u8; 3]>,
    pub wheel: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    pub theme: Theme,
    pub backdrop: Backdrop,
    pub corners: Corners,
    pub page: Page,
    /// The window's inner size in logical px, when it was saved.
    pub size: Option<(u32, u32)>,
    /// The window's top-left corner on the desktop in physical px, when it was saved.
    pub pos: Option<(i32, i32)>,
    /// The window was maximized when it closed.
    pub maximized: bool,
    /// The notification-area icon is on: closing the window hides it there and the app (and a running lighting
    /// effect) keeps going until Quit.
    pub tray: bool,
    pub notifications: bool,
    /// With the icon on, closing the window hides it in the notification area (off: closing quits).
    pub close_to_tray: bool,
    /// With the icon on, minimizing the window hides it in the notification area instead of the taskbar.
    pub minimize_to_tray: bool,
    /// Started with Windows (`--tray`): stay in the notification area (off: open the window at sign-in).
    pub start_minimized: bool,
    pub check_updates: bool,
    /// This session could not read the existing file. Do not replace it with defaults.
    pub read_failed: bool,
    pub update_checked: u64,
    /// Playback is muted while the window switches the output (`crate::quiet`).
    pub mute_switch: bool,
    /// The lighting effect that was running (kind and period in seconds), started again when the app opens and
    /// finds the G6. A static colour or Off clears it; closing the window or unplugging the G6 does not.
    pub effect: Option<SavedEffect>,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            theme: Theme::System,
            // The mockup's default. Where the system shows no backdrop the toolkit falls back to the flat chrome.
            backdrop: Backdrop::Mica,
            corners: Corners::Round,
            page: Page::Playback,
            size: None,
            pos: None,
            maximized: false,
            tray: false,
            notifications: false,
            close_to_tray: true,
            minimize_to_tray: false,
            start_minimized: true,
            check_updates: true,
            read_failed: false,
            update_checked: 0,
            mute_switch: true,
            effect: None,
        }
    }
}

impl Prefs {
    /// Closing the window hides it in the notification area (true) rather than quitting: only with the icon there.
    pub fn close_hides(&self, icon: bool) -> bool {
        icon && self.close_to_tray
    }

    /// Minimizing the window hides it in the notification area: only with the icon there.
    pub fn minimize_hides(&self, icon: bool) -> bool {
        icon && self.minimize_to_tray
    }

    /// Whether a start with `--tray` (what "Start with Windows" runs; the Run value stays `"<exe>" --tray`) keeps
    /// the window hidden.
    pub fn starts_hidden(&self, tray_flag: bool) -> bool {
        tray_flag && self.start_minimized
    }

    pub fn parse(text: &str) -> Prefs {
        let mut p = Prefs::default();
        let (mut w, mut h) = (None, None);
        let (mut x, mut y) = (None, None);
        let (mut effect, mut period) = (None, None);
        let (mut colour, mut wheel) = (None, true);
        for (k, v) in settings::pairs(text) {
            let v = v.trim();
            match k {
                "theme" => p.theme = Theme::from_name(v).unwrap_or(p.theme),
                "backdrop" => p.backdrop = Backdrop::parse(v).unwrap_or(p.backdrop),
                "corners" => {
                    p.corners = v.parse().map_or(p.corners, Corners::from_setting);
                }
                "page" => p.page = Page::from_key(v).unwrap_or(p.page),
                "width" => w = v.parse().ok(),
                "height" => h = v.parse().ok(),
                "x" => x = v.parse().ok(),
                "y" => y = v.parse().ok(),
                "maximized" => p.maximized = v == "true",
                "tray" => p.tray = v == "true",
                "notifications" => p.notifications = v == "true",
                "close_to_tray" => p.close_to_tray = v != "false",
                "minimize_to_tray" => p.minimize_to_tray = v == "true",
                "start_minimized" => p.start_minimized = v != "false",
                "check_updates" => p.check_updates = v != "false",
                "update_checked" => p.update_checked = v.parse().unwrap_or(0),
                "mute_switch" => p.mute_switch = v != "false",
                "effect" => effect = Effect::from_name(v).ok(),
                "effect_period" => period = v.parse::<f64>().ok(),
                "effect_colour" => colour = Some(parse_hex(v)),
                "effect_wheel" => wheel = v != "false",
                _ => {}
            }
        }
        // The CLI refuses a period that isn't a finite number above 0; a file that says otherwise starts nothing.
        // A colour that is there but unreadable starts nothing: it would be the wrong colour put back at the end.
        if let (Some(effect), Some(period)) = (effect, period)
            && valid_period(period)
            && colour.is_none_or(|c: Option<[u8; 3]>| c.is_some())
        {
            p.effect = Some(SavedEffect {
                effect,
                period,
                colour: colour.flatten(),
                wheel,
            });
        }
        if let (Some(x), Some(y)) = (x, y) {
            p.pos =
                Some((x, y)).filter(|&(x, y): &(i32, i32)| x.abs() <= 65536 && y.abs() <= 65536);
        }
        if let (Some(w), Some(h)) = (w, h) {
            p.size = Some((w, h))
                .filter(|&(w, h)| (MIN.0..=16384).contains(&w) && (MIN.1..=16384).contains(&h));
        }
        p
    }

    pub fn to_text(&self) -> String {
        let mut w = settings::Writer::new(SECTION);
        w.line("theme", self.theme.key());
        w.line("backdrop", self.backdrop.key());
        w.line("corners", &self.corners.to_setting().to_string());
        w.line("page", self.page.key());
        if let Some((width, height)) = self.size {
            w.line("width", &width.to_string());
            w.line("height", &height.to_string());
        }
        if let Some((x, y)) = self.pos {
            w.line("x", &x.to_string());
            w.line("y", &y.to_string());
        }
        if self.maximized {
            w.line("maximized", "true");
        }
        if self.tray {
            w.line("tray", "true");
        }
        if self.notifications {
            w.line("notifications", "true");
        }
        if !self.close_to_tray {
            w.line("close_to_tray", "false");
        }
        if self.minimize_to_tray {
            w.line("minimize_to_tray", "true");
        }
        if !self.start_minimized {
            w.line("start_minimized", "false");
        }
        if !self.check_updates {
            w.line("check_updates", "false");
        }
        if self.update_checked != 0 {
            w.line("update_checked", &self.update_checked.to_string());
        }
        if !self.mute_switch {
            w.line("mute_switch", "false");
        }
        if let Some(e) = self.effect {
            w.line("effect", e.effect.name());
            w.line("effect_period", &e.period.to_string());
            if let Some(c) = e.colour {
                w.line("effect_colour", &crate::intent::hex_of(c));
            }
            w.line("effect_wheel", if e.wheel { "true" } else { "false" });
        }
        w.finish()
    }

    /// Where the window opens: the saved place, if a monitor still shows enough of its caption to grab it.
    /// `monitors` are (x, y, width, height) in physical px.
    pub fn place_on(&self, monitors: &[(i32, i32, u32, u32)]) -> Option<(i32, i32)> {
        self.pos.filter(|&p| on_screen(p, monitors))
    }

    /// The settings file. None in tests, so no test reads or writes the real one (nor the cache next to it).
    pub fn path() -> Option<PathBuf> {
        if cfg!(test) {
            return None;
        }
        settings::default_settings_path(APP)
    }

    /// The saved settings; defaults for a first start or a read failure.
    pub fn load() -> Prefs {
        Self::path()
            .as_deref()
            .map_or_else(Self::default, Self::load_at)
    }

    fn load_at(path: &std::path::Path) -> Self {
        match settings::read_patiently(path) {
            Ok(Some(text)) => Self::parse(&text),
            Ok(None) => Self::default(),
            Err(error) => {
                crate::log::report(&format!("settings not read: {error}"));
                Self {
                    check_updates: false,
                    read_failed: true,
                    ..Self::default()
                }
            }
        }
    }

    pub fn automatic_updates(&self) -> bool {
        self.check_updates && !self.read_failed
    }

    pub fn save(&self) {
        if let Some(path) = Prefs::path() {
            self.save_at(&path);
        }
    }

    fn save_at(&self, path: &std::path::Path) {
        if !self.read_failed
            && let Err(e) = settings::write_atomic(path, &self.to_text())
        {
            eprintln!("g6-gui: settings not saved: {e}");
        }
    }
}

/// `#rrggbb` (the form the window shows), or `None`.
fn parse_hex(v: &str) -> Option<[u8; 3]> {
    let h = v.strip_prefix('#')?;
    // Every character a hex digit: `from_str_radix` alone takes a sign.
    if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(h, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

/// What the CLI accepts for `--lighting-effect-period`: finite and above 0 (its 0 means the default, which a
/// saved period never is).
pub fn valid_period(s: f64) -> bool {
    s.is_finite() && s > 0.0
}

/// The smallest window, in logical px: the sidebar and a page narrow enough to be read.
pub const MIN: (u32, u32) = (760, 600);

/// Whether a window whose top-left is at `pos` has a grabbable piece of its caption (100 by 24 px from its corner,
/// after the left 40) on one of `monitors`.
fn on_screen(pos: (i32, i32), monitors: &[(i32, i32, u32, u32)]) -> bool {
    let (x, y) = (i64::from(pos.0) + 40, i64::from(pos.1));
    monitors.iter().any(|&(mx, my, mw, mh)| {
        let (mx, my) = (i64::from(mx), i64::from(my));
        x >= mx && x + 100 <= mx + i64::from(mw) && y >= my && y + 24 <= my + i64::from(mh)
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_tray_options_default_to_todays_behaviour_and_round_trip() {
        let d = super::Prefs::default();
        assert!(d.close_to_tray && !d.minimize_to_tray && d.start_minimized);
        assert!(d.close_hides(true) && !d.close_hides(false));
        assert!(!d.minimize_hides(true));
        assert!(d.starts_hidden(true) && !d.starts_hidden(false));
        let p = super::Prefs {
            close_to_tray: false,
            minimize_to_tray: true,
            start_minimized: false,
            ..super::Prefs::default()
        };
        assert!(!p.close_hides(true));
        assert!(p.minimize_hides(true) && !p.minimize_hides(false));
        assert!(!p.starts_hidden(true));
        let back = super::Prefs::parse(&p.to_text());
        assert_eq!(
            (
                back.close_to_tray,
                back.minimize_to_tray,
                back.start_minimized
            ),
            (false, true, false)
        );
        let back = super::Prefs::parse(&d.to_text());
        assert_eq!(
            (
                back.close_to_tray,
                back.minimize_to_tray,
                back.start_minimized
            ),
            (true, false, true)
        );
    }

    use super::*;

    #[test]
    fn desktop_notifications_require_an_explicit_true() {
        assert!(!Prefs::parse("").notifications);
        assert!(!Prefs::parse("[g6-gui]\nnotifications=unknown\n").notifications);
        let prefs = Prefs {
            notifications: true,
            ..Prefs::default()
        };
        assert!(Prefs::parse(&prefs.to_text()).notifications);
    }

    #[test]
    fn a_saved_backdrop_off_beats_the_default() {
        assert_eq!(Prefs::default().backdrop, Backdrop::Mica);
        assert_eq!(
            Prefs::parse(
                "[g6-gui]
backdrop=off
"
            )
            .backdrop,
            Backdrop::Off
        );
    }

    #[test]
    fn settings_round_trip() {
        let p = Prefs {
            theme: Theme::Dark,
            backdrop: Backdrop::Acrylic,
            corners: Corners::Small,
            page: Page::Mixer,
            size: Some((1000, 700)),
            pos: Some((-1200, 40)),
            maximized: true,
            tray: true,
            notifications: true,
            close_to_tray: false,
            minimize_to_tray: true,
            start_minimized: false,
            check_updates: false,
            read_failed: false,
            update_checked: 123,
            mute_switch: false,
            effect: Some(SavedEffect {
                effect: Effect::Pulsate,
                period: 1.5,
                colour: Some([12, 34, 56]),
                wheel: false,
            }),
        };
        assert_eq!(Prefs::parse(&p.to_text()), p);
    }

    #[test]
    fn an_unreadable_settings_file_disables_automatic_checks_and_saves_for_the_run() {
        let dir = std::env::temp_dir().join(format!("mdmix-prefs-read-{}", std::process::id()));
        let path = dir.join("settings.ini");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(Prefs::load_at(&path), Prefs::default());
        std::fs::create_dir(&path).unwrap();
        let mut prefs = Prefs::load_at(&path);
        assert!(prefs.read_failed);
        assert!(!prefs.check_updates);
        prefs.check_updates = true;
        assert!(!prefs.automatic_updates());
        prefs.save_at(&path);
        assert!(path.is_dir());
        // Even when the original becomes accessible again, this session loaded defaults.
        std::fs::remove_dir(&path).unwrap();
        let original = "[g6-gui]\ntheme=dark\n";
        std::fs::write(&path, original).unwrap();
        prefs.save_at(&path);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    /// A file from before the option, or one it can't be read from, mutes while switching: that is the default.
    #[test]
    fn muting_while_switching_is_on_unless_turned_off() {
        let got = |line: &str| Prefs::parse(&format!("[g6-gui]\n{line}\n")).mute_switch;
        assert!(got("") && got("mute_switch=true") && got("mute_switch=maybe"));
        assert!(!got("mute_switch=false"));
        assert!(!Prefs::default().to_text().contains("mute_switch"));
    }

    #[test]
    fn a_saved_effect_needs_a_kind_and_a_period_the_cli_would_take() {
        let got = |e: &str| Prefs::parse(&format!("[g6-gui]\n{e}\n")).effect;
        let saved = |effect, period, colour, wheel| {
            Some(SavedEffect {
                effect,
                period,
                colour,
                wheel,
            })
        };
        assert_eq!(
            got("effect=pulsate\neffect_period=0.5"),
            saved(Effect::Pulsate, 0.5, None, true)
        );
        assert_eq!(
            got("effect=music\neffect_period=12\neffect_colour=#0a0b0c\neffect_wheel=false"),
            saved(Effect::Music, 12.0, Some([10, 11, 12]), false)
        );
        // The same effect with a colour that can't be read starts nothing.
        for bad in [
            "0a0b0c",
            "#0a0b",
            "#gg0000",
            "#0a0b0c0d",
            "#é0000",
            "#+a0000",
            "#-a0000",
        ] {
            let text = format!("effect=music\neffect_period=12\neffect_colour={bad}");
            assert_eq!(got(&text), None, "{bad}");
        }
        for bad in [
            "effect=pulsate",
            "effect_period=2",
            "effect=strobe\neffect_period=2",
            "effect=cycle\neffect_period=0",
            "effect=cycle\neffect_period=-1",
            "effect=cycle\neffect_period=nan",
            "effect=cycle\neffect_period=inf",
            "effect=cycle\neffect_period=x",
        ] {
            assert_eq!(got(bad), None, "{bad}");
        }
        assert!(!Prefs::default().to_text().contains("effect"));
    }

    #[test]
    fn nonsense_falls_back_to_the_defaults() {
        let p = Prefs::parse(
            "[g6-gui]\ntheme=blue\nbackdrop=glass\npage=zzz\nwidth=3\nheight=3\ncorners=x\n",
        );
        assert_eq!(p, Prefs::default());
        assert_eq!(Prefs::parse(""), Prefs::default());
    }

    #[test]
    fn a_place_is_kept_only_where_a_monitor_shows_its_caption() {
        let mons = [(0, 0, 1920, 1080), (-1280, 100, 1280, 1024)];
        assert!(on_screen((100, 100), &mons));
        assert!(on_screen((-1200, 200), &mons));
        // A monitor that was unplugged.
        assert!(!on_screen((2500, 100), &mons));
        // Only the very edge of the caption showing is not enough to grab it.
        assert!(!on_screen((1900, 100), &mons));
        assert!(!on_screen((100, -100), &mons));
    }

    #[test]
    fn system_theme_follows_the_system() {
        assert!(Theme::System.palette(true).dark);
        assert!(!Theme::System.palette(false).dark);
        assert!(Theme::Dark.palette(false).dark);
        assert!(!Theme::Light.palette(true).dark);
    }
}
