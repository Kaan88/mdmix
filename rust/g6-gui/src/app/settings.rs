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
                    (why, "Open the download page")
                } else {
                    (
                        self.updates
                            .error
                            .unwrap_or("A newer version is available."),
                        "Update",
                    )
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
            f.set_pages(pages);
        }
    }

    pub(super) fn open_dialog(&mut self, page: usize) {
        // A settings dialog is above the picker: the picker closes (as a cancel) rather than stay under it.
        self.close_picker(false);
        self.model.autostart = crate::autostart::state();
        self.dialog = Some(dialog::form_at(
            &self.prefs,
            &self.model,
            page,
            &self.updates.result,
        ));
        self.sync_dialog();
        self.pressed = None;
        self.fx.menu = None;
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
            dialog::START_MIN => self.prefs.start_minimized = *i == 1,
            dialog::AUTOSTART => {
                let done = crate::autostart::set(*i == 1);
                self.model.autostart = crate::autostart::state();
                if let Err(e) = done {
                    // The row shows what there is now, not what was asked.
                    self.sync_dialog();
                    self.say(Toast::plain(e));
                    return;
                }
                // What starts with Windows lives in the tray, so the icon goes on with it.
                if *i == 1 && !self.prefs.tray {
                    self.prefs.tray = true;
                    self.start_tray();
                    if let Some(f) = &mut self.dialog {
                        f.set_value(dialog::TRAY, Value::Choice(1));
                    }
                }
                self.sync_dialog();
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
