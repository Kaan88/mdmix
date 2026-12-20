//! An updater suffix alone says nothing about who put a file there.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use mdshared_app::update::{Sha256, sha256_hex};
use mdshared_app::updater::InstallError;

use super::{CLI_LOCKED, FOREIGN_FILE, FOREIGN_LOCK};

// 0.8.0 establishes this on-disk format. A change to the encoding or digest needs a
// new header, and future versions must retain readers and fingerprinting for old headers.
const NOTE_HEADER: &str = "mdmix-update-files: 2";

#[derive(Clone)]
pub(super) struct Leftovers {
    note: Option<PathBuf>,
    targets: Vec<PathBuf>,
}

type Records = BTreeMap<String, BTreeSet<String>>;

struct PendingNote<'a> {
    path: &'a Path,
    temp: PathBuf,
    published: bool,
}

impl PendingNote<'_> {
    fn publish(mut self) -> io::Result<()> {
        fs::rename(&self.temp, self.path)?;
        self.published = true;
        Ok(())
    }
}

impl Drop for PendingNote<'_> {
    fn drop(&mut self) {
        if !self.published {
            let _ = fs::remove_file(&self.temp);
        }
    }
}

impl Leftovers {
    pub(super) fn new(note: Option<PathBuf>, targets: Vec<PathBuf>) -> Self {
        Self { note, targets }
    }

