use super::*;
use mdshared_app::update::sha256_hex;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const ROLE: &str = "MDMIX_TEST_COPIED_UPDATE";
const TEST: &str = "update::tests::copied_install::a_running_copy_updates_both_executables";
const BASE: &str = "https://example.com/mdmix/";
const MARKER: &[u8] = b"mdmix updater test replacement";

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = retry_remove(|| fs::remove_dir_all(&self.0));
    }
}

fn retry_remove(mut remove: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        match remove() {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) if Instant::now() >= until => return Err(error),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

#[test]
fn a_running_copy_updates_both_executables() {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap();
    match std::env::var(ROLE).as_deref() {
        Ok("companion") => {
            fs::write(dir.join("companion-ready"), []).unwrap();
            let _ = std::io::stdin().read(&mut [0]);
            return;
        }
        Ok("updated") => {
            assert!(fs::read(exe).unwrap().ends_with(MARKER));
            return;
        }
        Ok("solo") => {
            let app = configuration();
            assert!(app.engine.is_none());
            let files = updater::installed_files(&app).unwrap();
            assert!(files.engine.is_none());
            let installation = Installation::from_files(
                app,
                files,
                exe.clone(),
                Some(dir.join("update-files.txt")),
            )
            .unwrap();
            let mut bytes = fs::read(&exe).unwrap();
            bytes.extend_from_slice(MARKER);
            let manifest = format!(
                "manifest: 1\nversion: 9999.0.0\n\
                windows-x86_64.asset: g6-gui.exe\n\
                windows-x86_64.url: {BASE}g6-gui.exe\n\
                windows-x86_64.sha256: {hash}\n\
                windows-x86_64.engine.url: {BASE}g6.exe\n\
                windows-x86_64.engine.sha256: {hash}\n",
                hash = sha256_hex(&bytes),
            );
            let result = updater::offer(&app, manifest.as_bytes(), &app.current_version())
                .unwrap()
                .unwrap();
            assert!(result.engine.is_none());
            installation.before_download().unwrap();
            let companion = dir.join("g6.exe");
            let ready = Payload::download(result.clone(), &|_, _, _| {
                fs::copy(&exe, &companion).unwrap();
                Ok(bytes.clone())
            })
            .unwrap();
            assert!(matches!(
                installation.swap(ready),
                Err(InstallError::InstallationChanged)
            ));
            retry_remove(|| fs::remove_file(&companion)).unwrap();
            let ready = Payload::download(result, &|_, _, _| Ok(bytes.clone())).unwrap();
            installation.swap(ready).unwrap();
            assert!(fs::read(&exe).unwrap().ends_with(MARKER));
            assert!(!companion.exists());
            return;
        }
        Ok("install") => {
            copied_install(dir);
            return;
        }
        _ => {}
    }

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch = std::env::temp_dir().join(format!(
        "mdmix-update-test-İ-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir(&scratch).unwrap();
    let cleanup = Scratch(scratch);
    let scratch = &cleanup.0;
    let app = scratch.join("g6-gui.exe");
    let cli = scratch.join("g6.exe");
    fs::copy(&exe, &app).unwrap();
    assert!(child(&app, "solo").status().unwrap().success());
    retry_remove(|| fs::remove_file(scratch.join("g6-gui.exe.old"))).unwrap();
    fs::copy(&exe, &app).unwrap();
    fs::copy(&exe, &cli).unwrap();
    let output = child(&app, "install").output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(fs::read(&app).unwrap().ends_with(MARKER));
    assert!(fs::read(&cli).unwrap().ends_with(MARKER));
    for binary in [&app, &cli] {
        assert!(child(binary, "updated").status().unwrap().success());
    }
}

fn child(exe: &Path, role: &str) -> Command {
    let mut command = Command::new(exe);
    command
        .args(["--exact", TEST, "--nocapture"])
        .env(ROLE, role);
    command
}

fn copied_install(dir: &Path) {
    let app = updater::App {
        manifest_url: "https://example.com/mdmix/manifest.txt",
        manifest_env: "MDMIX_TEST_UNUSED_MANIFEST",
        ..configuration()
    };
    assert_eq!(app.engine, Some("g6"));
    let files = updater::installed_files(&app).unwrap();
    let target = dir.join("g6-gui.exe");
    let companion = dir.join("g6.exe");
    assert!(windows::matches_install(&target, dir));
    assert!(!windows::matches_install(&target, dir.parent().unwrap()));
    let normal = format!("{}\\", dir.display());
    let verbatim = format!("{}\\", dir.canonicalize().unwrap().display());
    assert!(super::super::windows::normalized_directory(Path::new(&normal)).is_some());
    assert_eq!(
        super::super::windows::normalized_directory(Path::new(&normal)),
        super::super::windows::normalized_directory(Path::new(&verbatim)),
    );
    assert_eq!(files.app, target);
    assert_eq!(files.engine.as_ref(), Some(&companion));
    let installation = Installation::from_files(
        app,
        files,
        target.clone(),
        Some(dir.join("update-files.txt")),
    )
    .unwrap();
    let payload = fs::read(&target).unwrap();
    let mut newer = payload.clone();
    newer.extend_from_slice(MARKER);
    let version = "9999.0.0";
    let hash = sha256_hex(&newer);
    let size = newer.len();
    let manifest = format!(
        "manifest: 1\nversion: {version}\n\
        windows-x86_64.asset: g6-gui.exe\n\
        windows-x86_64.url: {BASE}g6-gui.exe\n\
        windows-x86_64.sha256: {hash}\n\
        windows-x86_64.size: {size}\n\
        windows-x86_64.engine.url: {BASE}g6.exe\n\
        windows-x86_64.engine.sha256: {hash}\n"
    );
    let fetch = |url: &str, cap: usize, _: Duration| {
        let bytes = match url.strip_prefix(BASE) {
            Some("manifest.txt") => manifest.as_bytes(),
            Some("g6.exe" | "g6-gui.exe") => newer.as_slice(),
            _ => return Err("unexpected URL".into()),
        };
        assert!(bytes.len() <= cap);
        Ok(bytes.to_vec())
    };
    let update = updater::check(&app, &fetch).unwrap().unwrap();
    assert_eq!(update.version, Version::parse(version).unwrap());
    let corrupt = |url: &str, cap, timeout| {
        if url.ends_with("/g6.exe") {
            return Ok(payload.clone());
        }
        fetch(url, cap, timeout)
    };
    assert!(Payload::download(update.clone(), &corrupt).is_err());
    assert_eq!(fs::read(&target).unwrap(), payload);
    assert_eq!(fs::read(&companion).unwrap(), payload);
    assert!(!dir.join("g6-gui.exe.new").exists());

    installation.before_download().unwrap();
    let verified = Payload::download(update.clone(), &fetch).unwrap();
    let foreign = dir.join("g6-gui.exe.new");
    fs::write(&foreign, b"personal file").unwrap();
    assert!(matches!(
        installation.swap(verified),
        Err(InstallError::Failed(ref why)) if why == super::super::FOREIGN_FILE
    ));
    assert_eq!(fs::read(&foreign).unwrap(), b"personal file");
    assert_eq!(fs::read(&target).unwrap(), payload);
    assert_eq!(fs::read(&companion).unwrap(), payload);
    fs::remove_file(foreign).unwrap();

    let temporary_note = dir.join(format!("update-files.{}.tmp", std::process::id()));
    fs::write(&temporary_note, b"personal note").unwrap();
    let verified = Payload::download(update.clone(), &fetch).unwrap();
    assert!(matches!(
        installation.swap(verified),
        Err(InstallError::Failed(ref why)) if why == super::super::UPDATE_RECORD
    ));
    assert_eq!(fs::read(&temporary_note).unwrap(), b"personal note");
    assert_eq!(fs::read(&target).unwrap(), payload);
    assert_eq!(fs::read(&companion).unwrap(), payload);
    fs::remove_file(temporary_note).unwrap();

    installation.before_download().unwrap();
    let verified = Payload::download(update.clone(), &fetch).unwrap();
    let mut locked = child(&companion, "companion")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !dir.join("companion-ready").is_file() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let ready = dir.join("companion-ready").is_file();
    let refused = installation.swap(verified);
    // EOF releases the test child before any assertion can panic.
    drop(locked.stdin.take());
    assert!(locked.wait().unwrap().success());
    assert!(ready);
    assert!(matches!(refused, Err(InstallError::Failed(ref why)) if why == CLI_LOCKED));
    assert_eq!(fs::read(&target).unwrap(), payload);
    assert_eq!(fs::read(&companion).unwrap(), payload);

    let verified = Payload::download(update.clone(), &fetch).unwrap();
    retry_remove(|| fs::remove_file(&companion)).unwrap();
    assert!(matches!(
        installation.swap(verified),
        Err(InstallError::InstallationChanged)
    ));
    fs::write(&companion, &payload).unwrap();

    // Simulate a CLI retired by the previous swap. Denying delete on its handle
    // is enough to exercise the Windows failure without a timed child process.
    use std::os::windows::fs::OpenOptionsExt;
    let retired = dir.join("g6.exe.old");
    let note = installation.leftovers.snapshot().unwrap();
    installation
        .leftovers
        .install_recorded(note, |error| panic!("{error}"), || Ok(()))
        .unwrap();
    fs::rename(&companion, &retired).unwrap();
    fs::write(&companion, &payload).unwrap();
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(1 | 2) // FILE_SHARE_READ | FILE_SHARE_WRITE
        .open(&retired)
        .unwrap();
    let verified = Payload::download(update.clone(), &fetch).unwrap();
    assert!(matches!(
        installation.swap(verified),
        Err(InstallError::Failed(ref why)) if why == CLI_LOCKED
    ));
    assert_eq!(fs::read(&target).unwrap(), payload);
    assert_eq!(fs::read(&companion).unwrap(), payload);
    assert_eq!(fs::read(&retired).unwrap(), payload);
    assert!(!dir.join("g6-gui.exe.old").exists());
    drop(held);

    installation
        .swap(Payload::download(update, &fetch).unwrap())
        .unwrap();
    assert_eq!(fs::read(&target).unwrap(), newer);
    assert_eq!(fs::read(&companion).unwrap(), newer);
}
