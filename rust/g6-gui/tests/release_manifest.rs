use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use mdshared_app::update::{Platform, UpdateManifest, Version, verify_sha256_file};

const RELEASES: &str = "https://github.com/Kaan88/mdmix/releases";
const VERSION: &str = env!("CARGO_PKG_VERSION");

struct Fixtures(PathBuf);

impl Drop for Fixtures {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn generated_manifests_describe_the_release_payloads() {
    if let Some(dir) = std::env::var_os("MDMIX_RELEASE_DIR") {
        check_release(Path::new(&dir));
        return;
    }

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("mdmix-manifest-{}-{nonce}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let fixtures = Fixtures(dir);
    let out = &fixtures.0;
    for name in [
        "g6-gui.exe".to_string(),
        "g6.exe".to_string(),
        format!("mdmix-{VERSION}-linux-x86_64.AppImage"),
        format!("mdmix-{VERSION}-macos-universal.zip"),
    ] {
        fs::write(out.join(&name), &name).unwrap();
    }
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/write-update-manifests.py");
    let python = if cfg!(windows) { "python" } else { "python3" };
    let generate = || {
        let mut command = Command::new(python);
        command.arg(&script).arg(out);
        command
    };
    assert!(generate().status().unwrap().success());
    assert!(generate().arg("--check").status().unwrap().success());
    check_release(out);

    // Changing only the companion must invalidate the generated manifest, too.
    fs::write(out.join("g6.exe"), b"z6.exe").unwrap();
    assert!(!generate().arg("--check").output().unwrap().status.success());

    for name in [
        format!("mdmix-{VERSION}-windows-x64-setup.exe"),
        format!("mdmix-{VERSION}-windows-x64.zip"),
        format!("mdmix-{VERSION}-macos.dmg"),
        format!("mdmix-{VERSION}-linux-x64.tar.gz"),
        "50-soundblaster-x-g6.rules".into(),
        "INSTALL-udev.txt".into(),
        "SHA256SUMS.txt".into(),
    ] {
        fs::write(out.join(name), b"fixture").unwrap();
    }
    let check_assets = || generate().arg("--check-assets").output().unwrap();
    let complete = check_assets();
    assert!(
        complete.status.success(),
        "{}",
        String::from_utf8_lossy(&complete.stderr)
    );
    fs::write(out.join("extra.txt"), []).unwrap();
    let extra = check_assets();
    assert!(!extra.status.success());
    assert!(String::from_utf8_lossy(&extra.stderr).contains("extra.txt"));
    fs::remove_file(out.join("extra.txt")).unwrap();
    fs::remove_file(out.join("INSTALL-udev.txt")).unwrap();
    let missing = check_assets();
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("INSTALL-udev.txt"));
}

fn check_release(dir: &Path) {
    let read = |name| {
        let manifest = UpdateManifest::parse(&fs::read(dir.join(name)).unwrap()).unwrap();
        assert_eq!(manifest.version, Version::parse(VERSION).unwrap());
        manifest
    };
    let main = read("mdmix-update.txt");
    let mac = read("mdmix-update-macos.txt");
    let base = format!("{RELEASES}/download/v{VERSION}");
    for (platform, filename, manifest, other) in [
        (Platform::WindowsX64, "g6-gui.exe".to_owned(), &main, &mac),
        (
            Platform::LinuxX64,
            format!("mdmix-{VERSION}-linux-x86_64.AppImage"),
            &main,
            &mac,
        ),
        (
            Platform::MacArm64,
            format!("mdmix-{VERSION}-macos-universal.zip"),
            &mac,
            &main,
        ),
        (
            Platform::MacX64,
            format!("mdmix-{VERSION}-macos-universal.zip"),
            &mac,
            &main,
        ),
    ] {
        assert!(other.asset(platform).is_none());
        let asset = manifest.asset(platform).unwrap();
        assert_eq!(asset.name, filename);
        assert_eq!(asset.url, format!("{base}/{filename}"));
        let file = dir.join(filename);
        assert_eq!(asset.size(), Some(fs::metadata(&file).unwrap().len()));
        assert!(verify_sha256_file(&file, &asset.sha256).unwrap());
        assert!(asset.extras.is_empty());
        if platform == Platform::WindowsX64 {
            let engine = asset.engine.as_ref().unwrap();
            assert_eq!(engine.url, format!("{base}/g6.exe"));
            assert!(verify_sha256_file(&dir.join("g6.exe"), &engine.sha256).unwrap());
        } else {
            assert!(asset.engine.is_none());
        }
    }
}
