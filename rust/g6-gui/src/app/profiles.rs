//! Settings profiles from the window: the Profiles page's buttons and the settings dialog's Profiles page. Each is the
//! command line's option (`g6 --profile-save FILE`, `--profile-load FILE`) through its own code (`g6_cli::profile`),
//! so the file format and every check are the same; the file is chosen in the system's file chooser (the toolkit's
//! `platform::pick_*_async`, on a helper thread). A loaded profile's values go through the desk like a click's
//! (`Desk::load_profile`), so the page shows them pending and the read-back says what took.

use std::path::{Path, PathBuf};

use super::*;
use crate::intent::ProfileFile;

/// A chooser that came back with nothing sooner than this did not open: no one cancels that fast. On Linux that is a
/// desktop without the file chooser portal (and without zenity, its stand-in).
const NO_CHOOSER_WITHIN: Duration = Duration::from_millis(400);

/// The folder a chooser opens on: the per-user data folder's `profiles`, made when missing. `None` without a data
/// folder, or when it can't be made (the chooser then opens where the system likes).
pub(crate) fn profiles_dir() -> Option<PathBuf> {
    let dir = g6_device::data_dir()?.join("profiles");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// A path as the command line takes it. The profile code takes text, as the CLI's arguments are.
fn path_text(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| format!("{}: the file name is not valid text", path.display()))
}

/// The file's name as the toasts say it.
fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

impl App {
    /// A press on Save… or Load…: what can be refused at once is, before any chooser opens; otherwise the chooser
    /// opens and its answer comes back as [`UserEvent::ProfileChosen`].
    pub(super) fn profile_file(&mut self, f: ProfileFile) {
        if self.device_paused() {
            self.say(Toast::plain("Waiting for the device worker to finish."));
            return;
        }
        if let Err(t) = self.profile_ready(f) {
            self.say(Toast::plain(t));
            return;
        }
        if self.choosing.is_some() || mdshared_ui::platform::dialog_open() {
            self.say(Toast::plain("A file chooser is already open."));
            return;
        }
        if let Some(why) = crate::os::chooser_missing() {
            self.say(Toast::plain(why));
            return;
        }
        let Some(proxy) = self.jobs.clone() else {
            self.say(Toast::plain(crate::os::NO_CHOOSER));
            return;
        };
        let dir = profiles_dir();
        let done = move |path: Option<PathBuf>| {
            let _ = proxy.send_event(UserEvent::ProfileChosen(path));
        };
        let started = match f {
            ProfileFile::Save => {
                let at = dir.unwrap_or_default().join("G6 profile.json");
                mdshared_ui::platform::pick_save_async(&at, done)
            }
            ProfileFile::Load => mdshared_ui::platform::pick_files_async(
                dir.as_deref(),
                "G6 profile",
                &["json"],
                move |files| done(files.into_iter().next()),
            ),
        };
        if started {
            self.choosing = Some((f, Instant::now()));
        } else {
            self.say(Toast::plain("A file chooser is already open."));
        }
    }

    /// Why `f` can't be done now, before a file is chosen: a G6 that isn't there, or (to save) one that reported
    /// nothing a profile holds.
    fn profile_ready(&self, f: ProfileFile) -> Result<(), String> {
        if self.model.conn != Conn::Connected || !self.model.have_status {
            return Err(match f {
                ProfileFile::Save => "The G6 is not connected, so there is nothing to save.",
                ProfileFile::Load => "The G6 is not connected, so a profile can't be loaded.",
            }
            .into());
        }
        if f == ProfileFile::Save {
            let m = &self.model;
            let output_in_doubt = m.heard.output.is_none()
                || self.desk.output_meant(m) != crate::facts::output_of(&m.heard);
            let mut output_settings = [
                Setting::Sbx,
                Setting::SmartMode,
                Setting::Eq,
                Setting::EqPreamp,
            ]
            .into_iter()
            .chain((0..5).flat_map(|i| [Setting::EffectOn(i), Setting::EffectLevel(i)]))
            .chain((0..10).map(Setting::EqBand));
            let missing_output_settings = !m.direct()
                && output_settings
                    .any(|s| s.current(m).is_some_and(|v| s.confirmed(v, m).is_none()));
            if output_in_doubt || missing_output_settings {
                return Err("The G6 left some settings out. Try again in a moment.".into());
            }
            g6_cli::profile::profile_to_save(&self.model.heard)
                .map_err(|e| capital(&e.to_string()))?;
        }
        Ok(())
    }

