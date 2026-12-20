use super::*;
use crate::update::{self, Action, Installation, Payload, Phase};
use mdshared_app::updater::{self, InstallError, Offer};

const DRAIN_LIMIT: Duration = Duration::from_secs(25);
const DRAIN_POLL: Duration = Duration::from_millis(50);

pub enum Event {
    Initialized(updater::App, Box<Result<Installation, &'static str>>),
    Checked(Result<Option<Offer>, String>),
    Downloaded(Result<Payload, InstallError>),
    Installed(Result<(), InstallError>),
}

impl App {
    pub(super) fn updates_stopping(&self) -> bool {
        #[cfg(target_os = "linux")]
        if self.quitting {
            return true;
        }
        self.torn_down
    }

    pub(super) fn say_update_paused(&mut self) {
        if !std::mem::replace(&mut self.update_pause_said, true) {
            self.say(Toast::plain("mdmix is still finishing with the G6."));
        }
    }

    pub(super) fn start_updates(&mut self, owns_instance: bool) {
        let Some(proxy) = self.jobs.clone() else {
            return;
        };
        let started = std::thread::Builder::new()
            .name("mdmix-update-start".into())
            .spawn(move || {
                let config = update::configuration();
                let installation = if owns_instance {
                    Installation::open(config)
                } else {
                    Err("Close other copies of mdmix, then reopen this one to update.")
                };
                if let Ok(installation) = &installation {
                    installation.maintain();
                }
                let _ = proxy.send_event(UserEvent::Update(Box::new(Event::Initialized(
                    config,
                    Box::new(installation),
                ))));
            });
        if started.is_err() {
            self.updates_initialized = true;
            self.installation = Err("Reopen mdmix to try starting the updater again.");
        }
    }

