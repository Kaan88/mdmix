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
    let appdir = PathBuf::from(env::var_os("APPDIR")?);
    let mut args = env::args_os().skip(1).peekable();
    let skip = cli_skip(
        env::var_os("ARGV0").as_deref(),
        args.peek().map(OsString::as_os_str),
    )?;
    let exe = env::current_exe().ok()?;
    // A normal binary can inherit the AppImage environment from a parent. Only dispatch
    // when this executable is the AppDir's entry point.
    if appdir.join("AppRun").canonicalize().ok()? != exe {
        return None;
    }
    let cli = exe.with_file_name("g6");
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
}
