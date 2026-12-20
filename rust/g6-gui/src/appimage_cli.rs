use std::env;
use std::ffi::{OsStr, OsString};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// How many arguments to drop before passing the rest to g6. The link name takes precedence,
/// as it did with the AppRun script.
fn cli_skip(runtime_argv0: Option<&OsStr>, first: Option<&OsStr>) -> Option<usize> {
    if runtime_argv0.and_then(|name| Path::new(name).file_name()) == Some(OsStr::new("g6")) {
        Some(0)
    } else if first == Some(OsStr::new("--cli")) {
        Some(1)
    } else {
        None
    }
}

pub(crate) fn dispatch() -> Option<ExitCode> {
    let mut argv = env::args_os();
    let invoked = argv.next();
    let mut args = argv.peekable();
    let exe = env::current_exe().ok()?;
    let (cli, skip) = cli_target(
        &exe,
        env::var_os("APPDIR").as_deref(),
        env::var_os("ARGV0").as_deref(),
        invoked.as_deref(),
        args.peek().map(OsString::as_os_str),
    )?;
    let error = Command::new(&cli).args(args.skip(skip)).exec();
    eprintln!("g6-gui: could not start {}: {error}", cli.display());
    // exec returns only on failure. Otherwise the CLI supplies the process exit status.
    Some(ExitCode::from(
        if error.kind() == std::io::ErrorKind::NotFound {
            127
        } else {
            126
        },
    ))
}

fn packed_app_dir(exe: &Path) -> Option<&Path> {
    let appdir = exe.ancestors().nth(4)?;
    (exe.strip_prefix(appdir).ok()? == Path::new("usr/lib/mdmix/g6-gui")
        && appdir.join("AppRun").canonicalize().ok()? == exe)
        .then_some(appdir)
}

fn runtime_matches(appdir: &Path, runtime_dir: Option<&OsStr>) -> bool {
    runtime_dir
        .and_then(|dir| Path::new(dir).canonicalize().ok())
        .is_some_and(|dir| dir == appdir)
}

pub(crate) fn launcher(
    exe: &Path,
    runtime_dir: Option<&OsStr>,
    image: Option<&OsStr>,
) -> Option<PathBuf> {
    if !runtime_matches(packed_app_dir(exe)?, runtime_dir) {
        return None;
    }
    mdshared_app::appimage::path_from(image)
}

fn cli_target(
    exe: &Path,
    runtime_dir: Option<&OsStr>,
    runtime_argv0: Option<&OsStr>,
    invoked: Option<&OsStr>,
    first: Option<&OsStr>,
) -> Option<(PathBuf, usize)> {
    // The extracted AppDir works even without the runtime's environment.
    let appdir = packed_app_dir(exe)?;
    // An unrelated parent AppImage may have exported these variables.
    let name = if runtime_matches(appdir, runtime_dir) {
        runtime_argv0.or(invoked)
    } else {
        invoked
    };
    Some((exe.with_file_name("g6"), cli_skip(name, first)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_link_forwards_every_argument() {
        for name in ["g6", "/some/bin/g6"] {
            assert_eq!(cli_skip(Some(name.as_ref()), None), Some(0));
            assert_eq!(
                cli_skip(Some(name.as_ref()), Some("--cli".as_ref())),
                Some(0)
            );
        }
    }

    #[test]
    fn cli_flag_is_consumed_only_as_the_first_argument() {
        let image = Some(OsStr::new("/some/bin/mdmix.AppImage"));
        assert_eq!(cli_skip(image, Some("--cli".as_ref())), Some(1));
        assert_eq!(cli_skip(image, Some("--tray".as_ref())), None);
        assert_eq!(cli_skip(image, None), None);
        assert_eq!(cli_skip(Some("other-g6".as_ref()), None), None);
        assert_eq!(cli_skip(None, None), None);
    }

    #[test]
    fn extracted_entry_dispatches_without_environment_and_plain_builds_do_not() {
        use std::fs;
        use std::os::unix::fs::symlink;
        let dir = env::temp_dir().join(format!("mdmix-appdir-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let exe = dir.join("usr/lib/mdmix/g6-gui");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, []).unwrap();
        let plain = dir.join("g6-gui");
        fs::write(&plain, []).unwrap();
        assert!(cli_target(&exe, None, None, None, Some("--cli".as_ref())).is_none());
        symlink("usr/lib/mdmix/g6-gui", dir.join("AppRun")).unwrap();
        let image = dir.join("mdmix.AppImage");
        fs::write(&image, []).unwrap();
        assert_eq!(
            launcher(&exe, Some(dir.as_os_str()), Some(image.as_os_str())),
            Some(image.clone())
        );
        assert!(launcher(&plain, Some(dir.as_os_str()), Some(image.as_os_str())).is_none());
        assert!(launcher(&exe, Some("/tmp".as_ref()), Some(image.as_os_str())).is_none());
        let cli = exe.with_file_name("g6");
        assert_eq!(
            cli_target(&exe, None, None, None, Some("--cli".as_ref())),
            Some((cli.clone(), 1))
        );
        assert_eq!(
            cli_target(&exe, None, None, Some("/tmp/g6".as_ref()), None),
            Some((cli.clone(), 0))
        );
        assert_eq!(
            cli_target(
                &exe,
                Some(dir.as_os_str()),
                Some("/tmp/g6".as_ref()),
                None,
                None
            ),
            Some((cli, 0))
        );
        assert!(
            cli_target(
                &exe,
                Some("/tmp".as_ref()),
                Some("g6".as_ref()),
                Some("AppRun".as_ref()),
                None
            )
            .is_none()
        );
        assert!(
            cli_target(
                &plain,
                Some(dir.as_os_str()),
                Some("g6".as_ref()),
                None,
                Some("--cli".as_ref())
            )
            .is_none()
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