    /// The chooser's answer: a file to save to or load, or nothing (cancelled, or no chooser opened).
    pub(super) fn profile_chosen(&mut self, path: Option<PathBuf>) {
        let Some((f, opened)) = self.choosing.take() else {
            return;
        };
        let Some(path) = path else {
            if opened.elapsed() < NO_CHOOSER_WITHIN {
                self.say(Toast::plain(crate::os::NO_CHOOSER));
            }
            return;
        };
        let said = match f {
            ProfileFile::Save => self.save_profile_to(&path),
            ProfileFile::Load => self.load_profile_from(&path),
        };
        crate::log::append(&said);
        self.say(Toast::plain(said));
    }

    /// Saves the settings the G6 last reported to `path`, whole or not at all (`g6 --profile-save`). A name without an
    /// JSON extension gets `.json` appended. A different name needs its own overwrite confirmation.
    pub(super) fn save_profile_to(&mut self, path: &Path) -> String {
        let path = if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            let mut name = path.as_os_str().to_os_string();
            name.push(".json");
            let path = PathBuf::from(name);
            if path.exists() {
                let name = file_name(&path);
                return format!("{name} already exists. Choose it in the list to replace it.");
            }
            path
        } else {
            path.to_path_buf()
        };
        if let Err(t) = self.profile_ready(ProfileFile::Save) {
            return t;
        }
        let saved = path_text(&path).and_then(|p| {
            g6_cli::profile::save_profile(p, &self.model.heard).map_err(|e| e.to_string())
        });
        match saved {
            Ok(profile) => format!(
                "Saved {} settings to {}.",
                g6_cli::profile::settings_len(&profile),
                file_name(&path)
            ),
            Err(e) => format!("The profile was not saved: {e}"),
        }
    }

    /// Loads the profile in `path` (`g6 --profile-load`): the file and every value in it are checked first, and a
    /// refused file writes nothing. Then its values go to the desk, and from it to the worker. What to say.
    pub(super) fn load_profile_from(&mut self, path: &Path) -> String {
        let name = file_name(path);
        if let Err(t) = self.profile_ready(ProfileFile::Load) {
            return t;
        }
        let shown = self.desk.shown(&self.model);
        let values = path_text(path)
            .and_then(g6_cli::profile::load_profile_actions)
            .and_then(|actions| intent::profile_intents(&actions, &shown));
        let values = match values {
            Ok(v) => v,
            Err(e) => return format!("{name} was not loaded, nothing was changed: {e}"),
        };
        let cmds = match self.desk.load_profile(&self.model, &name, &values) {
            Ok(c) => c,
            Err(t) => return t.text,
        };
        if cmds.is_empty() {
            return format!("{name}: the G6 already has every setting in it.");
        }
        // The light going off stops a running effect first, as the Lighting switch does.
        for &(s, v) in &values {
            if matches!(s, Setting::Lighting | Setting::Colour) {
                for c in self.effect_cmds(s, v) {
                    self.send(c);
                }
                self.remember_effect(s, v);
            }
        }
        let n = cmds.len();
        for c in cmds {
            self.send(c);
        }
        self.sync_meter();
        self.redraw();
        format!(
            "Loading {name}: {n} setting{}…",
            if n == 1 { "" } else { "s" }
        )
    }
}

/// The command line's message as the window's toasts begin: with a capital.
fn capital(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(first) => first.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}
