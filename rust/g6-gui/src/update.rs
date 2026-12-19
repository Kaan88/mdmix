//! The release channel, eligibility, and the update state shared by the loop and renderer.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use mdshared_app::bundle::{self, Blocker};
use mdshared_app::update::{Platform, Version};
use mdshared_app::updater::{self, Fetch, Guarded, InstallError, Offer};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES: &str = "https://github.com/Kaan88/mdmix/releases";
pub const APP: updater::App = updater::App {
    name: crate::APP_NAME,
    version: VERSION,
    manifest_url: "https://github.com/Kaan88/mdmix/releases/latest/download/mdmix-update.txt",
    manifest_env: "MDMIX_UPDATE_MANIFEST",
    engine: None,
    extras: &[],
    uninstall_key: None,
};
pub const FIRST_CHECK: Duration = Duration::from_secs(2);
const DAY: u64 = 24 * 60 * 60;
pub const UNCHECKED: &str = "No check this session.";
pub const CHECK_FAILED: &str = "Could not check for updates. Try again in a moment.";

pub fn fetch(url: &str, limit: usize, timeout: Duration) -> Result<Vec<u8>, String> {
    mdshared_fetch::fetch_file(crate::APP_NAME, url, limit, timeout)
}

pub fn configuration() -> updater::App {
    #[cfg(windows)]
    if let Ok(exe) = std::env::current_exe()
        && windows::has_companion(&exe)
    {
        return updater::App {
            engine: Some("g6"),
            ..APP
        };
    }
    APP
}

pub fn check(app: &updater::App, fetch: Fetch<'_>) -> Result<Option<Offer>, String> {
    updater::check(app, fetch)
}

#[derive(Clone)]
pub struct Installation {
    session: Guarded,
    app: updater::App,
    target: PathBuf,
    #[cfg(windows)]
    companion: Option<PathBuf>,
}

impl Installation {
    pub fn open(app: updater::App) -> Result<Self, &'static str> {
        let platform = Platform::current();
        let files = updater::installed_files(&app).ok_or_else(|| {
            unavailable(
                platform,
                bundle::running_blocker(),
                std::env::var_os("APPIMAGE").is_some(),
            )
        })?;
        #[cfg(windows)]
        if !files.app.parent().is_some_and(windows::writable) {
            return Err(WINDOWS_PROTECTED);
        }
        let target = mdshared_app::relaunch::target(Some(&files)).ok_or(CHANGED)?;
        // Don't change the Installed Apps entry of a different copy on this computer.
        #[cfg(windows)]
        let app = updater::App {
            uninstall_key: windows::uninstall_key(&files.app),
            ..app
        };
        Self::from_files(app, files, target).map_err(|_| CHANGED)
    }

    fn from_files(
        app: updater::App,
        files: updater::Files,
        target: PathBuf,
    ) -> Result<Self, InstallError> {
        #[cfg(windows)]
        let companion = files.engine.clone();
        let session = Guarded::new(app, files)?;
        Ok(Self {
            session,
            app,
            target,
            #[cfg(windows)]
            companion,
        })
    }

    pub fn target(&self) -> PathBuf {
        self.target.clone()
    }

    pub fn maintain(&self) {
        self.session.clean_up();
        updater::record_version(&self.app, &self.app.current_version());
        // No companion recovery here: only Update may download or replace an executable.
    }

    pub fn install(&self, offer: &Offer, fetch: Fetch<'_>) -> Result<(), InstallError> {
        #[cfg(not(windows))]
        {
            self.session.install(offer, fetch)
        }
        #[cfg(windows)]
        {
            self.install_windows(offer, fetch)
        }
    }

    #[cfg(windows)]
    fn install_windows(&self, offer: &Offer, fetch: Fetch<'_>) -> Result<(), InstallError> {
        let held = std::cell::RefCell::new(None);
        if let Some(companion) = &self.companion {
            drop(windows::reserve_companion(companion)?);
        } else if windows::has_companion(&self.target) {
            return Err(InstallError::InstallationChanged);
        }
        self.session.install(offer, &|url, cap, timeout| {
            let bytes = fetch(url, cap, timeout)?;
            // On Windows the toolkit can rename some running images. mdmix requires the
            // companion to be closed. Reserve it after its download and through the swap.
            if let Some(companion) = &self.companion
                && offer
                    .engine
                    .as_ref()
                    .is_some_and(|engine| engine.url == url)
            {
                *held.borrow_mut() =
                    Some(windows::reserve_companion(companion).map_err(|e| e.to_string())?);
            }
            Ok(bytes)
        })
    }
}

pub const WINDOWS_PROTECTED: &str = "This folder is protected. Run the current Setup to update it.";
pub const CHANGED: &str = "This installation changed. Close and reopen mdmix to update.";
pub const CLI_LOCKED: &str = "Close any running g6 command and try again.";

