//! The release channel, eligibility, and the update state shared by the loop and renderer.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use mdshared_app::bundle::{self, Blocker};
use mdshared_app::update::{Platform, Version, verify_sha256};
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
const CHECK_INTERVALS: [u64; 4] = [300, 900, 3600, DAY];
pub const UNCHECKED: &str = "No check this session.";
pub const CHECK_FAILED: &str = "Could not check for updates. Try again in a moment.";
pub const DOWNLOADING: &str = "Downloading and checking the update…";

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

/// No staging or installation locks during network I/O. Guarded verifies these bytes
/// again during the swap and takes ownership through its ordinary fetch interface.
pub struct Payload {
    offer: Offer,
    files: Vec<(String, Vec<u8>)>,
}

impl Payload {
    pub fn download(offer: Offer, fetch: Fetch<'_>) -> Result<Self, InstallError> {
        const LIMIT: usize = 128 * 1024 * 1024;
        let mut files = Vec::new();
        for download in std::iter::once(&offer.app).chain(&offer.engine) {
            let bytes = fetch(&download.url, LIMIT, Duration::from_secs(600))
                .map_err(InstallError::Failed)?;
            if bytes.len() > LIMIT
                || download
                    .size()
                    .is_some_and(|size| size != bytes.len() as u64)
                || !verify_sha256(&bytes, &download.sha256)
            {
                return Err(InstallError::Failed(
                    "The payload size or SHA-256 did not match.".into(),
                ));
            }
            files.push((download.url.clone(), bytes));
        }
        Ok(Self { offer, files })
    }
}

#[derive(Clone)]
pub struct Installation {
    session: Guarded,
    app: updater::App,
    target: PathBuf,
    leftovers: leftovers::Leftovers,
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
        {
            if windows::is_reparse(&files.app.with_file_name("g6.exe")) {
                return Err(CLI_PLACEHOLDER);
            }
            if !files.app.parent().is_some_and(windows::writable) {
                return Err(windows::protected_reason(&files.app));
            }
        }
        let target = mdshared_app::relaunch::target(Some(&files)).ok_or(CHANGED)?;
        // Don't change the Installed Apps entry of a different copy on this computer.
        #[cfg(windows)]
        let app = updater::App {
            uninstall_key: windows::uninstall_key(&files.app),
            ..app
        };
        let note = crate::prefs::Prefs::path().map(|path| path.with_file_name("update-files.txt"));
        Self::from_files(app, files, target, note).map_err(|_| CHANGED)
    }

    fn from_files(
        app: updater::App,
        files: updater::Files,
        target: PathBuf,
        note: Option<PathBuf>,
    ) -> Result<Self, InstallError> {
        #[cfg(windows)]
        let companion = files.engine.clone();
        let targets = std::iter::once(files.app.clone())
            .chain(files.engine.iter().cloned())
            .chain(files.extras.iter().cloned())
            .collect::<Vec<_>>();
        let session = Guarded::new(app, files)?;
        // Guarded resolves short names and parent aliases before choosing its staging paths.
        #[cfg(windows)]
        let targets = targets
            .into_iter()
            .map(std::fs::canonicalize)
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(|error| InstallError::Failed(error.to_string()))?;
        Ok(Self {
            session,
            app,
            target,
            leftovers: leftovers::Leftovers::new(note, targets),
            #[cfg(windows)]
            companion,
        })
    }

    pub fn target(&self) -> PathBuf {
        self.target.clone()
    }

    pub fn maintain(&self) {
        if let Err(error) = self.leftovers.maintain() {
            crate::log::append(&format!("update cleanup: {error}"));
        }
        updater::record_version(&self.app, &self.app.current_version());
        // No companion recovery here: only Update may download or replace an executable.
    }

    pub fn swap(&self, payload: Payload) -> Result<(), InstallError> {
        self.leftovers.check()?;
        let note_error = |error| {
            crate::log::append(&format!("could not record update files: {error}"));
            InstallError::Failed(UPDATE_RECORD.into())
        };
        // Fingerprint the current CLI before its reservation denies access to new readers.
        #[cfg(windows)]
        drop(self.reserve()?);
        let snapshot = self.leftovers.snapshot().map_err(|error| {
            crate::log::append(&format!("could not identify the installed files: {error}"));
            InstallError::InstallationChanged
        })?;
        #[cfg(windows)]
        let _held = self.reserve()?;
        self.leftovers.check()?;
        let files = std::cell::RefCell::new(payload.files);
        self.leftovers.install_recorded(snapshot, note_error, || {
            self.leftovers.clear_for_swap()?;
            self.session.install(&payload.offer, &|url, _, _| {
                if url == payload.offer.app.url {
                    self.leftovers
                        .require_clear()
                        .map_err(|error| match error {
                            InstallError::Failed(reason) => reason,
                            other => other.to_string(),
                        })?;
                }
                let mut files = files.borrow_mut();
                let index = files
                    .iter()
                    .position(|(name, _)| name == url)
                    .ok_or("The verified payload is missing.")?;
                Ok(files.swap_remove(index).1)
            })
        })
    }

    #[cfg(windows)]
    fn reserve(&self) -> Result<Option<std::fs::File>, InstallError> {
        if let Some(companion) = &self.companion {
            return windows::reserve_companion(companion).map(Some);
        }
        match self.target.with_file_name("g6.exe").symlink_metadata() {
            Ok(_) => Err(InstallError::InstallationChanged),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                Err(InstallError::InstallerRequired)
            }
            Err(e) => Err(InstallError::Failed(e.to_string())),
        }
    }

    pub fn before_download(&self) -> Result<(), InstallError> {
        self.leftovers.check()?;
        #[cfg(windows)]
        drop(self.reserve()?);
        Ok(())
    }

    pub fn error_message(&self, error: &InstallError) -> &'static str {
        #[cfg(windows)]
        if matches!(error, InstallError::InstallerRequired) {
            return windows::protected_reason(&self.target);
        }
        install_error(error)
    }
}

