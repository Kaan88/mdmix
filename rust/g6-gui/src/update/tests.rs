use super::*;

fn offer(version: &str) -> Offer {
    Offer {
        version: Version::parse(version).unwrap(),
        notes: None,
        app: mdshared_app::update::Download::new("https://example.com/mdmix", ""),
        engine: None,
        extras: Vec::new(),
    }
}

#[test]
fn automatic_checks_start_once_and_then_wait_a_day() {
    let now = Instant::now();
    let mut updates = State::new(now);
    let first = now + FIRST_CHECK;
    assert!(!updates.due(now, true, 0, 10));
    assert!(!updates.due(first, false, 0, 10));
    assert!(updates.due(first, true, 0, 10));
    assert!(updates.begin_check(false));
    assert!(!updates.begin_check(false));
    assert_eq!(updates.checked(Err("offline".into()), first, true), None);
    assert_eq!(updates.result, CHECK_FAILED);
    let tomorrow = first + Duration::from_secs(DAY);
    assert!(!updates.due(tomorrow, false, 10, DAY + 10));
    assert!(updates.due(tomorrow, true, 10, DAY + 10));
    assert!(updates.begin_check(true));
    assert_eq!(
        updates
            .checked(Err("offline".into()), tomorrow, false)
            .as_deref(),
        Some(CHECK_FAILED),
    );
    assert!(!updates.checking);
}

#[test]
fn switching_off_discards_an_automatic_answer_but_allows_a_manual_check() {
    let now = Instant::now();
    let mut updates = State::new(now);
    assert!(updates.begin_check(false));
    updates.checked(Ok(Some(offer("1.1.0"))), now, false);
    assert!(updates.visible_offer().is_none());
    assert!(updates.begin_check(true));
    assert!(
        updates
            .checked(Ok(Some(offer("1.1.0"))), now, false)
            .is_some()
    );
    assert!(updates.visible_offer().is_some());
}

#[test]
fn later_hides_the_same_offer_and_a_failed_install_can_be_retried() {
    let now = Instant::now();
    let mut updates = State::new(now);
    updates.checked(Ok(Some(offer("1.1.0"))), now, true);
    updates.later();
    updates.checked(Ok(Some(offer("1.1.0"))), now, true);
    assert!(!updates.prepare());
    updates.checked(Ok(Some(offer("1.2.0"))), now, true);
    assert!(updates.prepare());
    assert!(!updates.begin_check(true));
    assert_eq!(updates.phase, Phase::Preparing);
    assert_eq!(
        updates.start_install().unwrap().version,
        Version::parse("1.2.0").unwrap()
    );
    assert_eq!(updates.phase, Phase::Installing);
    assert!(updates.start_install().is_none());
    updates.failed(CLI_LOCKED);
    assert_eq!(updates.error, Some(CLI_LOCKED));
    assert!(updates.prepare());
    assert!(updates.error.is_none());
    assert!(updates.start_install().is_some());
}

#[test]
fn unsupported_install_kinds_offer_the_download_page() {
    let now = Instant::now();
    let mut updates = State::new(now);
    updates.checked(Ok(Some(offer("1.1.0"))), now, true);
    for why in [
        WINDOWS_PROTECTED,
        unavailable(Some(Platform::WindowsX64), None, false),
        unavailable(Some(Platform::MacArm64), Some(Blocker::Translocated), false),
        unavailable(Some(Platform::MacX64), Some(Blocker::ReadOnlyVolume), false),
        unavailable(
            Some(Platform::MacX64),
            Some(Blocker::FolderNotWritable),
            false,
        ),
        unavailable(Some(Platform::LinuxX64), None, true),
        unavailable(Some(Platform::LinuxX64), None, false),
    ] {
        let bar = view::bar(&updates, Some(why)).unwrap();
        assert_eq!(bar.message(), why);
        assert_eq!(bar.actions()[0].label, "Open the download page");
    }
    assert_eq!(
        view::bar(&updates, None).unwrap().actions()[0].label,
        "Update"
    );
}

#[cfg(windows)]
mod copied_install;