    pub(super) fn check_update(&mut self, manual: bool) {
        if !self.updates_initialized {
            // Keep a manual request made while the local installation is being inspected.
            self.check_after_init |= manual;
            return;
        }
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
        } else {
            self.prefs.update_checked = updater::unix_now();
            self.prefs.save();
        }
        if let Some(text) =
            self.updates
                .checked(result, Instant::now(), self.prefs.automatic_updates())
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
            Action::Install => self.download_update(),
        }
        self.sync_dialog();
        self.redraw();
    }

    fn download_update(&mut self) {
        if self.drain_deadline.is_some() {
            self.say_update_paused();
            return;
        }
        let (Ok(installation), Some(proxy)) = (&self.installation, self.jobs.clone()) else {
            return;
        };
        let Some(offer) = self.updates.begin_download() else {
            return;
        };
        let installation = installation.clone();
        let started = std::thread::Builder::new()
            .name("mdmix-update-download".into())
            .spawn(move || {
                let result = installation
                    .before_download()
                    .and_then(|()| Payload::download(offer, &update::fetch));
                let _ = proxy.send_event(UserEvent::Update(Box::new(Event::Downloaded(result))));
            });
        if let Err(error) = started {
            self.update_failed(InstallError::Failed(error.to_string()));
        }
    }

    pub(super) fn prepare_swap(&mut self, payload: Payload) {
        if self.sounding || self.choosing.is_some() {
            self.downloaded_update = Some(payload);
            return;
        }
        #[cfg(windows)]
        self.access_finish_range(Instant::now());
        self.update_pause_said = false;
        self.finish_update_gestures();
        let nudging = self.nudging.clone();
        let held_over = std::mem::take(&mut self.held_over);
        self.focus_lost();
        self.held_over = held_over;
        self.key_held_over(nudging);
        let picked =
            self.fx.pick.as_ref().is_some_and(|pk| {
                pk.sent.is_some() || self.desk.dragging() == Some(Setting::Colour)
            });
        self.close_picker(picked);
        self.fx.menu = None;
        self.dialog = None;
        self.fx.leaving = None;
        self.finish_update_gestures();
        self.updates.phase = Phase::Preparing;
        self.downloaded_update = Some(payload);
        self.drain_deadline = Some(Instant::now() + DRAIN_LIMIT);
        self.worker.drain_for_update();
    }

    fn finish_update_gestures(&mut self) {
        while let Some(cmd) = self.desk.tick(&self.model, Instant::now()) {
            self.send_ticked(cmd);
        }
    }

    pub(super) fn device_paused(&self) -> bool {
        self.updates.blocks_input() || self.drain_deadline.is_some()
    }

    pub(super) fn update_tick(&mut self, now: Instant) -> Option<Instant> {
        self.update_tick_with(now, Self::resume_update_worker)
    }

    pub(super) fn update_tick_with(
        &mut self,
        now: Instant,
        recover: impl FnOnce(&mut Self),
    ) -> Option<Instant> {
        if self.updates_stopping() {
            return None;
        }
        if self.drain_deadline.is_none()
            && !self.sounding
            && self.choosing.is_none()
            && let Some(payload) = self.downloaded_update.take()
        {
            self.prepare_swap(payload);
        }
        if self.updates_initialized
            && self.updates.due(
                now,
                self.prefs.automatic_updates(),
                self.prefs.update_checked,
                updater::unix_now(),
            )
        {
            self.check_update(false);
        }
        if let Some(deadline) = self.drain_deadline {
            if now >= deadline && self.downloaded_update.take().is_some() {
                self.updates.failed(update::DRAIN_TIMEOUT);
                self.update_pause_said = false;
                self.sync_dialog();
                self.redraw();
            }
            if !self.worker.update_drained() {
                return Some(now + DRAIN_POLL);
            }
            self.drain_deadline = None;
            if let Some(payload) = self.downloaded_update.take() {
                self.swap_update(payload);
            } else {
                self.updates.error = Some(update::DRAIN_FINISHED);
                recover(self);
                self.sync_dialog();
                self.redraw();
            }
        }
        self.updates_initialized
            .then(|| self.updates.deadline(self.prefs.automatic_updates()))
            .flatten()
    }

    fn swap_update(&mut self, payload: Payload) {
        let (Ok(installation), Some(proxy)) = (&self.installation, self.jobs.clone()) else {
            self.updates
                .failed("Reopen mdmix and try the update again.");
            self.resume_update_worker();
            return;
        };
        self.updates.phase = Phase::Installing;
        let installation = installation.clone();
        let started = std::thread::Builder::new()
            .name("mdmix-update-swap".into())
            .spawn(move || {
                let result = swap_result(|| installation.swap(payload));
                let _ = proxy.send_event(UserEvent::Update(Box::new(Event::Installed(result))));
            });
        match started {
            Ok(swap) => self.update_swap = Some(swap),
            Err(error) => self.update_failed(InstallError::Failed(error.to_string())),
        }
        self.redraw();
    }

    pub(super) fn update_event(&mut self, event: Event) -> bool {
        if self.updates_stopping() {
            return false;
        }
        match event {
            Event::Initialized(config, installation) => {
                self.update_app = config;
                self.installation = *installation;
                self.updates_initialized = true;
                if std::mem::take(&mut self.check_after_init) {
                    self.check_update(true);
                }
                self.sync_dialog();
                self.redraw();
            }
            Event::Checked(result) => self.update_checked(result),
            Event::Downloaded(result) => {
                match result {
                    Ok(payload) => self.prepare_swap(payload),
                    Err(error) => self.update_failed(error),
                }
                self.sync_dialog();
                self.redraw();
            }
            Event::Installed(Err(error)) => self.update_failed(error),
            Event::Installed(Ok(())) => {
                if let Ok(installation) = &self.installation {
                    self.restart = Some((installation.target(), self.hidden || self.start_hidden));
                    return true;
                }
            }
        }
        false
    }

    fn update_failed(&mut self, error: InstallError) {
        self.update_failed_with(error, Self::resume_update_worker);
    }

    pub(super) fn update_failed_with(
        &mut self,
        error: InstallError,
        recover: impl FnOnce(&mut Self),
    ) {
        crate::log::append(&format!("update install: {error}"));
        let message = self.installation.as_ref().map_or_else(
            |_| update::install_error(&error),
            |installation| installation.error_message(&error),
        );
        if matches!(
            error,
            InstallError::InstallerRequired | InstallError::InstallationChanged
        ) || message == update::CLI_PLACEHOLDER
        {
            self.installation = Err(message);
        }
        let stopped = self.updates.phase == Phase::Installing;
        self.updates.failed(message);
        if stopped {
            recover(self);
        }
        self.sync_dialog();
        self.redraw();
    }

    fn resume_update_worker(&mut self) {
        if let Some(proxy) = self.jobs.clone() {
            let peak = self.update_peak.clone();
            self.resume_with(|| launch_device_worker(peak, proxy));
        }
        self.redraw();
    }

    pub(super) fn resume_with(&mut self, spawn: impl FnOnce() -> Worker) {
        self.resume = self
            .prefs
            .effect
            .filter(|_| self.model.effect.is_some() || self.resume.is_some());
        self.model.effect = None;
        self.worker = start_device_worker(&self.prefs, spawn);
        self.ask_read(false);
    }
}

fn swap_result(swap: impl FnOnce() -> Result<(), InstallError>) -> Result<(), InstallError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(swap))
        .unwrap_or_else(|_| Err(InstallError::Failed("The update swap panicked.".into())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panicking_swap_returns_an_install_failure() {
        assert!(matches!(
            swap_result(|| panic!("test swap panic")),
            Err(InstallError::Failed(_))
        ));
    }
}