fn unavailable(platform: Option<Platform>, blocker: Option<Blocker>, image: bool) -> &'static str {
    match platform {
        Some(Platform::WindowsX64) => "Run an installed copy or extract the Windows zip to update.",
        Some(Platform::MacArm64 | Platform::MacX64) => match blocker {
            Some(Blocker::Translocated) => {
                "Move mdmix to Applications because macOS is running it from a temporary location."
            }
            Some(Blocker::ReadOnlyVolume) => {
                "Copy mdmix to Applications because this copy is on a read-only disk."
            }
            Some(Blocker::FolderNotWritable) => {
                "This folder is protected. Replace mdmix from the DMG."
            }
            _ => "Open mdmix from its app bundle to update.",
        },
        Some(Platform::LinuxX64) if image => {
            "This AppImage or its folder cannot be updated in place."
        }
        Some(Platform::LinuxX64) => {
            "This copy needs a manual update because it runs outside an AppImage."
        }
        None => "This platform needs a manual update.",
    }
}

pub fn install_error(error: &InstallError) -> &'static str {
    match error {
        InstallError::Busy => "Another mdmix is installing an update. Try again in a moment.",
        InstallError::InstallerRequired => WINDOWS_PROTECTED,
        InstallError::InstallationChanged => CHANGED,
        InstallError::Failed(why) if why == CLI_LOCKED => CLI_LOCKED,
        InstallError::Failed(why)
            if why.to_ascii_lowercase().contains("hash")
                || why.contains("SHA-256")
                || why.contains("size") =>
        {
            "The download did not match the release. Try again in a moment."
        }
        _ => {
            "Could not download or replace the update. Check your connection and close any running g6 command."
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Ready,
    Preparing,
    Installing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    Install,
    Later,
    Releases,
}

pub struct State {
    pub phase: Phase,
    pub checking: bool,
    manual: bool,
    next_check: Instant,
    checked_this_run: bool,
    offer: Option<Offer>,
    dismissed: Vec<Version>,
    pub result: String,
    pub error: Option<&'static str>,
}

impl State {
    pub fn new(now: Instant) -> Self {
        Self {
            phase: Phase::Ready,
            checking: false,
            manual: false,
            next_check: now + FIRST_CHECK,
            checked_this_run: false,
            offer: None,
            dismissed: Vec::new(),
            result: UNCHECKED.into(),
            error: None,
        }
    }

    pub fn busy(&self) -> bool {
        self.phase != Phase::Ready
    }

    pub fn deadline(&self, enabled: bool) -> Option<Instant> {
        (enabled && !self.checking && !self.busy()).then_some(self.next_check)
    }

    pub fn due(&mut self, now: Instant, enabled: bool, last: u64, wall: u64) -> bool {
        if self.deadline(enabled).is_none_or(|at| now < at) {
            return false;
        }
        // check_due at this toolkit pin opts in to each launch. Add the daily interval
        // for a process that keeps running. A backwards clock must not postpone it forever.
        if self.checked_this_run && wall >= last && wall - last < DAY {
            self.next_check = now + Duration::from_secs(DAY - (wall - last));
            return false;
        }
        updater::check_due(enabled, true, last, wall)
    }

    pub fn begin_check(&mut self, manual: bool) -> bool {
        if self.busy() {
            return false;
        }
        self.manual |= manual;
        if self.checking {
            return false;
        }
        self.checking = true;
        self.result = "Checking…".into();
        true
    }

    /// Returns an optional toast for a person who pressed Check now.
    pub fn checked(
        &mut self,
        answer: Result<Option<Offer>, String>,
        now: Instant,
        enabled: bool,
    ) -> Option<String> {
        self.checking = false;
        self.checked_this_run = true;
        self.next_check = now + Duration::from_secs(DAY);
        let manual = std::mem::take(&mut self.manual);
        if !manual && !enabled {
            self.result = "Automatic checks are off.".into();
            return None;
        }
        self.result = match answer {
            Ok(Some(offer)) => {
                let version = &offer.version;
                let text = format!("mdmix {version} is available.");
                if self
                    .offer
                    .as_ref()
                    .is_none_or(|old| old.version != *version)
                {
                    self.error = None;
                }
                self.offer = Some(offer);
                text
            }
            Ok(None) => {
                self.offer = None;
                self.error = None;
                format!("mdmix {VERSION} is up to date.")
            }
            Err(_) => CHECK_FAILED.into(),
        };
        manual.then(|| self.result.clone())
    }

    pub fn visible_offer(&self) -> Option<&Offer> {
        self.offer
            .as_ref()
            .filter(|o| !self.dismissed.contains(&o.version))
    }

    pub fn later(&mut self) {
        if !self.busy()
            && let Some(o) = self.visible_offer()
        {
            self.dismissed.push(o.version.clone());
        }
    }

    pub fn prepare(&mut self) -> bool {
        if self.busy() || self.checking || self.visible_offer().is_none() {
            return false;
        }
        self.error = None;
        self.phase = Phase::Preparing;
        true
    }

    pub fn start_install(&mut self) -> Option<Offer> {
        if self.phase != Phase::Preparing {
            return None;
        }
        self.phase = Phase::Installing;
        self.offer.clone()
    }

    pub fn failed(&mut self, message: &'static str) {
        self.phase = Phase::Ready;
        self.error = Some(message);
    }
}

#[cfg(test)]
mod tests;
pub mod view;
#[cfg(windows)]
mod windows;
