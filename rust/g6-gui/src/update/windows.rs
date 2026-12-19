use std::fs::{OpenOptions, remove_file};
use std::io::ErrorKind;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use mdshared_app::updater::InstallError;

const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{E6987463-1EB4-4632-8AD3-F59A4EEA153F}_is1";

pub(super) fn uninstall_key(exe: &Path) -> Option<&'static str> {
    let system = std::env::var_os("SystemRoot").map(std::path::PathBuf::from)?;
    if !system.is_absolute() {
        return None;
    }
    let result = Command::new(system.join("System32/reg.exe"))
        .args(["query", KEY, "/v", "InstallLocation", "/reg:64"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output()
        .ok()?;
    if !result.status.success() {
        return None;
    }
    let text = String::from_utf8(result.stdout).ok()?;
    let installed = text.lines().find_map(|line| {
        let rest = line
            .trim_start()
            .strip_prefix("InstallLocation")?
            .trim_start();
        let value = rest.strip_prefix("REG_SZ")?.trim();
        normalized_directory(Path::new(value))
    })?;
    (normalized_directory(exe.parent()?)? == installed).then_some(KEY)
}

pub(super) fn normalized_directory(path: &Path) -> Option<PathBuf> {
    // Components drop trailing separators. Canonicalize both normal and verbatim paths
    // to Windows' final absolute path before comparing the install locations.
    path.components().collect::<PathBuf>().canonicalize().ok()
}

pub(super) fn has_companion(exe: &Path) -> bool {
    exe.with_file_name("g6.exe")
        .symlink_metadata()
        .is_ok_and(|m| m.is_file())
}

pub(super) fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".mdmix-update-test-{}", std::process::id()));
    let Ok(file) = OpenOptions::new().write(true).create_new(true).open(&probe) else {
        return false;
    };
    drop(file);
    remove_file(probe).is_ok()
}

pub(super) fn reserve_companion(path: &Path) -> Result<std::fs::File, InstallError> {
    use std::os::windows::fs::OpenOptionsExt;

    // Write access conflicts with a mapped executable. Allow the updater to rename
    // the old file while refusing another program's attempt to open it for execution.
    const SHARE_DELETE: u32 = 4;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    match OpenOptions::new()
        .write(true)
        .share_mode(SHARE_DELETE)
        .custom_flags(OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => Ok(file),
        Err(e) if e.kind() == ErrorKind::NotFound => Err(InstallError::InstallationChanged),
        Err(_) => Err(InstallError::Failed(super::CLI_LOCKED.into())),
    }
}
