use super::*;
use crate::update::{self, Action, Installation, Phase};
use mdshared_app::updater::{self, InstallError, Offer};

pub enum Event {
    Checked(Result<Option<Offer>, String>),
    Installed(Result<(), InstallError>),
}

impl App {
    pub(super) fn start_updates(&mut self, owns_instance: bool) {
        self.updates = update::State::new(Instant::now());
        self.update_app = update::configuration();
        self.installation = if owns_instance {
            Installation::open(self.update_app)
        } else {
            Err("Reopen mdmix to update after it can lock this copy.")
        };
        if let Ok(installation) = &self.installation {
            let installation = installation.clone();
            let _ = std::thread::Builder::new()
                .name("mdmix-update-cleanup".into())
                .spawn(move || installation.maintain());
        }
    }

    pub(super) fn check_update(&mut self, manual: bool) {
        let Some(proxy) = self.jobs.clone() else {
            return;
        };
        if self.updates.begin_check(manual) {
            let app = self.update_app;
            let spawn = std::thread::Builder::new()
                .name("mdmix-update-check".into())
                .spawn(move || {
                    let result = update::check(&app, &update::fetch);
                    let _ = proxy.send_event(UserEvent::Update(Box::new(Event::Checked(result))));
                });
            if let Err(error) = spawn {
                self.update_checked(Err(error.to_string()));
            }
        }
        self.sync_dialog();
        self.redraw();
    }

    fn update_checked(&mut self, result: Result<Option<Offer>, String>) {
        if let Err(error) = &result {
            crate::log::append(&format!("update check: {error}"));
        }
        self.prefs.update_checked = updater::unix_now();
        self.prefs.save();
        if let Some(text) = self
            .updates
            .checked(result, Instant::now(), self.prefs.check_updates)
        {
            self.say(Toast::plain(text));
        }
        self.sync_dialog();
        self.redraw();
    }

    pub(super) fn update_action(&mut self, action: Action) {
        match action {
            Action::Later => self.updates.later(),
            Action::Releases => {
                if !platform::open_url(update::RELEASES) {
                    self.say(Toast::plain("Could not open the download page."));
                }
            }
            Action::Install => {
                if self.installation.is_err() {
                    return;
                }
                if self.sounding || self.choosing.is_some() {
                    self.say(Toast::plain(
                        "Finish the sound test or file chooser before updating.",
                    ));
                    return;
                }
                if self.updates.prepare() {
                    self.focus_lost();
                    self.close_picker(false);
                    self.fx.menu = None;
                    self.dialog = None;
                    self.fx.leaving = None;
                    self.worker.drain_for_update();
                }
            }
        }
        self.redraw();
    }

    pub(super) fn update_tick(&mut self, now: Instant) -> Option<Instant> {
        if self.updates.due(
            now,
            self.prefs.check_updates,
            self.prefs.update_checked,
            updater::unix_now(),
        ) {
            self.check_update(false);
        }
        if self.updates.phase == Phase::Preparing {
            if !self.worker.update_drained() {
                return Some(now + Duration::from_millis(50));
            }
            if let (Some(offer), Ok(installation), Some(proxy)) = (
                self.updates.start_install(),
                &self.installation,
                self.jobs.clone(),
            ) {
                let installation = installation.clone();
                let started = std::thread::Builder::new()
                    .name("mdmix-update-install".into())
                    .spawn(move || {
                        let result = installation.install(&offer, &update::fetch);
                        let _ =
                            proxy.send_event(UserEvent::Update(Box::new(Event::Installed(result))));
                    });
                if let Err(error) = started {
                    self.update_failed(InstallError::Failed(error.to_string()));
                }
                self.redraw();
            }
        }
        self.updates.deadline(self.prefs.check_updates)
    }

    pub(super) fn update_event(&mut self, event_loop: &ActiveEventLoop, event: Event) {
        match event {
            Event::Checked(result) => self.update_checked(result),
            Event::Installed(Err(error)) => self.update_failed(error),
            Event::Installed(Ok(())) => {
                if let Ok(installation) = &self.installation {
                    self.restart = Some((installation.target(), self.hidden || self.start_hidden));
                    self.tear_down();
                    event_loop.exit();
                }
            }
        }
    }

    fn update_failed(&mut self, error: InstallError) {
        crate::log::append(&format!("update install: {error}"));
        let message = update::install_error(&error);
        if matches!(
            error,
            InstallError::InstallerRequired | InstallError::InstallationChanged
        ) {
            self.installation = Err(message);
        }
        self.updates.failed(message);
        self.desk = Desk::default();
        self.model.effect = None;
        self.resume = self.prefs.effect;
        if let Some(proxy) = self.jobs.clone() {
            self.worker = Worker::start(self.update_peak.clone(), move |r| {
                let _ = proxy.send_event(UserEvent::Read(Box::new(r)));
            });
            self.ask_read(false);
        }
        self.sync_dialog();
        self.redraw();
    }
}
