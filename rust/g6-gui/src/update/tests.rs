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
fn automatic_checks_retry_then_use_wall_time_and_a_monotonic_fallback() {
    let now = Instant::now();
    let mut updates = State::new(now);
    let first = now + FIRST_CHECK;
    assert!(!updates.due(now, true, 0, 10));
    assert!(!updates.due(first, false, 0, 10));
    assert!(updates.due(first, true, 0, 10));
    assert!(updates.begin_check(false));
    assert!(!updates.begin_check(false));
    assert_eq!(
        updates.checked_at(Err("offline".into()), first, 10, true),
        None
    );
    assert_eq!(updates.result, CHECK_FAILED);
    let mut from = 10;
    let mut timer = first;
    for (i, gap) in [300, 900, 3600, DAY].into_iter().enumerate() {
        assert!(!updates.due(
            timer + Duration::from_secs(gap - 1),
            true,
            0,
            from + gap - 1
        ));
        timer += Duration::from_secs(gap);
        from += gap;
        assert!(updates.due(timer, true, 0, from));
        if i < 3 {
            updates.checked_at(Err("offline".into()), timer, from, true);
        }
    }
    updates.checked_at(Ok(None), timer, from, true);
    assert!(!updates.due(timer + Duration::from_secs(3600), true, from, from + 3600));
    assert!(updates.due(timer + Duration::from_secs(3601), true, from, from + DAY));
    assert!(!updates.due(timer + Duration::from_secs(3601), true, from, from - 1));
    assert!(updates.due(timer + Duration::from_secs(DAY), true, from, from - 1));
    assert!(updates.begin_check(true));
    assert_eq!(
        updates
            .checked(Err("offline".into()), timer, false)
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
    assert!(updates.begin_download().is_none());
    assert!(updates.begin_check(true));
    updates.checked(Ok(Some(offer("1.1.0"))), now, true);
    assert_eq!(
        updates.begin_download().unwrap().version,
        Version::parse("1.1.0").unwrap()
    );
    assert!(!updates.begin_check(true));
    assert!(!updates.blocks_input() && !updates.blocks_quit());
    updates.phase = Phase::Preparing;
    assert!(updates.blocks_input() && !updates.blocks_quit());
    updates.phase = Phase::Installing;
    assert!(updates.blocks_input() && updates.blocks_quit());
    updates.failed(CLI_LOCKED);
    assert_eq!(updates.error, Some(CLI_LOCKED));
    assert!(updates.begin_download().is_some());
    assert!(updates.error.is_none());
}

#[test]
fn damaged_downloads_show_plain_words() {
    for reason in [
        "g6-gui is 23 bytes long, not the 24 the manifest says",
        "The payload size or SHA-256 did not match.",
        "The verified payload is missing.",
    ] {
        assert_eq!(
            install_error(&InstallError::Failed(reason.into())),
            "The download was damaged. Try again.",
        );
    }
}

#[test]
fn mac_bundle_refusals_give_dmg_instructions() {
    for why in [
        "the download is another application (wrong, not correct)",
        "the download holds no bundle of this application",
        "the download's code signature does not hold",
        "this volume cannot exchange application bundles atomically",
    ] {
        let message = install_error(&InstallError::Failed(why.into()));
        assert!(message.contains("DMG"), "{message}");
    }
}

#[cfg(windows)]
#[test]
fn only_a_companion_lock_prompts_the_user_to_close_g6() {
    let unrelated = install_error(&InstallError::Failed("disk is full".into()));
    assert!(!unrelated.contains("running g6"));
    let locked = install_error(&InstallError::Failed(CLI_LOCKED.into()));
    assert_eq!(locked, CLI_LOCKED);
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