    fn records(&self) -> io::Result<Records> {
        let Some(path) = &self.note else {
            return Ok(Records::new());
        };
        if !present(path)? {
            return Ok(Records::new());
        }
        if !plain(&path.symlink_metadata()?) {
            return Err(io::Error::other("the update record is not a regular file"));
        }
        let text = fs::read_to_string(path)?;
        let mut lines = text.lines();
        if lines.next() != Some(NOTE_HEADER) {
            return Err(io::Error::other(
                "the update record has an unrecognized header",
            ));
        }
        let is_digest =
            |text: &str| text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit());
        let mut records = Records::new();
        for line in lines {
            let (key, digests) = line
                .split_once(' ')
                .ok_or_else(|| io::Error::other("malformed update record"))?;
            let digests: BTreeSet<_> = digests
                .split_ascii_whitespace()
                .map(str::to_owned)
                .collect();
            if !is_digest(key) || digests.is_empty() || !digests.iter().all(|d| is_digest(d)) {
                return Err(io::Error::other("malformed update record"));
            }
            if records.insert(key.to_owned(), digests).is_some() {
                return Err(io::Error::other("duplicate entry in the update record"));
            }
        }
        Ok(records)
    }

    fn prepare(&self, records: &Records) -> io::Result<PendingNote<'_>> {
        let path = self
            .note
            .as_ref()
            .ok_or_else(|| io::Error::other("no settings path for the update record"))?;
        // Exclusively create our own temporary. A previous interruption or a user's
        // file at that name is left in place, including on a successful save.
        let dir = path.parent().expect("a record in the settings folder");
        fs::create_dir_all(dir)?;
        let temp = dir.join(format!("update-files.{}.tmp", std::process::id()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        let pending = PendingNote {
            path,
            temp,
            published: false,
        };
        let result = write_records(&mut file, records).and_then(|()| file.sync_all());
        drop(file);
        result.map(|()| pending)
    }

    /// Capture the copies that will be displaced, before the toolkit can touch the folder.
    /// The note never grants permission to remove a .new, .zip or .unzip by name.
    pub(super) fn snapshot(&self) -> io::Result<Vec<String>> {
        self.targets
            .iter()
            .map(|target| fingerprint(target))
            .collect()
    }

    fn record(&self, snapshot: Vec<String>) -> io::Result<PendingNote<'_>> {
        let mut records = self.records()?;
        // The preceding record stays published during the attempt, including if a
        // running process prevents removal of the older copy. A completed swap
        // publishes only the copies displaced by this attempt for these paths.
        for (target, digest) in self.targets.iter().zip(snapshot) {
            records.insert(key(target), BTreeSet::from([digest]));
        }
        self.prepare(&records)
    }

    pub(super) fn install_recorded(
        &self,
        snapshot: Vec<String>,
        note_error: impl FnOnce(io::Error) -> InstallError,
        install: impl FnOnce() -> Result<(), InstallError>,
    ) -> Result<(), InstallError> {
        // A crash before or during the swap leaves only an unpublished temporary. The
        // next start must never treat that candidate record as proof of ownership.
        let pending = self.record(snapshot).map_err(note_error)?;
        let result = install();
        if result.is_ok() {
            if let Err(error) = pending.publish() {
                // The swap already succeeded. Restart normally, leaving unproven backups alone.
                crate::log::append(&format!("could not publish update record: {error}"));
            }
        } else {
            drop(pending);
            if let Err(error) = self.forget_missing() {
                crate::log::append(&format!("could not prune update record: {error}"));
            }
        }
        result
    }

    fn forget_missing(&self) -> io::Result<()> {
        let mut records = self.records()?;
        let count = records.len();
        for target in &self.targets {
            if !present(&sibling(target, ".old"))? {
                records.remove(&key(target));
            }
        }
        self.save_pruned(&records, count)
    }

    pub(super) fn check(&self) -> Result<(), InstallError> {
        let records = self.records().unwrap_or_default();
        self.check_with(&records)
    }

    pub(super) fn require_clear(&self) -> Result<(), InstallError> {
        self.check_with(&Records::new())
    }

    fn check_with(&self, records: &Records) -> Result<(), InstallError> {
        for target in &self.targets {
            let suffixes: &[&str] = if target.extension().is_some_and(|ext| ext == "app") {
                // The pinned toolkit unlinks this lock by name when releasing it.
                let mut lock = std::ffi::OsString::from(".");
                lock.push(target.file_name().expect("the bundle has a name"));
                lock.push(".update-lock");
                if foreign_lock(&target.with_file_name(lock)).map_err(failed)? {
                    return Err(InstallError::Failed(FOREIGN_LOCK.into()));
                }
                &[".new", ".zip", ".unzip"]
            } else {
                &[".new"]
            };
            for suffix in suffixes {
                if present(&sibling(target, suffix)).map_err(failed)? {
                    return Err(foreign());
                }
            }
            let old = sibling(target, ".old");
            if present(&old).map_err(failed)? {
                let Some(expected) = records.get(&key(target)) else {
                    return Err(foreign());
                };
                let actual = fingerprint(&old).map_err(|error| retire_error(target, error))?;
                if !expected.contains(&actual) {
                    return Err(foreign());
                }
            }
        }
        Ok(())
    }

    pub(super) fn clear_for_swap(&self) -> Result<(), InstallError> {
        let records = self.records().map_err(failed)?;
        self.check_with(&records)?;
        // On Windows a locked retired CLI must be noticed before touching the GUI.
        for target in self.targets.iter().rev() {
            let old = sibling(target, ".old");
            if present(&old).map_err(failed)? {
                let actual = fingerprint(&old).map_err(|error| retire_error(target, error))?;
                if !records
                    .get(&key(target))
                    .is_some_and(|known| known.contains(&actual))
                {
                    return Err(foreign());
                }
                remove_copy(&old).map_err(|error| retire_error(target, error))?;
            }
        }
        Ok(())
    }

    pub(super) fn maintain(&self) -> io::Result<()> {
        let mut records = self.records()?;
        let count = records.len();
        for target in &self.targets {
            let target_key = key(target);
            let Some(expected) = records.get(&target_key) else {
                continue;
            };
            let old = sibling(target, ".old");
            if !present(&old)?
                || (present(target)?
                    && fingerprint(&old).is_ok_and(|actual| expected.contains(&actual))
                    && remove_copy(&old).is_ok())
            {
                records.remove(&target_key);
            }
        }
        self.save_pruned(&records, count)
    }

    fn save_pruned(&self, records: &Records, previous_count: usize) -> io::Result<()> {
        if records.len() != previous_count {
            if records.is_empty() {
                fs::remove_file(
                    self.note
                        .as_ref()
                        .expect("the records were read from a note"),
                )?;
            } else {
                self.prepare(records)?.publish()?;
            }
        }
        Ok(())
    }
}

fn write_records(out: &mut impl Write, records: &Records) -> io::Result<()> {
    writeln!(out, "{NOTE_HEADER}")?;
    for (target, digests) in records {
        write!(out, "{target}")?;
        for digest in digests {
            write!(out, " {digest}")?;
        }
        writeln!(out)?;
    }
    Ok(())
}

fn failed(error: io::Error) -> InstallError {
    InstallError::Failed(error.to_string())
}

