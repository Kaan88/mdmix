//! The command line: open the window, or render shots without one.

use std::path::PathBuf;

use mdshared_app::backdrop::Backdrop;

use crate::intent::Setting;
use crate::model::Page;
use crate::prefs::Theme;
use crate::sample::Sample;

pub const USAGE: &str = "\
g6-gui: the Sound BlasterX G6 control panel (steps G2 to G4: reads the device and writes the HID settings the g6 CLI writes)

USAGE
  g6-gui [--page <page>] [--tray]
      Open the window. --page picks the page to start on (sbx, eq, playback, mixer, mic, lighting, chain, profiles).
      --tray starts in the notification area with the window hidden (what \"Start with Windows\" runs).

  g6-gui --shot <page> <light|dark> [options]
      Render one page to a PNG without a window and without a device, from a fixed device state.
        --sample <live|busy|away|reading|cached>    live: the recorded G6 (default); busy: invented values; away: no G6;
                                                     reading: before the first read; cached: the last status, inert
        --backdrop <off|mica|acrylic> the frosted chrome over a sample wallpaper (default mica, the app's default)
        --desk                       the desktop round the window, with its corners and shadow
        --dialog <appearance|device|profiles|windows|macos|updates> the settings dialog over the page
        --picker                     the Lighting page's colour picker open over it
        --update <available|download|downloading|preparing|installing|error> sample update banner
        --menu <setting>             that dropdown open on the page that has it: smart-volume-mode, sbx-profile,
                                     eq-preset, dac-filter, mic-eq-preset, voice-morph-voice, playback-quality,
                                     recording-quality-<0-3> (the last two with their --gear); frosted with a
                                     backdrop, as in the window
        --row <n>                    that list's n-th choice highlighted as the arrow keys do it
        --gear <0-5>                 the Windows settings of that endpoint open (0 playback, then Line In,
                                     External Mic, SPDIF In, What U Hear, Mic)
        --focus <n>                  the keyboard's ring where Tab pressed n times takes it
        --out <file.png>             default: target/g6-gui-shots/<name>.png
        --size <WxH>                 logical px (default 1180x780)
        --scale <n>                  device pixels per logical px (default 1)

  g6-gui --shots <dir>
      Render every page in both themes, and the other states, into <dir>.

  g6-gui --remove-launcher
      Linux: remove the launcher entry and icon g6-gui wrote for this user (~/.local/share/applications/g6-gui.desktop
      and its icon). A start writes them again; remove the program (or the AppImage) first to keep them away.

  g6-gui --help
";

/// The `--tray` line of [`USAGE`], as Windows reads it, and as macOS does.
const TRAY_WINDOWS: &str = "--tray starts in the notification area with the window hidden (what \"Start with Windows\" runs).";
const TRAY_MACOS: &str = "--tray starts with the window hidden in the menu bar (from the app bundle; started by its path, the window opens).";

/// The help, in this system's words.
pub fn usage() -> String {
    usage_for(cfg!(target_os = "macos"))
}

fn usage_for(macos: bool) -> String {
    if macos {
        USAGE.replace(TRAY_WINDOWS, TRAY_MACOS)
    } else {
        USAGE.to_string()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShotArgs {
    pub page: Page,
    pub dark: bool,
    pub backdrop: Backdrop,
    pub sample: Sample,
    /// 0 Appearance, 1 Device, 2 Windows.
    pub dialog: Option<usize>,
    /// The Lighting page's colour picker, open.
    pub picker: bool,
    pub out: Option<PathBuf>,
    pub size: (u32, u32),
    pub scale: f32,
    /// Desktop round the window, with its rounded corners and shadow, as the mockup shows it.
    pub desk: bool,
    /// The endpoint whose gear is open (`model::OS_ENDPOINTS`).
    pub gear: Option<u8>,
    /// The dropdown whose choices are open, by its name (`dropdown`).
    pub menu: Option<String>,
    pub update: Option<String>,
    /// The choice of that list the arrow keys are on, from 1.
    pub row: Option<usize>,
    /// The keyboard's ring, on the control that Tab pressed this many times reaches.
    pub focus: Option<usize>,
}

impl ShotArgs {
    pub fn new(page: Page, dark: bool) -> ShotArgs {
        ShotArgs {
            page,
            dark,
            backdrop: Backdrop::Mica,
            sample: Sample::Live,
            dialog: None,
            picker: false,
            out: None,
            size: (1180, 780),
            scale: 1.0,
            desk: false,
            gear: None,
            menu: None,
            update: None,
            row: None,
            focus: None,
        }
    }

    /// The file name a shot gets when `--out` isn't given.
    pub fn file_name(&self) -> String {
        let mut s = String::new();
        if self.sample != Sample::Live {
            s += self.sample.name();
            s += "-";
        }
        // Mica is the default; the others are named.
        match self.backdrop {
            Backdrop::Mica => {}
            Backdrop::Off => s += "flat-",
            Backdrop::Acrylic => s += "acrylic-",
        }
        if self.desk {
            s += "desk-";
        }
        if let Some(d) = self.dialog {
            s += match d {
                0 => "dialog-appearance-",
                1 => "dialog-device-",
                2 => "dialog-profiles-",
                usize::MAX => "dialog-updates-",
                _ => "dialog-windows-",
            };
        }
        if self.picker {
            s += "picker-";
        }
        if let Some(g) = self.gear {
            s += &format!("gear{g}-");
        }
        if let Some(m) = &self.menu {
            s += &format!("menu-{m}-");
        }
        if let Some(state) = &self.update {
            s += &format!("update-{state}-");
        }
        if let Some(n) = self.row {
            s += &format!("row{n}-");
        }
        if let Some(n) = self.focus {
            s += &format!("focus{n}-");
        }
        s += self.page.key();
        s += if self.dark { "-dark" } else { "-light" };
        if self.size != (1180, 780) {
            s += &format!("-{}x{}", self.size.0, self.size.1);
        }
        s + ".png"
    }
}

/// macOS: given to the copy that a start beside an older version may open (`app::reopen_bundle`), so that one doesn't
/// open another. Not in the help: nobody types it.
pub const NO_REOPEN: &str = "--no-reopen";

/// Every dropdown of the window by the name `--menu` takes.
pub fn dropdown(name: &str) -> Option<Setting> {
    Some(match name {
        "smart-volume-mode" => Setting::SmartMode,
        "sbx-profile" => Setting::SbxProfile,
        "eq-preset" => Setting::EqPreset,
        "dac-filter" => Setting::DacFilter,
        "mic-eq-preset" => Setting::MicEqPreset,
        "voice-morph-voice" => Setting::VoiceMorphVoice,
        "playback-quality" => Setting::PlaybackQuality,
        _ => {
            let i = name.strip_prefix("recording-quality-")?.parse().ok()?;
            (i < 4).then_some(Setting::RecordingQuality(i))?
        }
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Mode {
    /// `tray`: start hidden in the notification area (what "Start with Windows" runs).
    Run {
        page: Option<Page>,
        tray: bool,
    },
    Shot(ShotArgs),
    Shots(PathBuf),
    /// Linux: remove the launcher entry and icon this program wrote.
    RemoveLauncher,
    Help,
}

pub fn parse(args: &[String]) -> Result<Mode, String> {
    let mut it = args.iter().peekable();
    let mut page = None;
    let mut tray = false;
    let mut shot: Option<ShotArgs> = None;
    let mut shots: Option<PathBuf> = None;
    let value = |it: &mut std::iter::Peekable<std::slice::Iter<String>>, flag: &str| {
        it.next()
            .cloned()
            .ok_or_else(|| format!("{flag} needs a value"))
    };
    while let Some(a) = it.next() {
        match a.as_str() {
            "--help" | "-h" => return Ok(Mode::Help),
            "--remove-launcher" => return Ok(Mode::RemoveLauncher),
            "--tray" => tray = true,
            mdshared_app::relaunch::FLAG => {}
            // Read by `app::claim_single_instance`; a start with it is an ordinary one otherwise.
            NO_REOPEN => {}
            "--page" => {
                let v = value(&mut it, a)?;
                page = Some(Page::from_key(&v).ok_or_else(|| format!("unknown page {v:?}"))?);
            }
            "--shot" => {
                let pg = value(&mut it, a)?;
                let th = value(&mut it, a)?;
                let pg = Page::from_key(&pg).ok_or_else(|| format!("unknown page {pg:?}"))?;
                let dark = match Theme::from_name(&th) {
                    Some(Theme::Dark) => true,
                    Some(Theme::Light) => false,
                    _ => return Err(format!("the theme of a shot is light or dark, not {th:?}")),
                };
                shot = Some(ShotArgs::new(pg, dark));
            }
            "--desk" => {
                shot.as_mut()
                    .ok_or_else(|| format!("{a} goes after --shot <page> <theme>"))?
                    .desk = true
            }
            "--picker" => {
                shot.as_mut()
                    .ok_or_else(|| format!("{a} goes after --shot <page> <theme>"))?
                    .picker = true
            }
            "--shots" => shots = Some(PathBuf::from(value(&mut it, a)?)),
            "--backdrop" | "--sample" | "--dialog" | "--out" | "--size" | "--scale" | "--gear"
            | "--menu" | "--row" | "--focus" | "--update" => {
                let v = value(&mut it, a)?;
                let s = shot
                    .as_mut()
                    .ok_or_else(|| format!("{a} goes after --shot <page> <theme>"))?;
                match a.as_str() {
                    "--backdrop" => {
                        s.backdrop =
                            Backdrop::parse(&v).ok_or_else(|| format!("unknown backdrop {v:?}"))?
                    }
                    "--sample" => {
                        s.sample =
                            Sample::from_name(&v).ok_or_else(|| format!("unknown sample {v:?}"))?
                    }
                    "--dialog" => {
                        s.dialog = Some(match v.to_ascii_lowercase().as_str() {
                            "appearance" => 0,
                            "device" => 1,
                            "profiles" => 2,
                            "windows" | "macos" => 3,
                            "updates" => usize::MAX,
                            _ => return Err(format!("unknown dialog page {v:?}")),
                        })
                    }
                    "--out" => s.out = Some(PathBuf::from(v)),
                    "--gear" => {
                        s.gear = Some(
                            v.parse::<u8>()
                                .ok()
                                .filter(|&i| usize::from(i) < crate::model::OS_ENDPOINTS)
                                .ok_or_else(|| {
                                    format!("--gear is an endpoint 0 to 5, not {v:?}")
                                })?,
                        )
                    }
                    "--menu" => {
                        dropdown(&v).ok_or_else(|| format!("unknown dropdown {v:?}"))?;
                        s.menu = Some(v);
                    }
                    "--update" => {
                        if !matches!(
                            v.as_str(),
                            "available"
                                | "download"
                                | "downloading"
                                | "preparing"
                                | "installing"
                                | "error"
                        ) {
                            return Err(format!("unknown update state {v:?}"));
                        }
                        s.update = Some(v);
                    }
                    "--row" => {
                        s.row = Some(
                            v.parse::<usize>()
                                .ok()
                                .filter(|n| *n > 0)
                                .ok_or_else(|| format!("--row is 1 or more, not {v:?}"))?,
                        )
                    }
                    "--focus" => {
                        s.focus = Some(
                            v.parse::<usize>()
                                .ok()
                                .filter(|n| (1..=999).contains(n))
                                .ok_or_else(|| format!("--focus is 1 to 999, not {v:?}"))?,
                        )
                    }
                    "--size" => s.size = parse_size(&v)?,
                    _ => {
                        s.scale = v
                            .parse::<f32>()
                            .ok()
                            .filter(|x| (0.5..=4.0).contains(x))
                            .ok_or_else(|| format!("--scale is 0.5 to 4, not {v:?}"))?
                    }
                }
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    if shot
        .as_ref()
        .is_some_and(|s| s.menu.is_some() && (s.dialog.is_some() || s.picker))
    {
        return Err(
            "--menu doesn't go with --dialog or --picker: only one is open at a time".into(),
        );
    }
    if shot
        .as_ref()
        .is_some_and(|s| s.row.is_some() && s.menu.is_none())
    {
        return Err("--row is a choice of the list that --menu opens".into());
    }
    Ok(match (shot, shots) {
        (Some(_), Some(_)) => return Err("--shot and --shots don't go together".into()),
        (Some(s), None) if s.focus.is_some() && (s.dialog.is_some() || s.picker) => {
            return Err(
                "--focus is the page's ring, which is hidden under --dialog and --picker".into(),
            );
        }
        (Some(s), None) => Mode::Shot(s),
        (None, Some(d)) => Mode::Shots(d),
        (None, None) => Mode::Run { page, tray },
    })
}

fn parse_size(v: &str) -> Result<(u32, u32), String> {
    let bad = || format!("--size is WxH, like 1180x780, not {v:?}");
    let (w, h) = v.split_once(['x', 'X']).ok_or_else(bad)?;
    let (w, h): (u32, u32) = (w.parse().map_err(|_| bad())?, h.parse().map_err(|_| bad())?);
    if (400..=4000).contains(&w) && (300..=3000).contains(&h) {
        Ok((w, h))
    } else {
        Err(format!("--size {v:?} is out of range"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows' help is the text as it was; macOS's speaks of the menu bar and not of "Start with Windows".
    #[test]
    fn the_help_speaks_of_the_system_it_runs_on() {
        assert_eq!(usage_for(false), USAGE);
        assert!(USAGE.contains(TRAY_WINDOWS));
        let mac = usage_for(true);
        assert!(mac.contains("menu bar") && !mac.contains("Start with Windows"));
    }

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn no_arguments_open_the_window() {
        assert_eq!(
            parse(&[]),
            Ok(Mode::Run {
                page: None,
                tray: false
            })
        );
        assert_eq!(
            parse(&args("--page eq")),
            Ok(Mode::Run {
                page: Some(Page::Equalizer),
                tray: false
            })
        );
        assert_eq!(
            parse(&args("--tray")),
            Ok(Mode::Run {
                page: None,
                tray: true
            })
        );
    }

    /// A start opened beside an older version is an ordinary one: its window shows.
    #[test]
    fn a_reopened_start_is_not_hidden() {
        assert_eq!(
            parse(&[NO_REOPEN.to_string()]),
            Ok(Mode::Run {
                page: None,
                tray: false
            })
        );
    }

    #[test]
    fn a_shot_takes_its_options() {
        let Ok(Mode::Shot(s)) = parse(&args(
            "--shot mixer dark --backdrop acrylic --sample busy --size 800x600 --scale 2",
        )) else {
            panic!("not a shot");
        };
        assert_eq!(
            (s.page, s.dark, s.backdrop, s.sample),
            (Page::Mixer, true, Backdrop::Acrylic, Sample::Busy)
        );
        assert_eq!((s.size, s.scale), ((800, 600), 2.0));
        assert_eq!(s.file_name(), "busy-acrylic-mixer-dark-800x600.png");
    }

    #[test]
    fn bad_input_is_said_plainly() {
        for bad in [
            "--shot nope dark",
            "--shot sbx profiles",
            "--backdrop mica",
            "--shot sbx dark --size 5x5",
            "--shot sbx dark --scale 9",
            "--shot sbx dark --focus 0",
            "--shot sbx dark --focus 2 --dialog device",
            "--shot lighting dark --picker --focus 2",
            "--shot sbx dark --shots out",
            "--shot sbx dark --menu nope",
            "--shot eq dark --menu eq-preset --row 0",
            "--shot eq dark --row 2",
            "--shot eq dark --menu eq-preset --dialog device",
            "--shot lighting dark --picker --menu eq-preset",
            "--shot sbx dark --menu recording-quality-4",
            "--wat",
            "--page",
        ] {
            assert!(parse(&args(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_default_name_is_the_page_and_the_theme() {
        assert_eq!(
            ShotArgs::new(Page::Profiles, false).file_name(),
            "profiles-light.png"
        );
    }
}
