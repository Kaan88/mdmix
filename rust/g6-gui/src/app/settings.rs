//! The Settings dialog as the window drives it: opening it, what a change in it does to the app's own settings,
//! and keeping its rows in step.

use super::*;

impl App {
    /// The dialog's Device page shows the model, so it is rebuilt when the model changes.
    pub(super) fn sync_dialog(&mut self) {
        let status = if self.updates.phase == crate::update::Phase::Downloading {
            crate::update::DOWNLOADING
        } else {
            &self.updates.result
        };
        let update_page = self
            .updates
            .visible_offer()
            .filter(|_| !self.updates.busy() && !self.updates.checking)
            .map(|_| {
                let action = if let Err(why) = self.installation {
                    (why, "Download")
                } else {
                    (self.updates.error.unwrap_or_default(), "Update")
                };
                crate::update::view::settings_with_update(
                    self.prefs.check_updates,
                    status,
                    Some(action),
                )
            });
        if let Some(f) = &mut self.dialog {
            let mut pages = dialog::pages(&self.prefs, &self.model, status);
            if let (Some(page), Some(last)) = (update_page, pages.last_mut()) {
                *last = page;
            }
            if f.pages() != pages {
                f.set_pages(pages);
            }
        }
    }

    pub(super) fn open_dialog(&mut self, page: usize) {
        self.let_go();
        // A settings dialog is above the picker: the picker closes (as a cancel) rather than stay under it.
        self.close_picker(false);
        // Only where the row is.
        if self.model.os.autostart {
            self.ask_autostart(None);
        }
        // A key that was moving a slider comes up in the dialog.
        self.release_keys();
        self.dialog_from = self.focus.or(self
            .place
            .as_ref()
            .map(|p| p.focus)
            .filter(|f| *f == Focus::Settings));
        self.key_origins
            .retain(|(_, origin)| !matches!(origin, super::keyboard::KeyOrigin::Settings { .. }));
        self.dialog = Some(dialog::form_at(
            &self.prefs,
            &self.model,
            page,
            &self.updates.result,
        ));
        self.sync_dialog();
        self.pressed = None;
        self.fx.menu = None;
        self.redraw();
    }

    /// Asks for the start at sign-in entry, to change it (`set`) or only to read it. The answer comes to
    /// [`App::autostart_answer`]: at once on Windows and Linux, from a thread on macOS, where `launchctl` can take
    /// seconds; until then the row shows what was known, or what was just clicked.
    fn ask_autostart(&mut self, set: Option<bool>) {
        use crate::autostart::State;
        if let Some(on) = set {
            self.autostart_clicks += 1;
            self.model.autostart = if on { State::Ours } else { State::Off };
            self.sync_dialog();
        }
        let click = self.autostart_clicks;
        #[cfg(all(target_os = "macos", not(test)))]
        if let Some(proxy) = self.jobs.clone() {
            let asks = self.autostart_asks.get_or_insert_with(|| {
                crate::autostart::Asks::start(move |click, set| {
                    let answer = crate::autostart::ask(set);
                    let _ = proxy.send_event(UserEvent::Autostart(click, answer));
                })
            });
            asks.ask(click, set);
            return;
        }
        self.autostart_answer(click, crate::autostart::ask(set));
    }

    /// What the entry is, asked for when `click` clicks on its row had been made. One made since is newer than this
    /// answer, which then changes nothing: that click's own is on its way. A change that failed is said in any case.
    pub(super) fn autostart_answer(&mut self, click: u64, answer: crate::autostart::Answer) {
        let turned_on = matches!(answer.set, Some((true, Ok(()))));
        if let Some((_, Err(e))) = answer.set {
            self.say(Toast::plain(e));
        }
        if click != self.autostart_clicks {
            return;
        }
        self.model.autostart = answer.state;
        // What starts with Windows lives in the tray, so the icon goes on with it.
        if turned_on && !self.prefs.tray {
            self.prefs.tray = true;
            self.start_tray();
            self.prefs.save();
        }
        self.sync_dialog();
        self.redraw();
    }

    pub(super) fn dialog_outcome(&mut self, out: Outcome) {
        match out {
            Outcome::Changed { id, value } => self.apply_setting(id, &value),
            Outcome::Action(id) if id == dialog::READ => self.ask_read(true),
            Outcome::Action(crate::update::view::CHECK_NOW) => self.check_update(true),
            Outcome::Action(crate::update::view::INSTALL) => {
                self.update_action(if self.installation.is_ok() {
                    crate::update::Action::Install
                } else {
                    crate::update::Action::Releases
                })
            }
            Outcome::Action(id) if id == dialog::PROFILE_SAVE => {
                self.profile_file(crate::intent::ProfileFile::Save)
            }
            Outcome::Action(id) if id == dialog::PROFILE_LOAD => {
                self.profile_file(crate::intent::ProfileFile::Load)
            }
            // The closed form is kept while it fades out.
            Outcome::Closed => self.fx.leaving = self.dialog.take(),
            Outcome::None | Outcome::Unused | Outcome::Redraw | Outcome::Action(_) => {}
        }
        self.redraw();
    }

    /// An app setting changed in the dialog. App settings only: the G6 isn't touched.
    pub(super) fn apply_setting(&mut self, id: u32, value: &Value) {
        if id == crate::update::view::CHECK_UPDATES
            && let Value::Bool(enabled) = value
        {
            self.prefs.check_updates = *enabled;
            self.prefs.save();
            self.redraw();
            return;
        }
        let Value::Choice(i) = value else { return };
        match id {
            dialog::THEME => self.prefs.theme = Theme::from_index(*i),
            dialog::BACKDROP => self.prefs.backdrop = Backdrop::from_index(*i),
            dialog::CORNERS => {
                self.prefs.corners = Corners::from_index(*i);
                // Linux: the client margin rounds from now on (KWin's route keeps square until the next start).
                #[cfg(target_os = "linux")]
                if let Some(s) = self.shadow.as_mut() {
                    s.set_corners(self.prefs.corners);
                }
            }
            dialog::TRAY => {
                self.prefs.tray = *i == 1;
                if self.prefs.tray {
                    self.start_tray();
                } else {
                    self.tray = None;
                    self.publish_window();
                }
                // The tray options are out of use without the icon.
                self.sync_dialog();
            }
            dialog::CLOSE_TRAY => self.prefs.close_to_tray = *i == 1,
            dialog::MIN_TRAY => self.prefs.minimize_to_tray = *i == 1,
            // The worker takes it with the next switch.
            dialog::MUTE_SWITCH => {
                self.prefs.mute_switch = *i == 1;
                self.worker.mute_switches(self.prefs.mute_switch);
            }
            dialog::START_MIN => self.prefs.start_minimized = *i == 1,
            dialog::NOTIFICATIONS => {
                self.prefs.notifications = *i == 1;
                self.worker
                    .notifications(self.prefs.notifications && self.model.os.notifications);
                if !self.prefs.notifications {
                    self.silence_notices();
                    self.notification_delivery.clear();
                }
            }
            dialog::AUTOSTART => {
                // The answer brings the row, the icon and the prefs in line, also when it was refused.
                self.ask_autostart(Some(*i == 1));
                return;
            }
            _ => return,
        }
        if let Some(f) = &mut self.dialog {
            f.set_value(id, value.clone());
        }
        self.prefs.save();
        self.sync_style();
        self.sync_frost();
        self.redraw();
    }
}