fn retire_error(target: &Path, error: io::Error) -> InstallError {
    if cfg!(windows)
        && target
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("g6.exe"))
        && matches!(error.raw_os_error(), Some(5 | 32 | 1224))
    {
        return InstallError::Failed(CLI_LOCKED.into());
    }
    failed(error)
}

fn foreign() -> InstallError {
    InstallError::Failed(FOREIGN_FILE.into())
}

fn sibling(target: &Path, suffix: &str) -> PathBuf {
    let mut name = target.as_os_str().to_os_string();
    name.push(suffix);
    name.into()
}

fn key(target: &Path) -> String {
    // Include the entire installed path, even if it contains a newline or is not UTF-8.
    sha256_hex(&name_bytes(target.as_os_str()))
}

#[cfg(unix)]
fn name_bytes(name: &OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    name.as_bytes().to_vec()
}

#[cfg(windows)]
fn name_bytes(name: &OsStr) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    name.encode_wide().flat_map(u16::to_le_bytes).collect()
}

fn foreign_lock(path: &Path) -> io::Result<bool> {
    match path.symlink_metadata() {
        Ok(info) => Ok(!plain(&info) || info.len() != 0),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn present(path: &Path) -> io::Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn plain(info: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        if info.file_attributes() & REPARSE_POINT != 0 {
            return false;
        }
    }
    info.is_file()
}

fn fingerprint(path: &Path) -> io::Result<String> {
    let mut hash = Sha256::new();
    fingerprint_entry(path, &mut hash)?;
    Ok(final_digest(hash))
}

fn final_digest(hash: Sha256) -> String {
    sha256_hex(&hash.finish())
}

fn hash_directory(hash: &mut Sha256, children: u64) {
    hash.update(b"directory");
    hash.update(&children.to_le_bytes());
}

fn hash_name(hash: &mut Sha256, name: &[u8]) {
    hash.update(&(name.len() as u64).to_le_bytes());
    hash.update(name);
}

fn hash_file_header(hash: &mut Sha256, modified: SystemTime, len: u64) {
    hash.update(b"file");
    hash_time(hash, modified);
    hash.update(&len.to_le_bytes());
}

fn fingerprint_entry(path: &Path, hash: &mut Sha256) -> io::Result<()> {
    let info = path.symlink_metadata()?;
    // Exclude access time: reading and running the copy can change it. A rename can also
    // change the Unix change time. File identity and contents must otherwise match.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        hash.update(&info.dev().to_le_bytes());
        hash.update(&info.ino().to_le_bytes());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        hash.update(&info.creation_time().to_le_bytes());
        if info.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("an update copy is a reparse point"));
        }
    }
    if info.is_dir() {
        let mut children = fs::read_dir(path)?
            .map(|child| child.map(|child| (name_bytes(&child.file_name()), child.path())))
            .collect::<io::Result<Vec<_>>>()?;
        children.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        hash_directory(hash, children.len() as u64);
        for (name, child) in children {
            hash_name(hash, &name);
            fingerprint_entry(&child, hash)?;
        }
    } else if info.is_symlink() {
        let link = fs::read_link(path)?;
        let name = name_bytes(link.as_os_str());
        hash.update(b"link");
        hash_time(hash, info.modified()?);
        hash_name(hash, &name);
    } else if info.is_file() {
        hash_file_header(hash, info.modified()?, info.len());
        let mut file = File::open(path)?;
        let mut buffer = [0; 64 * 1024];
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            hash.update(&buffer[..count]);
        }
    } else {
        return Err(io::Error::other("an update copy is not a file or folder"));
    }
    Ok(())
}

fn hash_time(hash: &mut Sha256, modified: SystemTime) {
    let (before_epoch, offset) = match modified.duration_since(UNIX_EPOCH) {
        Ok(offset) => (0, offset),
        Err(error) => (1, error.duration()),
    };
    hash.update(&[before_epoch]);
    hash.update(&offset.as_secs().to_le_bytes());
    hash.update(&offset.subsec_nanos().to_le_bytes());
}

