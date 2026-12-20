use std::fs::{Metadata, OpenOptions};
use std::io::ErrorKind;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use mdshared_app::updater::InstallError;

const SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{E6987463-1EB4-4632-8AD3-F59A4EEA153F}_is1";
const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{E6987463-1EB4-4632-8AD3-F59A4EEA153F}_is1";
const REPARSE_POINT: u32 = 0x400;

pub(super) fn uninstall_key(exe: &Path) -> Option<&'static str> {
    matches_install(exe, &g6_osaudio::install_location(SUBKEY, true)?).then_some(KEY)
}

pub(super) fn protected_reason(exe: &Path) -> &'static str {
    if [true, false].into_iter().any(|per_user| {
        g6_osaudio::install_location(SUBKEY, per_user).is_some_and(|dir| matches_install(exe, &dir))
    }) {
        super::SETUP_REQUIRED
    } else {
        super::WINDOWS_PROTECTED
    }
}

pub(super) fn matches_install(exe: &Path, installed: &Path) -> bool {
    exe.parent()
        .and_then(normalized_directory)
        .zip(normalized_directory(installed))
        .is_some_and(|(running, listed)| running == listed)
}

pub(super) fn normalized_directory(path: &Path) -> Option<PathBuf> {
    path.components().collect::<PathBuf>().canonicalize().ok()
}

fn reparse(info: &Metadata) -> bool {
    info.file_attributes() & REPARSE_POINT != 0
}

pub(super) fn is_reparse(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|info| reparse(&info))
}

pub(super) fn has_companion(exe: &Path) -> bool {
    exe.with_file_name("g6.exe")
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && !reparse(&m))
}

pub(super) fn writable(dir: &Path) -> bool {
    const DELETE_ON_CLOSE: u32 = 0x0400_0000;
    let probe = dir.join(format!(".mdmix-update-test-{}", std::process::id()));
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(DELETE_ON_CLOSE)
        .open(probe)
        .is_ok()
}

pub(super) fn reserve_companion(path: &Path) -> Result<std::fs::File, InstallError> {
    const SHARE_DELETE: u32 = 4;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    if is_reparse(path) {
        return Err(InstallError::Failed(super::CLI_PLACEHOLDER.into()));
    }
    let file = OpenOptions::new()
        .write(true)
        .share_mode(SHARE_DELETE)
        .custom_flags(OPEN_REPARSE_POINT)
        .open(path)
        .map_err(reservation_error)?;
    if reparse(&file.metadata().map_err(reservation_error)?) {
        return Err(InstallError::Failed(super::CLI_PLACEHOLDER.into()));
    }
    Ok(file)
}

fn reservation_error(e: std::io::Error) -> InstallError {
    match e.raw_os_error() {
        // ERROR_SHARING_VIOLATION and ERROR_USER_MAPPED_FILE.
        Some(32 | 1224) => InstallError::Failed(super::CLI_LOCKED.into()),
        _ if e.kind() == ErrorKind::NotFound => InstallError::InstallationChanged,
        _ if e.kind() == ErrorKind::PermissionDenied => InstallError::InstallerRequired,
        _ => InstallError::Failed(e.to_string()),
    }
}