#[cfg(any(windows, test))]
pub const WINDOWS_PROTECTED: &str =
    "This folder is protected. Replace this copy with the current Windows zip.";
pub const SETUP_REQUIRED: &str =
    "This folder is protected. Quit mdmix and run the current Setup with the same install scope.";
pub const DRAIN_TIMEOUT: &str = "The update was cancelled: mdmix could not finish with the G6 in time. You can still use the window. The G6's controls come back once it is done.";
pub const DRAIN_FINISHED: &str =
    "The update was cancelled: mdmix could not finish with the G6 in time. You can try again.";
pub const CLI_PLACEHOLDER: &str = "Use a local, extracted copy of g6.exe before updating mdmix.";
pub const CHANGED: &str = "This installation changed. Close and reopen mdmix to update.";
pub const CLI_LOCKED: &str = "Close any running g6 command and try again.";
const FOREIGN_FILE: &str = "A file ending in .old, .new, .zip or .unzip is beside mdmix, from another copy or an interrupted update. Move it away, then try again.";
const FOREIGN_LOCK: &str = "An update lock file is beside mdmix. If no update is running, move the file ending in .update-lock away, then try again.";
const UPDATE_RECORD: &str = "Could not save the update record. Check that your mdmix settings folder is writable, or move its update-files away, then try again.";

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
        InstallError::InstallerRequired => "This copy needs a manual update.",
        InstallError::InstallationChanged => CHANGED,
        InstallError::Failed(why) if why == CLI_LOCKED => CLI_LOCKED,
        InstallError::Failed(why) if why == CLI_PLACEHOLDER => CLI_PLACEHOLDER,
        InstallError::Failed(why) if why == FOREIGN_FILE => FOREIGN_FILE,
        InstallError::Failed(why) if why == FOREIGN_LOCK => FOREIGN_LOCK,
        InstallError::Failed(why) if why == UPDATE_RECORD => UPDATE_RECORD,
        InstallError::Failed(why)
            if why.to_ascii_lowercase().contains("hash")
                || why.contains("SHA-256")
                || why.contains("size")
                || why.contains("bytes long")
                || why == "The verified payload is missing." =>
        {
            "The download was damaged. Try again."
        }
        InstallError::Failed(why)
            if why.contains("signature")
                || why.contains("identifier")
                || why.contains("another application")
                || why.contains("no bundle of this application") =>
        {
            "The downloaded app could not be verified. Use the current DMG to update mdmix."
        }
        InstallError::Failed(why) if why.contains("exchange application bundles") => {
            "This disk cannot safely replace the app bundle. Use the current DMG to update mdmix."
        }
        _ if cfg!(target_os = "macos") => {
            "Could not install the update. Check your connection and use the current DMG if the problem persists."
        }
        _ if cfg!(windows) => {
            "Could not install the update. Try again or use the Windows download page."
        }
        _ => {
            "Could not install the update. Check your connection and use the current AppImage if the problem persists."
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Ready,
    Downloading,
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
    retry: usize,
    scheduled: Option<(u64, u64, Instant)>,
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
            retry: 0,
            scheduled: None,
            offer: None,
            dismissed: Vec::new(),
            result: UNCHECKED.into(),
            error: None,
        }
    }

    pub fn busy(&self) -> bool {
        self.phase != Phase::Ready
    }

    pub fn blocks_input(&self) -> bool {
        matches!(self.phase, Phase::Preparing | Phase::Installing)
    }

    pub fn blocks_quit(&self) -> bool {
        self.phase == Phase::Installing
    }

    pub fn deadline(&self, enabled: bool) -> Option<Instant> {
        (enabled && !self.checking && !self.busy()).then_some(self.next_check)
    }

    pub fn due(&mut self, now: Instant, enabled: bool, last: u64, wall: u64) -> bool {
        if self.deadline(enabled).is_none() {
            return false;
        }
        let ready = if let Some((from, delay, fallback)) = self.scheduled {
            if wall < from {
                now >= fallback
            } else {
                wall - from >= delay
            }
        } else {
            now >= self.next_check
        };
        if !ready {
            if let Some((from, delay, fallback)) = self.scheduled {
                let left = if wall < from {
                    fallback.saturating_duration_since(now)
                } else {
                    Duration::from_secs(delay.saturating_sub(wall - from))
                };
                self.next_check = now + left.min(Duration::from_secs(3600));
            }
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
        self.checked_at(answer, now, updater::unix_now(), enabled)
    }

    pub fn checked_at(
        &mut self,
        answer: Result<Option<Offer>, String>,
        now: Instant,
        wall: u64,
        enabled: bool,
    ) -> Option<String> {
        self.checking = false;
        let delay = if answer.is_ok() {
            self.retry = 0;
            DAY
        } else {
            let delay = CHECK_INTERVALS[self.retry];
            self.retry = (self.retry + 1).min(CHECK_INTERVALS.len() - 1);
            delay
        };
        self.scheduled = Some((wall, delay, now + Duration::from_secs(delay)));
        self.next_check = now + Duration::from_secs(delay.min(3600));
        let manual = std::mem::take(&mut self.manual);
        if !manual && !enabled {
            self.result = "Automatic checks are off.".into();
            return None;
        }
        self.result = match answer {
            Ok(Some(offer)) => {
                let version = &offer.version;
                if manual {
                    self.dismissed.retain(|v| v != version);
                }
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

    pub fn begin_download(&mut self) -> Option<Offer> {
        if self.busy() || self.checking || self.visible_offer().is_none() {
            return None;
        }
        self.error = None;
        self.phase = Phase::Downloading;
        self.offer.clone()
    }

    pub fn failed(&mut self, message: &'static str) {
        self.phase = Phase::Ready;
        self.error = Some(message);
    }
}

mod leftovers;
#[cfg(test)]
mod tests;
pub mod view;
#[cfg(windows)]
mod windows;