fn remove_copy(path: &Path) -> io::Result<()> {
    if path.symlink_metadata()?.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn format_two_record_matches_the_platform_fixture() {
        #[cfg(unix)]
        let (app, bundle, fixture) = (
            "/opt/mdmix/g6-gui",
            "/opt/mdmix/Example.app",
            include_str!("tests/update-files-v2-unix.txt"),
        );
        #[cfg(windows)]
        let (app, bundle, fixture) = (
            r"C:\mdmix\g6-gui.exe",
            r"C:\mdmix\Example.app",
            include_str!("tests/update-files-v2-windows.txt"),
        );
        // Use synthetic filesystem identities and times so the golden files are portable.
        let identity = |hash: &mut Sha256, id: u64| {
            #[cfg(unix)]
            hash.update(&3_u64.to_le_bytes());
            hash.update(&id.to_le_bytes());
        };
        let file = |hash: &mut Sha256| {
            identity(hash, 17);
            // Windows keeps times in steps of 100 ns: a finer one would come back cut, and give another digest there.
            hash_file_header(hash, UNIX_EPOCH - Duration::new(42, 123_456_700), 3);
            hash.update(b"g6\n");
        };
        let mut app_hash = Sha256::new();
        file(&mut app_hash);
        let mut bundle_hash = Sha256::new();
        identity(&mut bundle_hash, 11);
        hash_directory(&mut bundle_hash, 1);
        hash_name(&mut bundle_hash, &name_bytes(OsStr::new("g6")));
        file(&mut bundle_hash);
        let records = Records::from([
            (
                key(Path::new(app)),
                BTreeSet::from([final_digest(app_hash)]),
            ),
            (
                key(Path::new(bundle)),
                BTreeSet::from([final_digest(bundle_hash)]),
            ),
        ]);
        let mut encoded = Vec::new();
        write_records(&mut encoded, &records).unwrap();
        assert_eq!(
            String::from_utf8(encoded).unwrap(),
            fixture.replace("\r\n", "\n")
        );
        let dir = Scratch::new("format-two");
        let note = dir.0.join("update-files.txt");
        fs::write(&note, fixture).unwrap();
        assert_eq!(
            Leftovers::new(Some(note), Vec::new()).records().unwrap(),
            records
        );
    }

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(case: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("mdmix-update-record-{}-{case}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn startup_and_update_leave_unrecorded_names_alone() {
        let dir = Scratch::new("foreign");
        let target = dir.0.join("mdmix.app");
        let note = dir.0.join("update-files.txt");
        let files = Leftovers::new(Some(note.clone()), vec![target.clone()]);
        for suffix in [".old", ".new", ".zip", ".unzip"] {
            let path = sibling(&target, suffix);
            fs::create_dir(&path).unwrap();
            fs::write(path.join("personal"), suffix).unwrap();
            files.maintain().unwrap();
            assert!(matches!(files.check(), Err(InstallError::Failed(why)) if why == FOREIGN_FILE));
            assert!(files.clear_for_swap().is_err());
            assert_eq!(fs::read_to_string(path.join("personal")).unwrap(), suffix);
            fs::remove_dir_all(path).unwrap();
        }
        let lock = dir.0.join(".mdmix.app.update-lock");
        fs::write(&lock, b"personal file").unwrap();
        files.maintain().unwrap();
        assert!(matches!(files.check(), Err(InstallError::Failed(why)) if why == FOREIGN_LOCK));
        assert!(files.clear_for_swap().is_err());
        assert_eq!(fs::read(&lock).unwrap(), b"personal file");
        fs::write(&lock, []).unwrap();
        files.check().unwrap();
        files.require_clear().unwrap();
        assert!(lock.is_file(), "only the toolkit may remove its lock");
        fs::remove_file(&lock).unwrap();
        fs::create_dir(&lock).unwrap();
        assert!(matches!(files.check(), Err(InstallError::Failed(why)) if why == FOREIGN_LOCK));
        assert!(!note.exists());
    }

    #[test]
    fn the_timestamp_encoding_has_a_fixed_digest_on_either_side_of_the_epoch() {
        let mut hash = Sha256::new();
        // Windows keeps times in steps of 100 ns: a finer one would come back cut, and give another digest there.
        let offset = Duration::new(42, 123_456_700);
        hash_time(&mut hash, UNIX_EPOCH - offset);
        hash_time(&mut hash, UNIX_EPOCH + offset);
        let digest = hash.finish().map(|byte| format!("{byte:02x}")).concat();
        assert_eq!(
            digest,
            "941c9427960e86d6eb07cf2056eb2c44df7464a27d2fd8670c926f4d3b3b6abd"
        );
    }

    #[test]
    fn a_failed_install_cannot_claim_a_later_manual_backup() {
        let dir = Scratch::new("failed-install");
        let target = dir.0.join("g6-gui.exe");
        let old = sibling(&target, ".old");
        let note = dir.0.join("update-files.txt");
        let files = Leftovers::new(Some(note.clone()), vec![target.clone()]);
        fs::write(&target, b"installation").unwrap();
        // A previous recorded backup has already been moved away by the user.
        files
            .record(files.snapshot().unwrap())
            .unwrap()
            .publish()
            .unwrap();
        let failed = files.install_recorded(files.snapshot().unwrap(), super::failed, || {
            Err(InstallError::InstallationChanged)
        });
        assert!(matches!(failed, Err(InstallError::InstallationChanged)));
        assert!(!note.exists());
        fs::rename(&target, &old).unwrap();
        fs::write(&target, b"manual replacement").unwrap();
        files.maintain().unwrap();
        assert_eq!(fs::read(old).unwrap(), b"installation");
    }

    #[test]
    fn an_unpublished_record_cannot_claim_a_manual_backup_after_an_interruption() {
        let dir = Scratch::new("interrupted-install");
        let target = dir.0.join("g6-gui.exe");
        let old = sibling(&target, ".old");
        let note = dir.0.join("update-files.txt");
        let files = Leftovers::new(Some(note.clone()), vec![target.clone()]);
        fs::write(&target, b"installation").unwrap();
        let pending = files.record(files.snapshot().unwrap()).unwrap();
        assert!(pending.temp.is_file());
        assert!(!note.exists());
        fs::rename(&target, &old).unwrap();
        fs::write(&target, b"manual replacement").unwrap();
        files.maintain().unwrap();
        assert_eq!(fs::read(old).unwrap(), b"installation");
    }

    #[test]
    fn a_personal_file_at_the_note_path_is_left_alone() {
        let dir = Scratch::new("foreign-note");
        let target = dir.0.join("g6-gui.exe");
        fs::write(&target, b"installation").unwrap();
        let note = dir.0.join("update-files.txt");
        fs::write(&note, b"personal note").unwrap();
        let files = Leftovers::new(Some(note.clone()), vec![target]);
        assert!(files.record(files.snapshot().unwrap()).is_err());
        assert_eq!(fs::read(note).unwrap(), b"personal note");
    }

    #[test]
    fn only_the_recorded_copy_can_be_removed_and_the_note_goes_last() {
        let dir = Scratch::new("owned");
        let target = dir.0.join("mdmix.app");
        let old = sibling(&target, ".old");
        let note = dir.0.join("update-files.txt");
        let files = Leftovers::new(Some(note.clone()), vec![target.clone()]);
        fs::create_dir(&target).unwrap();
        fs::write(target.join("program"), b"old version").unwrap();
        files
            .record(files.snapshot().unwrap())
            .unwrap()
            .publish()
            .unwrap();
        fs::rename(&target, &old).unwrap();
        files.maintain().unwrap();
        assert!(old.is_dir() && note.is_file(), "keep the only working copy");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("program"), b"new version").unwrap();

        let other = dir.0.join("other.app");
        let other_old = sibling(&other, ".old");
        fs::rename(&old, &other_old).unwrap();
        let different = Leftovers::new(Some(note.clone()), vec![other.clone()]);
        fs::create_dir(&other).unwrap();
        different.maintain().unwrap();
        assert!(other_old.is_dir());
        assert!(different.check().is_err());

        fs::rename(&other_old, &old).unwrap();
        // A file subsequently added to a retired bundle also belongs to the user.
        let personal = old.join("personal");
        fs::write(&personal, b"keep").unwrap();
        files.maintain().unwrap();
        assert_eq!(fs::read(&personal).unwrap(), b"keep");
        assert!(files.check().is_err());
        assert!(note.is_file());
        // Retire a fresh snapshot and clean it, keeping an unrelated archive in place.
        fs::remove_dir_all(&old).unwrap();
        files
            .record(files.snapshot().unwrap())
            .unwrap()
            .publish()
            .unwrap();
        fs::rename(&target, &old).unwrap();
        fs::create_dir(&target).unwrap();
        let archive = sibling(&target, ".zip");
        fs::write(&archive, b"Finder archive").unwrap();
        files.maintain().unwrap();
        assert!(!old.exists());
        assert!(!note.exists());
        assert_eq!(fs::read(archive).unwrap(), b"Finder archive");
    }
}
